use super::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct Layout {
    packages: Map<String, Package>,
    plan: Vec<(PathBuf, String)>,
    pub bytes: Vec<u8>,
}
pub(crate) fn requests(v: &Value) -> Result<Requests> {
    let field = |key: &str| -> Result<Specs> {
        v.get(key)
            .map(|x| typed(x.clone()))
            .transpose()
            .map(Option::unwrap_or_default)
    };
    let mut required = field("dependencies")?;
    let optional = field("optionalDependencies")?;
    for k in optional.keys() {
        required.remove(k);
    }
    let peers = field("peerDependencies")?;
    let optional_peers = peers
        .keys()
        .filter(|n| v["peerDependenciesMeta"][*n]["optional"] == true)
        .cloned()
        .collect();
    Ok(Requests {
        required,
        optional,
        peers,
        optional_peers,
    })
}
fn supports(v: &Value, host: &str) -> Result<bool> {
    if v.is_null() {
        return Ok(true);
    }
    let tags: Vec<String> = typed(v.clone())?;
    Ok(!tags.iter().any(|t| t.strip_prefix('!') == Some(host))
        && (tags.iter().all(|t| t.starts_with('!'))
            || tags.iter().any(|t| t == host || t == "any")))
}
impl Layout {
    pub fn open(root: &[u8], lock: &[u8], production: bool) -> Result<Self> {
        let doc = json(lock)?;
        let npm = if doc["schema"] == 3 {
            &doc["npm"]
        } else {
            &doc
        };
        ensure!(
            npm["lockfileVersion"] == 3,
            "expected npm v3 dependency layout"
        );
        let entries = npm["packages"]
            .as_object()
            .context("missing npm packages")?;
        ensure!(entries.len() <= NODES, "too many packages");
        let manifest = json(root)?;
        let locked = entries.get("").context("missing npm root")?;
        for k in [
            "dependencies",
            "devDependencies",
            "optionalDependencies",
            "peerDependencies",
            "peerDependenciesMeta",
            "workspaces",
            "overrides",
        ] {
            ensure!(manifest[k] == locked[k], "stale npm lock field {k}");
        }
        let mut packages = Map::new();
        let mut plan = Vec::new();
        let os = match std::env::consts::OS {
            "windows" => "win32",
            "macos" => "darwin",
            s => s,
        };
        let cpu = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            s => s,
        };
        for (path, v) in entries {
            if path.is_empty() {
                continue;
            }
            let relative = path
                .strip_prefix("node_modules/")
                .context("workspace not supported")?;
            for part in relative.split("/node_modules/") {
                name(part).with_context(|| format!("invalid npm path {path}"))?;
                for c in part.split('/') {
                    archive::component(c)?;
                }
            }
            let alias = relative.rsplit("/node_modules/").next().unwrap();
            let n = v["name"].as_str().unwrap_or(alias);
            name(n)?;
            let ver = v["version"].as_str().context("missing version")?;
            version(ver)?;
            let dist = Dist {
                integrity: v["integrity"]
                    .as_str()
                    .context("missing npm integrity")?
                    .into(),
                tarball: v["resolved"].as_str().context("missing tarball")?.into(),
            };
            dist.validate()
                .with_context(|| format!("invalid source for {relative}"))?;
            if production && v["dev"] == true {
                continue;
            }
            if !supports(&v["os"], os)?
                || !supports(&v["cpu"], cpu)?
                || !supports(
                    &v["libc"],
                    if cfg!(target_env = "musl") {
                        "musl"
                    } else {
                        "glibc"
                    },
                )?
            {
                ensure!(v["optional"] == true, "unsupported platform for {n}");
                continue;
            }
            plan.push((PathBuf::from(relative), relative.to_string()));
            packages.insert(
                relative.to_string(),
                Package {
                    name: n.into(),
                    version: ver.into(),
                    dist,
                    requests: requests(v)?,
                    targets: Specs::new(),
                },
            );
        }
        let bytes = serde_json::to_vec(&serde_json::json!({"schema":3,"npm":npm}))?;
        ensure!(bytes.len() <= LIMIT, "lock too large");
        let layout = Self {
            packages,
            plan,
            bytes,
        };
        layout.validate_edges(&manifest, production)?;
        Ok(layout)
    }
    pub async fn acquire(
        &self,
        c: &registry::RegistryClient,
        path: PathBuf,
        jobs: usize,
        offline: bool,
    ) -> Result<()> {
        c.acquire_packages(&self.packages, path, jobs, offline)
            .await
    }
    pub fn place(
        &self,
        cache: PathBuf,
        stage: &Path,
        check: bool,
        progress: &acquisition::Progress,
    ) -> Result<usize> {
        let mut tree = tree::Tree::new(check);
        tree.root(stage)?;
        linker::visit_plan(
            &self.packages,
            cache,
            stage,
            tree,
            &self.plan,
            true,
            Some(progress),
        )
    }
}

