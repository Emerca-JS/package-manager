#![forbid(unsafe_code)]
use anyhow::{Context, Result, bail, ensure};
use emerca::{LIMIT, replay, resolve};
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
fn run() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let lock = Path::new("./emerca.lock");
    let root = || read(Path::new("package.json"));
    let graph = match args.as_slice() {
        [cmd, flag] if cmd == "resolve" && flag == "--frozen-lockfile" => {
            replay(&root()?, &read(lock)?)?
        }
        [cmd, flag, dir] if cmd == "resolve" && flag == "--fixtures" => {
            let writer = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(".emerca.writer")?;
            writer
                .try_lock()
                .context("cannot acquire project writer lock")?;
            let input = root()?;
            let graph = resolve(&input, &read(&Path::new(dir).join("registry.json"))?)?;
            let bytes = graph.bytes()?;
            ensure!(replay(&input, &bytes)? == graph, "lock roundtrip failed");
            publish(lock, &bytes, || Ok(()))?;
            graph
        }
        _ => bail!("usage: emerca resolve (--fixtures <dir> | --frozen-lockfile)"),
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
