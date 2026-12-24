use anyhow::{Context, Result, bail, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{self, DeserializeOwned, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use std::fmt;

// Walk ignored fields too. Value alone silently overwrites duplicate keys.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Check;
        impl<'de> Visitor<'de> for Check {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut map = serde_json::Map::new();
                while let Some(k) = a.next_key::<String>()? {
                    if map.contains_key(&k) {
                        return Err(de::Error::custom("duplicate JSON key"));
                    }
                    map.insert(k, a.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(map)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut v = vec![];
                while let Some(x) = a.next_element::<Unique>()? {
                    v.push(x.0)
                }
                Ok(Unique(Value::Array(v)))
            }
            fn visit_unit<E>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_str<E>(self, x: &str) -> Result<Unique, E> {
                Ok(Unique(x.into()))
            }
            fn visit_bool<E>(self, x: bool) -> Result<Unique, E> {
                Ok(Unique(x.into()))
            }
            fn visit_i64<E>(self, x: i64) -> Result<Unique, E> {
                Ok(Unique(x.into()))
            }
            fn visit_u64<E>(self, x: u64) -> Result<Unique, E> {
                Ok(Unique(x.into()))
            }
            fn visit_f64<E>(self, x: f64) -> Result<Unique, E> {
                Ok(Unique(x.into()))
            }
        }
        d.deserialize_any(Check)
    }
}
pub const LIMIT: usize = 8 * 1024 * 1024;
pub fn json(data: &[u8]) -> Result<Value> {
    ensure!(data.len() <= LIMIT, "input exceeds 8 MiB");
    Ok(serde_json::from_slice::<Unique>(data)
        .map_err(|e| {
            anyhow::anyhow!(
                "invalid JSON at {}:{}{}",
                e.line(),
                e.column(),
                if e.to_string().contains("duplicate JSON key") {
                    " (duplicate JSON key)"
                } else {
                    ""
                }
            )
        })?
        .0)
}
pub fn typed<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v)
        .map_err(|_| anyhow::anyhow!("missing, unknown or malformed record field"))
}
pub fn manifest(v: &Value, root: bool) -> Result<super::Requests> {
    let obj = v.as_object().context("expected manifest object")?;
    for key in [
        "overrides",
        "workspaces",
        "bundledDependencies",
        "bundleDependencies",
        "os",
        "cpu",
        "libc",
        "resolutions",
    ] {
        if obj.contains_key(key) {
            bail!("unsupported manifest field {key}")
        }
    }
    if let Some(engines) = obj.get("engines") {
        let engines = engines.as_object().context("invalid engines")?;
        if let Some(node) = engines.get("node") {
            let spec = node.as_str().context("invalid engines.node")?;
            let req = super::range(spec)?;
            static NODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let installed = NODE.get_or_init(|| {
                std::process::Command::new("node")
                    .arg("--version")
                    .env_remove("NODE_OPTIONS")
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .trim()
                            .trim_start_matches('v')
                            .to_owned()
                    })
                    .unwrap_or_default()
            });
            ensure!(!installed.is_empty(), "Node.js required ({spec})");
            ensure!(
                req.matches(&super::version(installed)?),
                "requires Node {spec}, found {installed}"
            );
        }
    }
    if root && obj.contains_key("devDependencies") {
        bail!("unsupported root devDependencies")
    }
    if let Some(n) = obj.get("name") {
        super::name(n.as_str().context("invalid name")?)?
    }
    if let Some(v) = obj.get("version") {
        super::version(v.as_str().context("invalid version")?)?;
    }
    let field = |k: &str| -> Result<super::Specs> {
        match obj.get(k) {
            None => Ok(Default::default()),
            Some(value) => {
                let specs: super::Specs =
                    typed(value.clone()).with_context(|| format!("invalid {k}"))?;
                for (n, s) in &specs {
                    super::name(n)?;
                    (if k == "peerDependencies" {
                        super::peer_range(s)
                    } else {
                        super::range(s)
                    })
                    .with_context(|| format!("{k} of {n}"))?;
                }
                Ok(specs)
            }
        }
    };
    let mut required = field("dependencies")?;
    let optional = field("optionalDependencies")?;
    let peers = field("peerDependencies")?;
    let mut optional_peers = std::collections::BTreeSet::new();
    if let Some(meta) = obj.get("peerDependenciesMeta") {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PeerMeta {
            optional: bool,
        }
        for (n, data) in meta.as_object().context("invalid peerDependenciesMeta")? {
            ensure!(peers.contains_key(n), "metadata for undeclared peer");
            if typed::<PeerMeta>(data.clone())?.optional {
                optional_peers.insert(n.clone());
            }
        }
    }
    for n in optional.keys() {
        required.remove(n);
    }
    ensure!(
        peers
            .keys()
            .all(|n| !optional.contains_key(n) && !required.contains_key(n)),
        "overlapping peer and dependency declarations"
    );
    Ok(super::Requests {
        required,
        optional,
        peers,
        optional_peers,
    })
}