fn provider<'a>(
    packages: &'a Map<String, Package>,
    mut scope: &str,
    n: &str,
) -> Option<(&'a String, &'a Package)> {
    loop {
        if scope.is_empty() {
            return packages.get_key_value(n);
        }
        if let Some(pair) = packages.get_key_value(&format!("{scope}/node_modules/{n}")) {
            return Some(pair);
        }
        scope = scope.rsplit_once("/node_modules/").map_or("", |p| p.0);
    }
}

impl Layout {
    fn validate_edges(&self, root: &Value, production: bool) -> Result<()> {
        let mut top = requests(root)?;
        if !production && let Some(dev) = root.get("devDependencies") {
            for (n, s) in typed::<Specs>(dev.clone())? {
                top.required.entry(n).or_insert(s);
            }
        }
        for (path, r) in std::iter::once(("", &top))
            .chain(self.packages.iter().map(|(k, v)| (k.as_str(), &v.requests)))
        {
            for (n, s) in r.children().chain(&r.peers) {
                name(n)?;
                let peer = r.peers.contains_key(n) && !r.required.contains_key(n);
                let scope = if peer {
                    path.rsplit_once("/node_modules/").map_or("", |p| p.0)
                } else {
                    path
                };
                let Some((_, p)) = provider(&self.packages, scope, n) else {
                    ensure!(
                        r.optional.contains_key(n) || r.optional_peers.contains(n),
                        "missing locked dependency {n} for {path}"
                    );
                    continue;
                };
                let (target, spec) = if let Some(alias) = s.strip_prefix("npm:") {
                    alias.rsplit_once('@').context("invalid alias")?
                } else {
                    (n.as_str(), s.as_str())
                };
                let req = if peer { peer_range(spec) } else { range(spec) }
                    .with_context(|| format!("{path} requires {n}@{s}"))?;
                ensure!(
                    p.name == target && req.matches(&version(&p.version)?),
                    "{path} requires {n}@{s}, found {}@{}",
                    p.name,
                    p.version
                );
            }
        }
        Ok(())
    }
    pub fn inspect(&self, query: Option<&str>) -> Result<()> {
        let mut found = false;
        for (path, p) in &self.packages {
            if let Some(n) = query {
                if let Some((_, target)) = provider(&self.packages, path, n)
                    && p.requests.children().any(|(k, _)| k == n)
                {
                    println!("{path} -> {n}@{}", target.version);
                    found = true;
                }
            } else {
                println!("{path}@{}", p.version);
            }
        }
        if let Some(n) = query {
            let lock = json(&self.bytes)?;
            let root = &lock["npm"]["packages"][""];
            if ["dependencies", "devDependencies", "optionalDependencies"]
                .iter()
                .any(|k| root[*k].get(n).is_some())
                && let Some(p) = self.packages.get(n)
            {
                println!("(root) -> {n}@{}", p.version);
                found = true;
            }
            ensure!(found, "no matching dependency");
        }
        Ok(())
    }
}
