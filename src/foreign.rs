use super::*;
use serde_json::{Value, json as record};

pub const FOREIGN: [&str; 5] = [
    "npm-shrinkwrap.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
];

fn pin(id: &str) -> Result<(&str, &str)> {
    let (n, v) = id.rsplit_once('@').context("missing package pin")?;
    name(n)?;
    version(v)?;
    Ok((n, v))
}
fn archive(n: &str, v: &str) -> String {
    format!("{ORIGIN}/{n}/-/{}-{v}.tgz", n.rsplit('/').next().unwrap())
}
fn add(
    records: &mut Vec<Value>,
    n: &str,
    v: &str,
    integrity: &str,
    url: &str,
    mut meta: Value,
) -> Result<()> {
    name(n)?;
    version(v)?;
    ensure!(
        meta.is_object() && meta.get("name").is_none_or(|x| x == n),
        "aliases unsupported"
    );
    ensure!(
        meta.get("link").is_none() && meta.get("inBundle").is_none(),
        "linked or bundled package"
    );
    meta["name"] = n.into();
    meta["version"] = v.into();
    meta["dist"] = record!({"integrity":integrity,"tarball":url});
    records.push(meta);
    Ok(())
}
fn string(v: &Value) -> Result<&str> {
    v.as_str().context("missing lockfile string")
}
fn object(v: &Value) -> Result<&serde_json::Map<String, Value>> {
    v.as_object().context("expected lockfile object")
}

// Bun's generated text format permits trailing commas outside strings.
fn bun_json(data: &[u8]) -> Result<Value> {
    let mut out = data.to_vec();
    let (mut quoted, mut escaped) = (false, false);
    for (i, &b) in data.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b',' if !quoted
                && matches!(
                    data[i + 1..].iter().find(|b| !b.is_ascii_whitespace()),
                    Some(b'}' | b']')
                ) =>
            {
                out[i] = b' '
            }
            _ => (),
        }
    }
    json(&out)
}
fn structured(root: &[u8], data: &[u8], bun: bool) -> Result<Vec<Value>> {
    let doc = if bun { bun_json(data)? } else { json(data)? };
    let rev = doc["lockfileVersion"]
        .as_u64()
        .context("missing lockfile version")?;
    let packages = object(&doc["packages"])?;
    let source = if bun {
        ensure!(
            matches!(rev, 1 | 2)
                && object(&doc["workspaces"])?.len() == 1
                && doc.get("overrides").is_none()
                && doc.get("patchedDependencies").is_none(),
            "unsupported Bun configuration"
        );
        &doc["workspaces"][""]
    } else {
        ensure!(matches!(rev, 2 | 3), "requires npm lock v2/v3");
        &doc["packages"][""]
    };
    let expected = manifest(&json(root)?, true)?;
    let actual = project_input(&serde_json::to_vec(source)?, false)?;
    ensure!(
        manifest(&json(&actual)?, true)? == expected,
        "foreign lock root differs from package.json"
    );
    let mut records = vec![];
    for (key, item) in packages {
        if bun {
            let tuple = item.as_array().context("invalid Bun pin")?;
            ensure!(tuple.len() == 4 && tuple[1] == "", "unsupported Bun source");
            let (n, v) = pin(string(&tuple[0])?)?;
            ensure!(key == n, "nested or aliased Bun dependency");
            add(
                &mut records,
                n,
                v,
                string(&tuple[3])?,
                &archive(n, v),
                tuple[2].clone(),
            )?;
        } else if !key.is_empty() {
            let n = key
                .strip_prefix("node_modules/")
                .context("unsupported workspace path")?;
            add(
                &mut records,
                n,
                string(&item["version"])?,
                string(&item["integrity"])?,
                string(&item["resolved"])?,
                item.clone(),
            )?;
        }
    }
    Ok(records)
}

