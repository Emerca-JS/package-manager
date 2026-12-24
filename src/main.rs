#![forbid(unsafe_code)]
mod commands;
mod runner;
mod terminal;
mod transaction;
use anyhow::{Context, Result, bail, ensure};
use emerca::{LIMIT, replay, resolve};
use emerca::{
    acquisition::global_store,
    registry::{RegistryClient, resolve_registry},
};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
fn read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= LIMIT,
        "{} exceeds input limit",
        path.display()
    );
    Ok(bytes)
}
fn publish(path: &Path, bytes: &[u8], before_commit: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().context("missing project directory")?)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    before_commit()?;
    temp.persist(path)?;
    Ok(())
}
fn writer() -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(".emerca.writer")?;
    file.try_lock()
        .context("cannot acquire project writer lock")?;
    transaction::recover(Path::new("."))?;
    Ok(file)
}
fn generate(input: &[u8], graph: &emerca::Graph, lock: &Path) -> Result<()> {
    let bytes = graph.bytes()?;
    ensure!(replay(input, &bytes)? == *graph, "lock roundtrip failed");
    publish(lock, &bytes, || Ok(()))
}
fn fetch(mut frozen: bool, install: bool, args: &[std::ffi::OsString], lock: &Path) -> Result<()> {
    let (mut offline, mut quiet, mut verbose, mut jobs) = (false, false, false, 8);
    let mut edit = None;
    let mut refresh = false;
    let mut production = false;
    let mut flags = args.iter();
    while let Some(flag) = flags.next() {
        match flag.to_str() {
            Some("add" | "remove" | "rm" | "uninstall" | "update" | "up" | "upgrade")
                if install && !frozen && args.first() == Some(flag) =>
            {
                edit = Some(args);
                refresh = true;
                break;
            }
            Some("--immutable" | "--frozen-lockfile") => frozen = true,
            Some("--ignore-scripts") if install => {}
            Some("--production" | "--prod" | "--omit=dev") => production = true,
            Some("--offline") => offline = true,
            Some("--quiet" | "-q") => quiet = true,
            Some("--verbose" | "-v") => verbose = true,
            Some("--jobs") => {
                jobs = flags
                    .next()
                    .and_then(|x| x.to_str())
                    .context("missing job count")?
                    .parse()?
            }
            _ => bail!(
                "usage: emerca fetch|install [--offline] [--jobs 1..32] [--quiet | --verbose]"
            ),
        }
    }
    ensure!(!(quiet && verbose), "choose quiet or verbose");
    ensure!((1..=32).contains(&jobs), "concurrency must be 1 to 32");
    let _project = install.then(writer).transpose()?;
    let mut installed = None;
    terminal::run(quiet, verbose, |progress| {
        let rt = tokio::runtime::Runtime::new()?;
        let client = RegistryClient::new(progress.clone())?;
        let phase = |s| progress(emerca::acquisition::Event::Phase(s));
        phase("Resolve dependencies");
        let original = read(Path::new("package.json"))?;
        let changed = edit
            .map(|args| commands::edit(&original, args))
            .transpose()?
            .flatten();
        let input = emerca::project_input(changed.as_deref().unwrap_or(&original), false)?;
        let existing = if install {
            transaction::read_lock(lock)?
        } else {
            lock.try_exists()?.then(|| read(lock)).transpose()?
        };
        let npm_path = Path::new("package-lock.json");
        if !refresh
            && (existing.as_ref().is_some_and(|b| {
                serde_json::from_slice::<serde_json::Value>(b).is_ok_and(|v| v["schema"] == 3)
            }) || (install
                && existing.is_none()
                && !frozen
                && !offline
                && npm_path.try_exists()?))
        {
            let source = match &existing {
                Some(b) => b.clone(),
                None => read(npm_path)?,
            };
            let layout = emerca::npm_layout::Layout::open(&original, &source, production)?;
            let store = global_store()?;
            rt.block_on(async {
                tokio::select! {
                result=layout.acquire(&client, store.clone(), jobs, offline)=>result,
                signal=tokio::signal::ctrl_c()=>{signal?;bail!("acquisition cancelled")}
                }
            })?;
            if !install {
                return Ok(());
            }
            phase("Verify installation");
            installed = Some(transaction::install(
                Path::new("."),
                &layout.bytes,
                existing.as_deref(),
                None,
                |live| layout.place(store.clone(), live, true, &progress),
                |stage| {
                    phase("Extract and link packages");
                    let count = layout.place(store.clone(), stage, false, &progress)?;
                    ensure!(
                        read(Path::new("package.json"))? == original
                            && (existing.is_some() || read(npm_path)? == source),
                        "project changed"
                    );
                    phase("Commit node_modules");
                    Ok(count)
                },
            )?);
            return Ok(());
        }
        let graph = if let Some(bytes) = existing.as_ref().filter(|_| !refresh) {
            replay(&input, bytes)?
        } else {
            ensure!(
                !offline && !frozen,
                "offline {} requires emerca.lock",
                if install { "install" } else { "fetch" }
            );
            let _writer = (!install).then(writer).transpose()?;
            ensure!(
                refresh || !lock.try_exists()?,
                "lock appeared during fetch, retry"
            );
            let graph = resolve_registry(&input, &client, &rt)?;
            if !install {
                generate(&input, &graph, lock)?;
            }
            graph
        };
        let bytes = match existing.as_ref().filter(|_| !refresh) {
            Some(bytes) => bytes.clone(),
            None => graph.bytes()?,
        };
        ensure!(replay(&input, &bytes)? == graph, "lock roundtrip failed");
        let graph = if production {
            graph.production(&original)?
        } else {
            graph
        };
        let store = global_store()?;
        rt.block_on(async {
            tokio::select! {
                result=client.acquire(&graph,store.clone(),jobs,offline)=>result,
                signal=tokio::signal::ctrl_c()=>{signal?;bail!("acquisition cancelled")}
            }
        })?;
        if install {
            phase("Verify installation");
            installed = Some(transaction::install(
                Path::new("."),
                &bytes,
                existing.as_deref(),
                changed.as_deref().map(|b| (original.as_slice(), b)),
                |live| emerca::verify_tree(&graph, store.clone(), live),
                |stage| {
                    phase("Extract and link packages");
                    let count = emerca::materialize(&graph, store.clone(), stage)?;
                    ensure!(
                        read(Path::new("package.json"))? == original,
                        "manifest changed during install"
                    );
                    phase("Commit node_modules");
                    Ok(count)
                },
            )?);
        }
        Ok(())
    })?;
    if let Some(count) = installed
        && !quiet
    {
        eprintln!("Installed {count} packages. Lifecycle scripts disabled.");
    }
    Ok(())
}
fn run() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let lock = Path::new("./emerca.lock");
    let root = || emerca::project_input(&read(Path::new("package.json"))?, false);
    if args.first().is_some_and(|s| s == "import") {
        let _writer = writer()?;
        let mut candidates = vec![];
        for file in emerca::foreign::FOREIGN {
            if Path::new(file).try_exists()? {
                candidates.push(file);
            }
        }
        let file = match args.as_slice() {
            [_] if candidates.len() == 1 => candidates[0],
            [_, file] => file
                .to_str()
                .filter(|f| candidates.contains(f))
                .context("expected existing supported lockfile in project root")?,
            _ => bail!(
                "specify one source: emerca import package-lock.json | npm-shrinkwrap.json | pnpm-lock.yaml | yarn.lock | bun.lock"
            ),
        };
        ensure!(
            !lock.try_exists()?,
            "emerca.lock already exists; refusing to replace it"
        );
        let input = root()?;
        let data = read(Path::new(file))?;
        let graph = emerca::foreign::import(&input, file, &data)?;
        let bytes = graph.bytes()?;
        ensure!(
            replay(&input, &bytes)? == graph && root()? == input && read(Path::new(file))? == data,
            "inputs changed during import"
        );
        let mut temp = tempfile::NamedTempFile::new_in(".")?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(lock)?;
        println!("Imported {file} into emerca.lock. {}", graph.summary());
        return Ok(());
    }
    if args.is_empty() {
        return fetch(false, true, &args, lock);
    }
    if matches!(
        args[0].to_str(),
        Some("add" | "remove" | "rm" | "uninstall" | "update" | "up" | "upgrade")
    ) {
        return fetch(false, true, &args, lock);
    }
    if matches!(args[0].to_str(), Some("install" | "i"))
        && args
            .get(1)
            .is_some_and(|x| !x.to_string_lossy().starts_with('-'))
    {
        let mut add = args;
        add[0] = "add".into();
        return fetch(false, true, &add, lock);
    }
    if commands::dispatch(&args)? {
        return Ok(());
    }
    let graph = match args.as_slice() {
        [cmd, flags @ ..] if cmd == "fetch" || cmd == "install" || cmd == "i" || cmd == "ci" => {
            return fetch(cmd == "ci", cmd != "fetch", flags, lock);
        }
        [cmd, flag] if cmd == "resolve" && flag == "--registry" => {
            let _writer = writer()?;
            let input = root()?;
            let rt = tokio::runtime::Runtime::new()?;
            let client = RegistryClient::new(std::sync::Arc::new(|_| {}))?;
            let graph = resolve_registry(&input, &client, &rt)?;
            generate(&input, &graph, lock)?;
            graph
        }
        [cmd, flag] if cmd == "resolve" && flag == "--frozen-lockfile" => {
            let bytes = read(lock)?;
            if serde_json::from_slice::<serde_json::Value>(&bytes)?["schema"] == 3 {
                emerca::npm_layout::Layout::open(&read(Path::new("package.json"))?, &bytes, false)?;
                println!("Validated locked npm layout");
                return Ok(());
            }
            replay(&root()?, &bytes)?
        }
        [cmd, flag, dir] if cmd == "resolve" && flag == "--fixtures" => {
            let _writer = writer()?;
            let input = root()?;
            let graph = resolve(&input, &read(&Path::new(dir).join("registry.json"))?)?;
            generate(&input, &graph, lock)?;
            graph
        }
        _ => bail!(
            "usage: emerca resolve (--fixtures <dir> | --frozen-lockfile | --registry) or emerca fetch|install [--offline] [--jobs N] [-q | -v]"
        ),
    };
    println!("{}", graph.summary());
    Ok(())
}
fn main() -> std::process::ExitCode {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "exec" || s == "x")
    {
        match runner::launch(&std::env::args_os().skip(2).collect::<Vec<_>>()) {
            Ok(status) => std::process::exit(status.code().unwrap_or(1)),
            Err(e) => {
                eprintln!("emerca exec: {e:#}");
                return std::process::ExitCode::FAILURE;
            }
        }
    }
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("emerca: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
#[test]
fn interrupted_commit_preserves_previous_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("emerca.lock");
    std::fs::write(&path, b"old").unwrap();
    assert!(publish(&path, b"new", || bail!("injected")).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"old");
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}
