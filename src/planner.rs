//! Plan against an already validated lock graph without touching the filesystem.
use crate::{EDGES, Graph, Map, Set, archive::component};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;

// Each installed package owns a node_modules scope. Scope zero is the project.
// Indices remain stable as the breadth-first queue grows.
struct Scope<'a> {
    path: PathBuf,
    id: &'a str,
    parent: Option<usize>,
    depth: usize,
    providers: Map<&'a str, &'a str>,
    slots: Map<&'a str, usize>,
}

fn lookup<'a>(tree: &[Scope<'a>], mut at: usize, name: &str) -> Option<&'a str> {
    loop {
        // Ignore reservations here, so this checks actual physical visibility.
        if let Some(&child) = tree[at].slots.get(name)
            && tree[child].parent == Some(at)
        {
            return Some(tree[child].id);
        }
        at = tree[at].parent?;
    }
}

pub(crate) fn plan(graph: &Graph) -> Result<Vec<(PathBuf, String)>> {
    let mut peers = Set::new();
    let mut omitted = Set::new();
    for (requests, targets) in std::iter::once((&graph.root, &graph.targets))
        .chain(graph.packages.values().map(|p| (&p.requests, &p.targets)))
    {
        peers.extend(requests.peers.keys());
        omitted.extend(
            requests
                .optional
                .keys()
                .filter(|n| !targets.contains_key(*n)),
        );
    }
    for package in graph.packages.values() {
        for part in package.name.split('/') {
            component(part).with_context(|| format!("unsafe package path {}", package.name))?;
            ensure!(
                part != "node_modules",
                "reserved component in {}",
                package.name
            );
        }
    }

    let mut tree = vec![Scope {
        path: PathBuf::new(),
        id: "",
        parent: None,
        depth: 0,
        providers: Map::new(),
        slots: Map::new(),
    }];
    let mut work = 0;
    let mut at = 0;
    while at < tree.len() {
        let (requests, targets) = if at == 0 {
            (&graph.root, &graph.targets)
        } else {
            let p = &graph.packages[tree[at].id];
            (&p.requests, &p.targets)
        };
        let mut env = tree[at].providers.clone();
        for (name, id) in targets {
            if peers.contains(name) {
                env.insert(name.as_str(), id.as_str());
            }
        }
        work += requests.required.len()
            + requests.optional.len()
            + requests.peers.len()
            + targets.len() * env.len();
        ensure!(work <= 65536, "physical peer context limit exceeded");

        for (name, id) in targets {
            let mut owner = at;
            let mut reuse = None;
            while let Some(parent) = tree[owner].parent {
                // A different sibling set can change peer bindings even for
                // descendants.
                if tree[owner].providers != env {
                    break;
                }
                if let Some(&child) = tree[parent].slots.get(name.as_str()) {
                    if tree[child].id == id {
                        reuse = Some(child);
                        owner = parent;
                    }
                    break;
                }
                owner = parent;
            }
            let child = if let Some(index) = reuse {
                index
            } else {
                // Don't expose an omitted optional to another branch.
                if omitted.contains(name) {
                    owner = at;
                }
                let depth = tree[owner].depth + 1;
                ensure!(
                    depth <= 64 && tree.len() <= EDGES,
                    "placement limit exceeded at {id}"
                );
                let mut path = tree[owner].path.clone();
                if owner != 0 {
                    path.push("node_modules");
                }
                path.push(name);
                tree.push(Scope {
                    path,
                    id,
                    parent: Some(owner),
                    depth,
                    providers: env.clone(),
                    slots: Map::new(),
                });
                tree.len() - 1
            };
            // Reserve every skipped slot. A later branch must not insert a
            // conflicting version between this consumer and its provider.
            let mut slot = at;
            loop {
                tree[slot].slots.insert(name, child);
                if slot == owner {
                    break;
                }
                slot = tree[slot].parent.context("invalid placement ancestry")?;
            }
        }
        at += 1;
    }

    for (at, scope) in tree.iter().enumerate() {
        let (requests, targets) = if at == 0 {
            (&graph.root, &graph.targets)
        } else {
            let p = &graph.packages[scope.id];
            (&p.requests, &p.targets)
        };
        for (name, _) in requests.children() {
            ensure!(
                lookup(&tree, at, name) == targets.get(name).map(String::as_str),
                "unsupported dependency shadowing of {name} at {}",
                scope.path.display()
            );
        }
        for name in requests.peers.keys() {
            ensure!(
                lookup(&tree, at, name) == scope.providers.get(name.as_str()).copied(),
                "unsupported peer placement of {name} at {}",
                scope.path.display()
            );
        }
    }
    Ok(tree
        .into_iter()
        .skip(1)
        .map(|s| (s.path, s.id.to_owned()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{replay, resolve};
    use serde_json::json;

    #[test]
    fn stable_diamond_cycle_and_conflict() {
        let graph = replay(
            include_bytes!("../tests/data/package.json"),
            include_bytes!("../tests/data/emerca.lock"),
        )
        .unwrap();
        let paths = plan(&graph).unwrap();
        assert_eq!(paths, plan(&graph).unwrap());
        assert_eq!(paths.len(), 5);
        for (path, id) in [
            ("@scope/leaf", "@scope/leaf@1.0.0"),
            ("x", "x@1.0.0"),
            ("b/node_modules/x", "x@2.0.0"),
        ] {
            assert!(paths.contains(&(path.into(), id.into())));
        }
    }

    #[test]
    fn omitted_optional_is_not_exposed_by_hoisting() {
        let root = br#"{"dependencies":{"a":"1"},"optionalDependencies":{"x":"3"}}"#;
        let graph = resolve(root, include_bytes!("../tests/data/registry.json")).unwrap();
        let paths = plan(&graph).unwrap();
        assert!(paths.contains(&("a/node_modules/x".into(), "x@1.0.0".into())));
    }

    #[test]
    fn reserved_device_package_is_rejected_on_every_host() {
        let root = br#"{"dependencies":{"con.txt":"1"}}"#;
        let base: serde_json::Value =
            serde_json::from_slice(include_bytes!("../tests/data/registry.json")).unwrap();
        let registry = json!([{"name":"con.txt","version":"1.0.0","dist":base[0]["dist"]}]);
        let graph = resolve(root, &serde_json::to_vec(&registry).unwrap()).unwrap();
        assert!(plan(&graph).unwrap_err().to_string().contains("con.txt"));
    }

    #[test]
    fn later_branch_cannot_shadow_an_earlier_lookup() {
        let root = br#"{"dependencies":{"a":"1","b":"1","c":"1","x":"1"}}"#;
        let base: serde_json::Value =
            serde_json::from_slice(include_bytes!("../tests/data/registry.json")).unwrap();
        let pkg = |name: &str, version: &str, deps: serde_json::Value| json!({"name":name, "version":version, "dependencies":deps, "dist":base[0]["dist"]});
        let registry = [
            pkg("a", "1.0.0", json!({"b":"2","c":"2"})),
            pkg("b", "1.0.0", json!({})),
            pkg("b", "2.0.0", json!({"x":"1"})),
            pkg("c", "1.0.0", json!({})),
            pkg("c", "2.0.0", json!({"x":"2"})),
            pkg("x", "1.0.0", json!({})),
            pkg("x", "2.0.0", json!({})),
        ];
        let graph = resolve(root, &serde_json::to_vec(&registry).unwrap()).unwrap();
        assert!(
            plan(&graph)
                .unwrap()
                .contains(&("a/node_modules/c/node_modules/x".into(), "x@2.0.0".into()))
        );
    }

    #[test]
    fn sibling_peer_contexts_stay_separate() {
        let mut registry: serde_json::Value =
            serde_json::from_slice(include_bytes!("../tests/data/registry.json")).unwrap();
        for p in registry.as_array_mut().unwrap() {
            if p["name"] == "@scope/leaf" {
                p["peerDependencies"] = json!({"x":"1 || 2"});
            }
            if p["name"] == "x" {
                p["dependencies"] = json!({});
            }
        }
        let graph = resolve(
            include_bytes!("../tests/data/package.json"),
            &serde_json::to_vec(&registry).unwrap(),
        )
        .unwrap();
        let paths = plan(&graph).unwrap();
        for parent in ["a", "b"] {
            assert!(paths.contains(&(
                PathBuf::from(parent).join("node_modules/@scope/leaf"),
                "@scope/leaf@1.0.0".into()
            )));
        }
    }
}