fn unquote(s: &str) -> &str {
    for c in ['"', '\''] {
        if let Some(v) = s.strip_prefix(c).and_then(|v| v.strip_suffix(c)) {
            return v;
        }
    }
    s
}
fn yarn(data: &str) -> Result<Vec<Value>> {
    ensure!(
        data.lines().any(|l| l == "# yarn lockfile v1"),
        "only Yarn Classic with SHA-512 is supported"
    );
    let mut entries: Map<String, Value> = Map::new();
    let mut key = String::new();
    let mut field = "";
    for line in data
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let s = line.trim();
        match line.len() - s.len() {
            0 => {
                let header = s.strip_suffix(':').context("invalid Yarn selector")?;
                let mut package = None;
                for selector in header.split(", ") {
                    let (n, r) = unquote(selector)
                        .rsplit_once('@')
                        .context("invalid selector")?;
                    name(n)?;
                    range(r)?;
                    ensure!(
                        package.replace(n).is_none_or(|old| old == n),
                        "mixed Yarn selectors"
                    );
                }
                key = package.context("missing selector")?.into();
                ensure!(
                    entries.insert(key.clone(), record!({})).is_none(),
                    "multiple Yarn versions for {key}"
                );
                field = "";
            }
            2 => {
                let item = entries.get_mut(&key).context("missing Yarn entry")?;
                let (k, v) = if let Some(k) = s.strip_suffix(':') {
                    ensure!(
                        matches!(k, "dependencies" | "optionalDependencies"),
                        "unsupported Yarn section"
                    );
                    field = k;
                    (k, record!({}))
                } else {
                    let (k, v) = s.split_once(' ').context("invalid Yarn field")?;
                    ensure!(
                        matches!(k, "resolved" | "version" | "integrity"),
                        "unsupported Yarn field"
                    );
                    field = "";
                    (k, unquote(v).into())
                };
                ensure!(item.get(k).is_none(), "duplicate Yarn field");
                item[k] = v;
            }
            4 if !field.is_empty() => {
                let (n, r) = s.split_once(' ').context("invalid Yarn dependency")?;
                let deps = &mut entries.get_mut(&key).unwrap()[field];
                ensure!(deps.get(unquote(n)).is_none(), "duplicate Yarn dependency");
                deps[unquote(n)] = unquote(r).into();
            }
            _ => bail!("unsupported Yarn syntax"),
        }
    }
    let mut records = vec![];
    for (n, item) in entries {
        let url = string(&item["resolved"])?
            .split('#')
            .next()
            .unwrap()
            .replacen(
                "https://registry.yarnpkg.com/",
                "https://registry.npmjs.org/",
                1,
            );
        add(
            &mut records,
            &n,
            string(&item["version"])?,
            string(&item["integrity"])?,
            &url,
            item.clone(),
        )?;
    }
    Ok(records)
}

