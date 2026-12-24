#![forbid(unsafe_code)]
pub mod acquisition;
mod archive;
mod linker;
mod planner;
mod tree;
pub use linker::{materialize, verify_tree};
mod input;
pub mod registry;
mod store;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use deno_semver::{Version, VersionReq};
pub use input::LIMIT;
use input::{json, manifest, typed};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};

const ORIGIN: &str = "https://registry.npmjs.org";
const NODES: usize = 4096;
const EDGES: usize = 16384;
type Specs = Map<String, String>;

fn name(n: &str) -> Result<()> {
    let component = |s: &str| {
        !s.is_empty()
            && !s.starts_with(['.', '_', '-'])
            && !s.ends_with('.')
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
    };
    ensure!(
        n.len() <= 214
            && match n.strip_prefix('@') {
                Some(scoped) => scoped
                    .split_once('/')
                    .is_some_and(|(s, p)| component(s) && component(p)),
                None => component(n),
            }
            && !matches!(n, "node_modules" | "favicon.ico"),
        "invalid package name"
    );
    Ok(())
}
fn version(s: &str) -> Result<Version> {
    ensure!(
        s.len() <= 256 && semver::Version::parse(s).is_ok(),
        "invalid exact version"
    );
    let v = Version::parse_from_npm(s).map_err(|_| anyhow::anyhow!("invalid npm version"))?;
    ensure!(
        v.major.max(v.minor).max(v.patch) <= 9007199254740991,
        "version exceeds npm integer limit"
    );
    Ok(v)
}
fn peer_range(s: &str) -> Result<VersionReq> {
    ensure!(
        s.len() <= 256 && s.is_ascii() && !s.bytes().any(|b| b.is_ascii_control()),
        "invalid peer range"
    );
    // An unresolved tag cannot prove a peer match. Keep the raw request in the lock.
    let mut branches = Vec::new();
    for branch in s.split("||").map(str::trim) {
        if VersionReq::parse_from_npm(branch).is_ok_and(|r| r.tag().is_some())
            && branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            continue;
        }
        branches.push(branch);
    }
    ensure!(
        !branches.is_empty(),
        "peer requires an unresolved registry tag"
    );
    range(&branches.join(" || "))
}
fn range(s: &str) -> Result<VersionReq> {
    ensure!(
        s.len() <= 256
            && s.is_ascii()
            && !s.contains(['/', ':', '@', '\\', '#', ','])
            && !s.bytes().any(|b| b.is_ascii_control()),
        "unsupported dependency spec"
    );
    let s = if s.trim().is_empty() { "*" } else { s };
    for branch in s.split("||") {
        // deno_semver accepts loose numeric components. Enforce npm's
        // strict bounds before the library calculates upper endpoints.
        for token in branch.split_ascii_whitespace() {
            let body = token.trim_start_matches(['<', '>', '~', '=', '^', 'v']);
            let core = body.split(['+', '-']).next().unwrap_or_default();
            for part in core.split('.') {
                if part.starts_with(|c: char| c.is_ascii_digit()) {
                    ensure!(
                        !(part.len() > 1 && part.starts_with('0'))
                            && part.parse::<u64>().is_ok_and(|x| x <= 9007199254740991),
                        "invalid numeric component in npm range"
                    );
                }
            }
            if body != "-" && body.contains(['+', '-']) {
                version(body)?;
            }
        }
        ensure!(
            !branch.trim().is_empty()
                && !branch.contains('|')
                && VersionReq::parse_from_npm(branch.trim()).is_ok_and(|r| r.tag().is_none()),
            "invalid range or unsupported tag"
        );
    }
    VersionReq::parse_from_npm(s).map_err(|_| anyhow::anyhow!("invalid npm range"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Requests {
    required: Specs,
    optional: Specs,
    peers: Specs,
    #[serde(default, skip_serializing_if = "Set::is_empty")]
    optional_peers: Set<String>,
}
impl Requests {
    fn children(&self) -> impl Iterator<Item = (&String, &String)> {
        self.required.iter().chain(&self.optional)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Dist {
    tarball: String,
    integrity: String,
}
impl Dist {
    fn validate(&self) -> Result<()> {
        let url = url::Url::parse(&self.tarball).context("invalid tarball URL")?;
        ensure!(
            self.tarball.starts_with(&format!("{ORIGIN}/"))
                && url.as_str() == self.tarball
                && url.origin().ascii_serialization() == ORIGIN
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() != "/",
            "invalid or foreign tarball URL"
        );
        ensure!(
            !self.integrity.is_empty() && self.integrity.len() <= 2048,
            "invalid integrity length"
        );
        for t in self.integrity.split(' ') {
            ensure!(
                t.strip_prefix("sha512-")
                    .is_some_and(|d| STANDARD.decode(d).is_ok_and(|b| b.len() == 64)),
                "invalid SHA-512 integrity"
            );
        }
        Ok(())
    }
    fn sorted(&self) -> String {
        self.integrity
            .split(' ')
            .collect::<Set<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(" ")
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Package {
    name: String,
    version: String,
    dist: Dist,
    requests: Requests,
    targets: Specs,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    schema: u8,
    policy: u8,
    registry: String,
    root: Requests,
    targets: Specs,
    packages: Map<String, Package>,
}

type Registry = Map<String, Vec<(Version, Package)>>;
fn registry(data: &[u8]) -> Result<Registry> {
    let records = json(data)?;
    let mut index = Registry::new();
    let records = records.as_array().context("expected fixture array")?;
    ensure!(records.len() <= NODES, "too many fixture records");
    for v in records {
        let n = v["name"].as_str().context("missing package name")?;
        name(n)?;
        let s = v["version"].as_str().context("missing package version")?;
        let ver = version(s).with_context(|| format!("version of {n}"))?;
        let mut dist: Dist = typed(v["dist"].clone()).with_context(|| format!("{n}@{s} dist"))?;
        dist.validate().with_context(|| format!("{n}@{s}"))?;
        dist.integrity = dist.sorted();
        let requests = manifest(v, false).with_context(|| format!("{n}@{s}"))?;
        index.entry(n.into()).or_default().push((
            ver,
            Package {
                name: n.into(),
                version: s.into(),
                dist,
                requests,
                targets: Specs::new(),
            },
        ));
    }
    for (n, items) in &mut index {
        items.sort_by(|a, b| b.0.cmp(&a.0));
        ensure!(
            items.windows(2).all(|w| w[0].0.cmp(&w[1].0).is_ne()),
            "duplicate or ambiguous versions for {n}"
        );
    }
    Ok(index)
}

pub fn resolve(root: &[u8], fixtures: &[u8]) -> Result<Graph> {
    let root = manifest(&json(root)?, true).context("package.json")?;
    let index = registry(fixtures)?;
    resolve_with(root, "fixture", |n, req| {
        Ok(index
            .get(n)
            .and_then(|items| items.iter().find(|(v, _)| req.matches(v)))
            .map(|(_, p)| p.clone()))
    })
}

fn resolve_with(
    root: Requests,
    source: &str,
    mut select: impl FnMut(&str, &VersionReq) -> Result<Option<Package>>,
) -> Result<Graph> {
    let mut graph = Graph {
        schema: 2,
        policy: 1,
        registry: ORIGIN.into(),
        root,
        targets: Specs::new(),
        packages: Map::new(),
    };
    let mut queue = VecDeque::from([String::new()]);
    let mut cache = Map::new();
    let mut count = 0;
    while let Some(id) = queue.pop_front() {
        let requests = if id.is_empty() {
            graph.root.clone()
        } else {
            graph.packages[&id].requests.clone()
        };
        let mut targets = Specs::new();
        for (n, s) in requests.children() {
            count += 1;
            ensure!(count <= EDGES, "edge limit exceeded");
            let choice = match cache.entry((n.clone(), s.clone())) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let req = range(s)?;
                    let key = if let Some(p) = select(n, &req)? {
                        let key = format!("{n}@{}", p.version);
                        if !graph.packages.contains_key(&key) {
                            ensure!(graph.packages.len() < NODES, "node limit exceeded");
                            queue.push_back(key.clone());
                            graph.packages.insert(key.clone(), p);
                        }
                        Some(key)
                    } else {
                        None
                    };
                    entry.insert(key)
                }
            };
            let Some(key) = choice.as_ref() else {
                if requests.optional.contains_key(n) {
                    continue;
                }
                bail!(
                    "{} requires {n}@{s}: no matching {source}",
                    if id.is_empty() { "root" } else { &id }
                )
            };
            targets.insert(n.clone(), key.clone());
        }
        if id.is_empty() {
            graph.targets = targets
        } else {
            graph.packages.get_mut(&id).unwrap().targets = targets
        }
    }
    graph.validate()?;
    Ok(graph)
}

pub fn replay(root: &[u8], lock: &[u8]) -> Result<Graph> {
    let expected = manifest(&json(root)?, true).context("package.json")?;
    let graph: Graph = typed(json(lock)?).context("invalid lock schema")?;
    ensure!(
        graph.schema == 2 && graph.policy == 1 && graph.registry == ORIGIN,
        "unsupported lock schema, policy or registry"
    );
    ensure!(expected == graph.root, "stale lock: root requests changed");
    graph.validate()?;
    Ok(graph)
}
impl Graph {
    pub fn bytes(&self) -> Result<Vec<u8>> {
        let mut data = serde_json::to_vec(&serde_json::to_value(self)?)?;
        data.push(b'\n');
        ensure!(data.len() <= LIMIT, "lock exceeds size limit");
        Ok(data)
    }
    pub fn summary(&self) -> String {
        format!(
            "{} packages, {} dependency edges",
            self.packages.len(),
            self.targets.len()
                + self
                    .packages
                    .values()
                    .map(|p| p.targets.len())
                    .sum::<usize>()
        )
    }
    fn validate(&self) -> Result<()> {
        ensure!(self.packages.len() <= NODES, "node limit exceeded");
        let mut versions = Map::new();
        let mut precedence = Set::new();
        for (id, p) in &self.packages {
            name(&p.name)?;
            let v = version(&p.version)?;
            ensure!(
                id == &format!("{}@{}", p.name, p.version),
                "invalid package key"
            );
            ensure!(
                precedence.insert((&p.name, v.clone())),
                "ambiguous version for {id}"
            );
            versions.insert(id, v);
            p.dist.validate().with_context(|| id.to_string())?;
            ensure!(
                p.dist.sorted() == p.dist.integrity,
                "noncanonical integrity for {id}"
            );
        }
        let mut count = 0;
        let mut choices = Map::new();
        let mut peer_names = Set::new();
        let rows = std::iter::once(("root", &self.root, &self.targets)).chain(
            self.packages
                .iter()
                .map(|(id, p)| (id.as_str(), &p.requests, &p.targets)),
        );
        for (id, r, t) in rows {
            count += r.required.len() + r.optional.len() + r.peers.len();
            ensure!(count <= EDGES, "edge limit exceeded");
            ensure!(
                t.keys()
                    .all(|n| r.required.contains_key(n) || r.optional.contains_key(n)),
                "undeclared dependency of {id}"
            );
            ensure!(
                r.optional_peers.iter().all(|n| r.peers.contains_key(n)),
                "undeclared optional peer in {id}"
            );
            for (n, s) in &r.peers {
                name(n)?;
                peer_range(s)?;
                ensure!(
                    !r.optional.contains_key(n) && !r.required.contains_key(n),
                    "overlapping peer {n} in {id}"
                );
                peer_names.insert(n);
            }
            for (n, s) in r.children() {
                name(n)?;
                let req = range(s)?;
                ensure!(
                    !(r.optional.contains_key(n) && r.required.contains_key(n)),
                    "duplicate request for {n}"
                );
                let target = t.get(n);
                if let Some(previous) = choices.insert((n, s), target) {
                    ensure!(previous == target, "inconsistent selection for {n}")
                }
                let Some(key) = target else {
                    ensure!(r.optional.contains_key(n), "missing {n} in {id}");
                    ensure!(
                        !self
                            .packages
                            .iter()
                            .any(|(key, p)| &p.name == n && req.matches(&versions[key])),
                        "omitted available optional dependency {n} in {id}"
                    );
                    continue;
                };
                let p = self
                    .packages
                    .get(key)
                    .with_context(|| format!("dangling {n} in {id}"))?;
                ensure!(
                    &p.name == n && req.matches(&versions[key]),
                    "invalid target for {id} -> {n}@{s}"
                );
            }
        }
        for (n, s) in &self.root.peers {
            ensure!(
                self.root.optional_peers.contains(n),
                "missing external provider for root peer {n}@{s}"
            );
        }
        // Carry only names that can affect peers. The same artifact may be
        // visited under several ancestor environments, including through cycles.
        let mut seen = Set::new();
        let mut reached = Set::new();
        let mut queue = VecDeque::new();
        let mut work = 0;
        let mut enqueue = |targets: &Specs,
                           mut env: Specs,
                           queue: &mut VecDeque<(String, Specs)>|
         -> Result<()> {
            for (n, key) in targets {
                if peer_names.contains(n) {
                    env.insert(n.clone(), key.clone());
                }
            }
            work += targets.len() * (env.len() + 1);
            ensure!(work <= 65536, "peer context limit exceeded");
            for key in targets.values() {
                queue.push_back((key.clone(), env.clone()));
            }
            Ok(())
        };
        enqueue(&self.targets, Specs::new(), &mut queue)?;
        while let Some((key, env)) = queue.pop_front() {
            if !seen.insert((key.clone(), env.clone())) {
                continue;
            }
            reached.insert(key.clone());
            let p = &self.packages[&key];
            for (n, s) in &p.requests.peers {
                if !env.contains_key(n) && p.requests.optional_peers.contains(n) {
                    continue;
                }
                let provider = env
                    .get(n)
                    .with_context(|| format!("{key} missing peer {n}@{s}"))?;
                ensure!(
                    provider != &key && peer_range(s)?.matches(&versions[provider]),
                    "{key} peer {n}@{s} incompatible with {provider}"
                );
            }
            enqueue(&p.targets, env, &mut queue)?;
        }
        ensure!(
            reached.len() == self.packages.len(),
            "unreachable locked packages"
        );
        Ok(())
    }
}
mod partial;
#[cfg(test)]
mod registry_tests;

/// Normalize root-only development dependencies before schema 2 resolution.
pub fn project_input(bytes: &[u8], production: bool) -> Result<Vec<u8>> {
    let mut root = json(bytes)?;
    let obj = root.as_object_mut().context("invalid project")?;
    if let Some(dev) = obj.remove("devDependencies") {
        let dev: Specs = typed(dev)?;
        if !production {
            let deps = obj
                .entry("dependencies")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .context("invalid dependencies")?;
            for (name, spec) in dev {
                deps.entry(name).or_insert(spec.into());
            }
        }
    }
    Ok(serde_json::to_vec(&root)?)
}

impl Graph {
    /// Keep the full lock intact while pruning development-only paths.
    pub fn production(mut self, original: &[u8]) -> Result<Self> {
        self.root = manifest(&json(&project_input(original, true)?)?, true)?;
        let names: Set<_> = self.root.children().map(|(n, _)| n.clone()).collect();
        self.targets.retain(|n, _| names.contains(n));
        let mut queue: VecDeque<_> = self.targets.values().cloned().collect();
        let mut reachable = Set::new();
        while let Some(id) = queue.pop_front() {
            if reachable.insert(id.clone()) {
                queue.extend(self.packages[&id].targets.values().cloned());
            }
        }
        self.packages.retain(|id, _| reachable.contains(id));
        self.validate()?;
        Ok(self)
    }
}
pub mod foreign;
pub mod npm_layout;

#[test]
fn peer_tag_alternative_does_not_widen_range() {
    let s = ">=3.0.0 || >=4.0.0 || insiders";
    let req = peer_range(s).unwrap();
    assert!(req.matches(&version("4.1.11").unwrap()));
    assert!(!req.matches(&version("2.9.0").unwrap()));
    assert!(peer_range("insiders").is_err());
    assert!(range(s).is_err());
    assert!(peer_range(">=3 || https://example.org").is_err());
}
