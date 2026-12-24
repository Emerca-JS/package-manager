use crate::{
    acquisition::{Event, Progress},
    *,
};
use reqwest::{
    Client, Response, Url,
    header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, LOCATION, RETRY_AFTER},
};
use serde_json::Value;
use std::time::{Duration, SystemTime};
use tokio::time::{sleep, timeout};

#[derive(Clone)]
pub struct RegistryClient {
    pub(crate) http: Client,
    pub(crate) progress: Progress,
    pub(crate) flights: crate::acquisition::Flights,
}

impl RegistryClient {
    pub fn new(progress: Progress) -> Result<Self> {
        Ok(Self {
            http: builder().build()?,
            flights: Default::default(),
            progress,
        })
    }

    pub(crate) async fn get(
        &self,
        id: &str,
        path: &str,
        metadata: bool,
    ) -> Result<Option<Response>> {
        timeout(
            Duration::from_secs(120),
            self.request(id, path, metadata, None),
        )
        .await
        .context("registry deadline exceeded")?
    }

    pub(crate) async fn request(
        &self,
        id: &str,
        path: &str,
        metadata: bool,
        range: Option<(u64, &str)>,
    ) -> Result<Option<Response>> {
        let mut url = Url::parse(path)?;
        let mut redirects = 0;
        let mut retries = 0;
        loop {
            ensure!(
                url.origin().ascii_serialization() == ORIGIN
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "unsafe registry redirect"
            );
            let req = self
                .http
                .get(url.clone())
                .header(ACCEPT_ENCODING, "identity")
                .header(
                    ACCEPT,
                    if metadata {
                        "application/vnd.npm.install-v1+json, application/json;q=0.8"
                    } else {
                        "*/*"
                    },
                );
            let req = if let Some((offset, tag)) = range {
                req.header("Range", format!("bytes={offset}-"))
                    .header("If-Range", tag)
            } else {
                req
            };
            let result = req.send().await;
            let mut delay = Duration::from_millis((200 << retries) + fastrand::u64(0..100));
            let reason = match result {
                Ok(r) => {
                    let status = r.status().as_u16();
                    match status {
                        416 if range.is_some() => return Ok(None),
                        200 | 206 if status == 200 || range.is_some() => {
                            ensure!(
                                r.headers()
                                    .get_all(CONTENT_ENCODING)
                                    .iter()
                                    .all(|h| h.as_bytes().eq_ignore_ascii_case(b"identity")),
                                "unexpected content encoding"
                            );
                            return Ok(Some(r));
                        }
                        404 if metadata => return Ok(None),
                        301 | 302 | 303 | 307 | 308 => {
                            redirects += 1;
                            ensure!(redirects <= 4, "redirect limit exceeded");
                            let location = r
                                .headers()
                                .get(LOCATION)
                                .context("missing redirect location")?
                                .to_str()?;
                            url = url.join(location).context("invalid redirect")?;
                            continue;
                        }
                        408 | 429 | 500 | 502 | 503 | 504 => {
                            if let Some(h) = r.headers().get(RETRY_AFTER) {
                                let s = h.to_str()?;
                                let wait = match s.parse::<u64>() {
                                    Ok(n) => Duration::from_secs(n),
                                    Err(_) => httpdate::parse_http_date(s)?
                                        .duration_since(SystemTime::now())
                                        .unwrap_or_default(),
                                };
                                ensure!(
                                    wait <= Duration::from_secs(30),
                                    "HTTP {status} retry exceeds wait limit"
                                );
                                delay = delay.max(wait);
                            }
                            format!("HTTP {status}")
                        }
                        _ => bail!("registry HTTP {status}"),
                    }
                }
                Err(e) if e.is_timeout() || e.is_connect() => e.without_url().to_string(),
                Err(e) => return Err(e.without_url().into()),
            };
            ensure!(retries < 2, "registry failed after retries ({reason})");
            retries += 1;
            (self.progress)(Event::Retry(id.into(), retries, reason));
            sleep(delay).await;
        }
    }
}

pub(crate) fn builder() -> reqwest::ClientBuilder {
    Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(900))
        .read_timeout(Duration::from_secs(20))
        .user_agent(concat!("emerca/", env!("CARGO_PKG_VERSION")))
}

pub(crate) struct Body {
    response: Response,
    remaining: usize,
    expected: Option<u64>,
    read: u64,
}
impl Body {
    pub fn new(response: Response, limit: usize) -> Result<Self> {
        let expected = response.content_length();
        ensure!(
            expected.is_none_or(|n| n <= limit as u64),
            "response too large"
        );
        Ok(Self {
            response,
            remaining: limit,
            expected,
            read: 0,
        })
    }
    pub async fn next(&mut self) -> Result<Option<bytes::Bytes>> {
        let chunk = self
            .response
            .chunk()
            .await
            .map_err(|e| e.without_url())
            .context("interrupted registry response")?;
        if let Some(c) = &chunk {
            self.remaining = self
                .remaining
                .checked_sub(c.len())
                .context("response too large")?;
            self.read += c.len() as u64;
        } else {
            ensure!(
                self.read > 0 && self.expected.is_none_or(|n| n == self.read),
                "empty or incomplete response"
            );
        }
        Ok(chunk)
    }
}