fn pnpm(root: &[u8], text: &str) -> Result<Vec<Value>> {
    let mut pins = Specs::new();
    let mut snapshots: Map<String, Specs> = Map::new();
    let mut roots = Specs::new();
    let mut selectors = Specs::new();
    let (mut section, mut key, mut field) = ("", "", "");
    let mut seen = Set::new();
    for line in text.lines().filter(|s| !s.is_empty()) {
        let s = line.trim_start_matches(' ');
        let depth = line.len() - s.len();
        let (k, value) = s.split_once(':').context("unsupported pnpm syntax")?;
        let k = unquote(k);
        let value = unquote(value.trim());
        match (depth, section, k, value) {
            (0, _, _, _) => {
                ensure!(seen.insert(k), "duplicate pnpm section");
                ensure!(
                    matches!(
                        (k, value),
                        ("lockfileVersion", "9.0")
                            | ("settings" | "importers" | "packages" | "snapshots", "")
                    ),
                    "requires pnpm v9 lock with one importer and no overrides"
                );
                section = k;
                key = "";
                field = "";
            }
            (
                2,
                "settings",
                "autoInstallPeers" | "excludeLinksFromLockfile" | "injectWorkspacePackages",
                "true" | "false",
            ) => (),
            (2, "importers", ".", "") => (),
            (4, "importers", "dependencies" | "devDependencies" | "optionalDependencies", "") => {
                field = k;
            }
            (6, "importers", _, "") if !field.is_empty() => {
                name(k)?;
                key = k;
            }
            (8, "importers", "specifier", _) => {
                ensure!(
                    selectors.insert(key.into(), value.into()).is_none(),
                    "duplicate specifier"
                );
            }
            (8, "importers", "version", _) => {
                version(value)?;
                ensure!(
                    roots.insert(key.into(), value.into()).is_none(),
                    "duplicate root"
                );
            }
            (2, "packages", _, "") => {
                pin(k)?;
                key = k;
            }
            (4, "packages", "resolution", _) => {
                let hash = value
                    .strip_prefix("{integrity: ")
                    .and_then(|v| v.strip_suffix('}'))
                    .context("unsupported pnpm resolution")?;
                ensure!(
                    pins.insert(key.into(), hash.into()).is_none(),
                    "duplicate pin"
                );
            }
            (4, "packages", "engines" | "hasBin", _) => (),
            (2, "snapshots", _, "" | "{}") => {
                pin(k)?;
                key = k;
                field = "";
                ensure!(
                    snapshots.insert(k.into(), Specs::new()).is_none(),
                    "duplicate snapshot"
                );
            }
            (4, "snapshots", "dependencies", "") => field = k,
            (6, "snapshots", _, _) if field == "dependencies" => {
                version(value)?;
                ensure!(
                    snapshots
                        .get_mut(key)
                        .context("missing snapshot")?
                        .insert(k.into(), value.into())
                        .is_none(),
                    "duplicate edge"
                );
            }
            _ => bail!("unsupported pnpm layout or dependency context"),
        }
    }
    let expected = manifest(&json(root)?, true)?;
    ensure!(
        seen.contains("lockfileVersion")
            && seen.contains("importers")
            && pins.keys().eq(snapshots.keys())
            && roots.keys().eq(selectors.keys())
            && expected
                .children()
                .map(|(n, s)| (n.clone(), s.clone()))
                .collect::<Specs>()
                == selectors,
        "stale or incomplete pnpm lock"
    );
    for edges in snapshots.values().chain([&roots]) {
        for (n, v) in edges {
            ensure!(pins.contains_key(&format!("{n}@{v}")), "missing pnpm pin");
        }
    }
    ensure!(pins.len() <= NODES, "package limit exceeded");
    let rt = tokio::runtime::Runtime::new()?;
    let client = registry::RegistryClient::new(std::sync::Arc::new(|_| {}))?;
    let mut result = vec![];
    for (id, hash) in pins {
        let (n, v) = pin(&id)?;
        let exact = rt
            .block_on(client.exact(n, v))?
            .context("missing locked package")?;
        ensure!(
            exact["dist"]["integrity"] == hash,
            "pnpm integrity differs from registry"
        );
        let req = manifest(&exact, false)?;
        ensure!(
            req.required.keys().eq(snapshots[&id].keys())
                && req.optional.is_empty()
                && req.peers.is_empty(),
            "unsupported pnpm dependency edges"
        );
        let meta = record!({"dependencies":req.required});
        add(
            &mut result,
            n,
            v,
            &hash,
            string(&exact["dist"]["tarball"])?,
            meta,
        )?;
    }
    Ok(result)
}

pub fn import(root: &[u8], file: &str, data: &[u8]) -> Result<Graph> {
    let records = match file {
        "package-lock.json" | "npm-shrinkwrap.json" => structured(root, data, false)?,
        "bun.lock" => structured(root, data, true)?,
        "yarn.lock" => yarn(std::str::from_utf8(data)?)?,
        "pnpm-lock.yaml" => pnpm(root, std::str::from_utf8(data)?)?,
        _ => bail!("unsupported lockfile format"),
    };
    let mut names = Set::new();
    for item in &records {
        ensure!(
            names.insert(string(&item["name"])?),
            "multiple versions require explicit context migration"
        );
    }
    let graph = resolve(root, &serde_json::to_vec(&records)?)?;
    ensure!(
        graph.packages.len() == records.len(),
        "unreachable foreign lock entries"
    );
    Ok(graph)
}
