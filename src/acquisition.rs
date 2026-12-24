use crate::{
    Graph, Map,
    registry::{Body, RegistryClient},
    store::{MAX, Store},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{path::PathBuf, sync::Arc};
use tokio::{
    sync::mpsc,
    task::{JoinSet, spawn_blocking},
};

pub enum Event {
    Total(usize),
    Placed(usize, usize, String),
    Checking(String),
    Download(String),
    Bytes(usize),
    Transfer(String, u64, Option<u64>),
    Phase(&'static str),
    Retry(String, u8, String),
    Verifying(String),
    Verified(String, usize, bool),
}
pub type Progress = Arc<dyn Fn(Event) + Sync + Send>;

// Serialize only matching transfers on clones of this client. Waiters recheck
// their own store, including after cancellation or a failed producer.
#[derive(Default, Clone)]
pub(crate) struct Flights(
    Arc<std::sync::Mutex<Map<String, std::sync::Weak<tokio::sync::Mutex<()>>>>>,
);
impl Flights {
    fn gate(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.0.lock().unwrap();
        if let Some(gate) = map.get(key).and_then(std::sync::Weak::upgrade) {
            return gate;
        }
        map.retain(|_, entry| entry.strong_count() > 0);
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        map.insert(key.into(), Arc::downgrade(&gate));
        gate
    }
}

pub fn global_store() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("EMERCA_STORE") {
        let path = PathBuf::from(path);
        ensure!(path.is_absolute(), "EMERCA_STORE must be absolute");
        return Ok(path);
    }
    Ok(dirs::cache_dir()
        .context("cannot determine user cache directory")?
        .join("Emerca/store/v1"))
}

impl RegistryClient {
    pub async fn acquire(
        &self,
        graph: &Graph,
        path: PathBuf,
        jobs: usize,
        offline: bool,
    ) -> Result<()> {
        ensure!((1..=32).contains(&jobs), "concurrency must be 1 to 32");
        graph.validate()?;
        self.acquire_packages(&graph.packages, path, jobs, offline)
            .await
    }
    pub(crate) async fn acquire_packages(
        &self,
        packages: &Map<String, crate::Package>,
        path: PathBuf,
        jobs: usize,
        offline: bool,
    ) -> Result<()> {
        ensure!((1..=32).contains(&jobs), "invalid jobs");
        (self.progress)(Event::Total(packages.len()));
        if packages.is_empty() {
            return Ok(());
        }
        let store = Arc::new(spawn_blocking(move || Store::open(path)).await??);
        let mut groups = Map::new();
        for (id, p) in packages {
            groups
                .entry(&p.dist.integrity)
                .or_insert((id, &p.dist.tarball, 0))
                .2 += 1;
        }
        let mut workers = JoinSet::new();
        for (integrity, (id, url, count)) in groups {
            if workers.len() == jobs {
                workers.join_next().await.unwrap()??;
            }
            let keys = digest_keys(integrity)?;
            let client = self.clone();
            let store = store.clone();
            let id = id.clone();
            let url = url.clone();
            let gate = self.flights.gate(integrity);
            workers.spawn(async move {
                let _transfer = gate.lock().await;
                let cached = client
                    .one(&id, &url, keys, store, offline)
                    .await
                    .with_context(|| format!("acquiring {id}"))?;
                (client.progress)(Event::Verified(id, count, cached));
                Ok::<_, anyhow::Error>(())
            });
        }
        while let Some(result) = workers.join_next().await {
            result??;
        }
        Ok(())
    }

    async fn one(
        &self,
        id: &str,
        url: &str,
        keys: Vec<String>,
        store: Arc<Store>,
        offline: bool,
    ) -> Result<bool> {
        (self.progress)(Event::Checking(id.into()));
        let lookup = store.clone();
        let (hit, keys) = spawn_blocking(move || (lookup.lookup(&keys), keys)).await?;
        if hit? {
            return Ok(true);
        }
        ensure!(!offline, "offline cache miss, run emerca fetch online");
        (self.progress)(Event::Download(id.into()));
        let mut partial = crate::partial::Partial::open(&store, &keys[0], url)?;
        let mut response = None;
        if let Some(p) = partial.as_ref()
            && let Some(range) = p.range()
        {
            response = tokio::time::timeout(
                std::time::Duration::from_secs(120),
                self.request(id, url, false, Some(range)),
            )
            .await??;
            if response
                .as_ref()
                .is_some_and(|r| r.status() == 206 && !p.matches(r))
            {
                response = None;
            }
        }
        let response = match response {
            Some(r) => r,
            None => self.get(id, url, false).await?.context("missing archive")?,
        };
        if response.status() == 200
            && let Some(p) = partial.as_mut()
            && !p.reset(&response, url)?
        {
            partial = None;
        }

        let mut received = if response.status() == 206 {
            partial.as_ref().and_then(|p| p.range()).map_or(0, |r| r.0)
        } else {
            0
        };
        let total = response
            .content_length()
            .and_then(|n| n.checked_add(received));
        (self.progress)(Event::Transfer(id.into(), received, total));
        let mut body = Body::new(response, MAX)?;
        let (tx, rx) = mpsc::channel(4);
        let writer = spawn_blocking(move || store.stage(&keys, partial, rx));
        loop {
            let chunk = match body.next().await {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(e) => {
                    drop(tx);
                    let _ = writer.await?;
                    return Err(e);
                }
            };
            received += chunk.len() as u64;
            (self.progress)(Event::Transfer(id.into(), received, total));
            (self.progress)(Event::Bytes(chunk.len()));
            if tx.send(Some(chunk)).await.is_err() {
                break;
            }
        }
        (self.progress)(Event::Verifying(id.into()));
        // Only clean EOF authorizes publication. Dropping the sender cancels staging.
        let _ = tx.send(None).await;
        writer.await??;
        Ok(false)
    }
}

pub(crate) fn digest_keys(integrity: &str) -> Result<Vec<String>> {
    Ok(integrity
        .split(' ')
        .map(|s| STANDARD.decode(&s[7..]).map(hex::encode))
        .collect::<Result<_, _>>()?)
}