/// Return one npm packument per name. Only a missing package yields None.
pub trait MetadataProvider {
    fn metadata(&self, package: &str) -> impl Future<Output = Result<Option<Vec<u8>>>>;
}
impl MetadataProvider for RegistryClient {
    async fn metadata(&self, package: &str) -> Result<Option<Vec<u8>>> {
        name(package)?;
        let url = format!("{ORIGIN}/{}", package.replace('/', "%2f"));
        self.document(package, &url).await
    }
}
impl RegistryClient {
    pub async fn latest_version(&self, package: &str) -> Result<String> {
        name(package)?;
        let url = format!("{ORIGIN}/{}/latest", package.replace('/', "%2f"));
        let data = self
            .document(package, &url)
            .await?
            .context("package not found")?;
        let manifest = json(&data)?;
        ensure!(manifest["name"] == package, "registry package mismatch");
        let pin = manifest["version"]
            .as_str()
            .context("missing latest version")?;
        version(pin)?;
        Ok(pin.into())
    }
    /// Fetch a single pinned manifest without requesting its entire version history.
    pub async fn exact(&self, package: &str, pin: &str) -> Result<Option<Value>> {
        name(package)?;
        version(pin)?;
        let url = format!("{ORIGIN}/{}/{pin}", package.replace('/', "%2f"));
        let Some(bytes) = self.document(package, &url).await? else {
            return Ok(None);
        };
        let record = json(&bytes)?;
        ensure!(
            record["name"] == package && record["version"] == pin,
            "registry version identity mismatch"
        );
        distribution(&record, package, pin)?;
        Ok(Some(record))
    }
    async fn document(&self, package: &str, url: &str) -> Result<Option<Vec<u8>>> {
        let Some(response) = self.get(package, url, true).await? else {
            return Ok(None);
        };
        let mut body = Body::new(response, LIMIT)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = body.next().await? {
            bytes.extend_from_slice(chunk.as_ref());
        }
        Ok(Some(bytes))
    }
}

fn distribution(v: &Value, n: &str, s: &str) -> Result<Dist> {
    let d = &v["dist"];
    let mut dist: Dist =
        typed(serde_json::json!({"tarball":d["tarball"],"integrity":d["integrity"]}))
            .with_context(|| format!("{n}@{s} requires tarball and SHA-512 integrity"))?;
    dist.validate().with_context(|| format!("{n}@{s}"))?;
    dist.integrity = dist.sorted();
    Ok(dist)
}

fn versions(n: &str, data: &[u8]) -> Result<Vec<(Version, Value)>> {
    let mut doc = json(data)?;
    ensure!(doc["name"] == n, "registry name mismatch");
    let versions = doc
        .get_mut("versions")
        .and_then(Value::as_object_mut)
        .context("missing versions")?;
    ensure!(versions.len() <= NODES, "too many registry versions");
    let mut items = Vec::new();
    for (s, v) in std::mem::take(versions) {
        ensure!(
            v["name"] == n && v["version"] == s,
            "registry version identity mismatch"
        );
        items.push((version(&s)?, v));
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));
    ensure!(
        items.windows(2).all(|w| w[0].0.cmp(&w[1].0).is_ne()),
        "ambiguous registry versions"
    );
    Ok(items)
}

/// Synchronous graph driver. Call outside a running Tokio runtime.
pub fn resolve_registry(
    root: &[u8],
    provider: &impl MetadataProvider,
    runtime: &tokio::runtime::Runtime,
) -> Result<Graph> {
    let root = manifest(&json(root)?, true).context("package.json")?;
    let mut snapshot = Map::new();
    let mut budget = 64 * 1024 * 1024usize;
    resolve_with(root, "registry version", |n, req| {
        if !snapshot.contains_key(n) {
            ensure!(snapshot.len() < NODES, "registry name limit exceeded");
            let records = match runtime
                .block_on(provider.metadata(n))
                .with_context(|| format!("registry metadata for {n}"))?
            {
                None => vec![],
                Some(data) => {
                    budget = budget
                        .checked_sub(data.len())
                        .context("metadata snapshot exceeds 64 MiB")?;
                    versions(n, &data).with_context(|| format!("invalid metadata for {n}"))?
                }
            };
            snapshot.insert(n.to_owned(), records);
        }
        let Some((_, v)) = snapshot[n].iter().find(|(ver, _)| req.matches(ver)) else {
            return Ok(None);
        };
        let s = v["version"].as_str().context("missing version")?;
        let dist = distribution(v, n, s)?;
        Ok(Some(Package {
            name: n.into(),
            version: s.into(),
            dist,
            requests: manifest(v, false).with_context(|| format!("{n}@{s}"))?,
            targets: Specs::new(),
        }))
    })
}
