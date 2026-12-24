use crate::{Graph, acquisition::digest_keys, archive, planner, store::Store, tree::Tree};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

/// Populate a fresh, private node_modules staging directory. The caller owns publication.
pub fn materialize(graph: &Graph, cache: PathBuf, stage: &Path) -> Result<usize> {
    visit(graph, cache, stage, Tree::new(false))
}

pub fn verify_tree(graph: &Graph, cache: PathBuf, live: &Path) -> Result<usize> {
    visit(graph, cache, live, Tree::new(true))
}

fn visit(graph: &Graph, cache: PathBuf, stage: &Path, mut tree: Tree) -> Result<usize> {
    tree.root(stage)?;
    graph.validate()?;
    let plan = planner::plan(graph)?;
    visit_plan(&graph.packages, cache, stage, tree, &plan, false, None)
}
pub(crate) fn visit_plan(
    packages: &std::collections::BTreeMap<String, crate::Package>,
    cache: PathBuf,
    stage: &Path,
    mut tree: Tree,
    plan: &[(PathBuf, String)],
    npm: bool,
    progress: Option<&crate::acquisition::Progress>,
) -> Result<usize> {
    let store = Store::open(cache)?;
    let mut commands = BTreeSet::new();
    for (i, (relative, id)) in plan.iter().enumerate() {
        let package = &packages[id];
        let dest = stage.join(relative);
        let mut install = || -> Result<()> {
            let file = store
                .verified(&digest_keys(&package.dist.integrity)?)?
                .context("verified archive missing")?;
            let alias = id.rsplit("/node_modules/").next().unwrap();
            let alias = if npm { alias } else { &package.name };
            let modules = if alias.starts_with('@') {
                dest.parent().unwrap().parent().unwrap()
            } else {
                dest.parent().unwrap()
            };
            tree.directory(modules)?;
            tree.directory(dest.parent().unwrap())?;
            tree.directory(&dest)?;
            tree.begin_package();
            let manifest = archive::extract(file, &dest, package, &mut tree, npm)?;
            bins(modules, alias, &manifest, &mut commands, &mut tree)
        };
        install().with_context(|| format!("installing {id}"))?;
        if let Some(report) = progress {
            report(crate::acquisition::Event::Placed(
                i + 1,
                plan.len(),
                id.clone(),
            ));
        }
    }
    tree.finish()?;
    Ok(plan.len())
}

fn bins(
    modules: &Path,
    name: &str,
    manifest: &Value,
    commands: &mut BTreeSet<PathBuf>,
    tree: &mut Tree,
) -> Result<()> {
    ensure!(
        manifest.pointer("/directories/bin").is_none(),
        "unsupported directories.bin"
    );
    let Some(bin) = manifest.get("bin") else {
        return Ok(());
    };
    let mut add = |cmd: &str, value: &Value| -> Result<()> {
        archive::component(cmd)?;
        ensure!(
            cmd.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && !cmd.starts_with('.')
                && !matches!(
                    cmd.to_ascii_lowercase().as_str(),
                    "node" | "node.cmd" | "node.exe" | "node.bat" | "node.com"
                ),
            "invalid executable name"
        );
        let path = value.as_str().context("bin target must be a string")?;
        let path = path.strip_prefix("./").unwrap_or(path);
        ensure!(path.len() <= 1024, "bin path too long");
        for part in path.split('/') {
            archive::component(part)?;
            ensure!(
                part.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"@._-+ ".contains(&b))
                    && !part.eq_ignore_ascii_case("node_modules"),
                "unsafe bin target"
            );
        }
        let target = modules.join(name).join(path);
        ensure!(
            tree.contains_target(&target) && target.symlink_metadata()?.is_file(),
            "bin target must be a regular file"
        );
        let mut line = Vec::new();
        BufReader::new(File::open(&target)?.take(512)).read_until(b'\n', &mut line)?;
        let line = std::str::from_utf8(&line)?.trim_end_matches('\n');
        ensure!(
            matches!(
                line,
                "#! /usr/bin/env node"
                    | "#!/usr/bin/env node"
                    | "#!/usr/bin/node"
                    | "#!/usr/local/bin/node"
            ),
            "unsupported executable interpreter for {cmd}, expected a Node shebang"
        );
        let dir = modules.join(".bin");
        tree.directory(&dir)?;
        for suffix in ["", ".cmd"] {
            ensure!(
                commands.insert(dir.join(format!("{}{suffix}", cmd.to_ascii_lowercase()))),
                "conflicting executable {cmd}"
            );
        }
        let relative = format!("../{name}/{path}");
        #[cfg(unix)]
        {
            tree.executable(&target, &relative, &dir.join(cmd))?;
        }
        #[cfg(windows)]
        {
            let batch = format!(
                "@echo off\r\nsetlocal DisableDelayedExpansion\r\nnode \"%~dp0{}\" %*\r\n",
                relative.replace('/', "\\")
            );
            tree.file(
                &dir.join(format!("{cmd}.cmd")),
                batch.as_bytes(),
                batch.len() as u64,
            )?;
            let shell = format!("#!/bin/sh\nexec node \"$(dirname \"$0\")/{relative}\" \"$@\"\n");
            tree.file(&dir.join(cmd), shell.as_bytes(), shell.len() as u64)?;
        }
        Ok(())
    };
    if bin.is_string() {
        add(name.rsplit('/').next().unwrap(), bin)?;
    } else {
        let map = bin.as_object().context("unsupported bin declaration")?;
        ensure!(map.len() <= 1024, "too many executable declarations");
        for (cmd, path) in map {
            add(cmd, path)?;
        }
    }
    Ok(())
}
#[test]
fn rejects_unsafe_bins() {
    let dir = tempfile::tempdir().unwrap();
    for bin in [
        serde_json::json!({"../cmd":"file"}),
        serde_json::json!({"cmd":"../file"}),
        serde_json::json!("C:/bad"),
        serde_json::json!([]),
    ] {
        assert!(
            bins(
                dir.path(),
                "pkg",
                &serde_json::json!({"bin":bin}),
                &mut BTreeSet::new(),
                &mut Tree::new(false)
            )
            .is_err()
        );
    }
}
