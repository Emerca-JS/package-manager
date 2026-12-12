#![forbid(unsafe_code)]
mod terminal;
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
    Ok(file)
}
fn generate(input: &[u8], graph: &emerca::Graph, lock: &Path) -> Result<()> {
    let bytes = graph.bytes()?;
    ensure!(replay(input, &bytes)? == *graph, "lock roundtrip failed");
    publish(lock, &bytes, || Ok(()))
}
fn fetch(args: &[std::ffi::OsString], lock: &Path) -> Result<()> {
    let (mut offline, mut quiet, mut verbose, mut jobs) = (false, false, false, 8);
    let mut flags = args.iter();
    while let Some(flag) = flags.next() {
        match flag.to_str() {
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
            _ => bail!("usage: emerca fetch [--offline] [--jobs 1..32] [--quiet | --verbose]"),
        }
    }
    ensure!(!(quiet && verbose), "choose quiet or verbose");
    ensure!((1..=32).contains(&jobs), "concurrency must be 1 to 32");
    terminal::run(quiet, verbose, |progress| {
        let rt = tokio::runtime::Runtime::new()?;
        let client = RegistryClient::new(progress)?;
        let input = read(Path::new("package.json"))?;
        let graph = if lock.try_exists()? {
            replay(&input, &read(lock)?)?
        } else {
            ensure!(!offline, "offline fetch requires emerca.lock");
            let _writer = writer()?;
            ensure!(!lock.try_exists()?, "lock appeared during fetch, retry");
            let graph = resolve_registry(&input, &client, &rt)?;
            generate(&input, &graph, lock)?;
            graph
        };
        let store = global_store()?;
        rt.block_on(async {
            tokio::select! {
                result=client.acquire(&graph,store,jobs,offline)=>result,
                signal=tokio::signal::ctrl_c()=>{signal?;bail!("acquisition cancelled")}
            }
        })
    })
}
fn run() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let lock = Path::new("./emerca.lock");
    let root = || read(Path::new("package.json"));
    let graph = match args.as_slice() {
        [cmd, flags @ ..] if cmd == "fetch" => return fetch(flags, lock),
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
            replay(&root()?, &read(lock)?)?
        }
        [cmd, flag, dir] if cmd == "resolve" && flag == "--fixtures" => {
            let _writer = writer()?;
            let input = root()?;
            let graph = resolve(&input, &read(&Path::new(dir).join("registry.json"))?)?;
            generate(&input, &graph, lock)?;
            graph
        }
        _ => bail!(
            "usage: emerca resolve (--fixtures <dir> | --frozen-lockfile | --registry) or emerca fetch [--offline] [--jobs N] [-q | -v]"
        ),
    };
    println!("{}", graph.summary());
    Ok(())
}
fn main() -> std::process::ExitCode {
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
