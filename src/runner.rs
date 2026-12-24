use anyhow::{Context, Result, ensure};
use std::{env, ffi::OsString, process::Command};
pub fn spawn(cmd: Command) -> Result<std::process::ExitStatus> {
    spawn_with(cmd, None)
}
fn spawn_with(
    mut cmd: Command,
    extra: Option<std::path::PathBuf>,
) -> Result<std::process::ExitStatus> {
    let bin = env::current_dir()?.join("node_modules/.bin");
    let path = env::var_os("PATH").context("PATH missing")?;
    cmd.env_clear().env(
        "PATH",
        env::join_paths(
            extra
                .into_iter()
                .chain(std::iter::once(bin))
                .chain(env::split_paths(&path)),
        )?,
    );
    for key in [
        "SystemRoot",
        "WINDIR",
        "PATHEXT",
        "ComSpec",
        "TEMP",
        "TMP",
        "TMPDIR",
        "HOME",
        "USERPROFILE",
        "LANG",
        "TERM",
    ] {
        if let Some(v) = env::var_os(key) {
            cmd.env(key, v);
        }
    }
    cmd.env("DO_NOT_TRACK", "1");
    Ok(cmd.status()?)
}

pub fn launch(args: &[OsString]) -> Result<std::process::ExitStatus> {
    let local_only = args.first().is_some_and(|x| x == "--no-install");
    let args = if local_only || args.first().is_some_and(|x| x == "--yes" || x == "-y") {
        &args[1..]
    } else {
        args
    };
    let args = if args.first().is_some_and(|x| x == "--") {
        &args[1..]
    } else {
        args
    };
    let (program, rest) = args
        .split_first()
        .context("usage: emercax PROGRAM [ARGS...]")?;
    ensure!(!program.is_empty(), "missing command");
    let mut cmd = Command::new(program);
    let mut found = false;
    if let Some(name) = program.to_str().filter(|s| {
        !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
    }) {
        let dir = env::current_dir()?;
        for root in dir.ancestors() {
            let modules = root.join("node_modules");
            let bin = modules.join(".bin");
            #[cfg(windows)]
            {
                let shim = bin.join(format!("{name}.cmd"));
                if !shim.is_file() {
                    continue;
                }
                ensure!(shim.metadata()?.len() <= 8192, "oversized command shim");
                let batch = std::fs::read_to_string(shim)?;
                let relative = batch
                    .lines()
                    .find_map(|s| {
                        s.strip_prefix("node \"%~dp0")
                            .and_then(|s| s.strip_suffix("\" %*"))
                    })
                    .context("unsupported shim. Install the package using emerca")?;
                ensure!(
                    relative.starts_with("..\\") && !relative.contains(':'),
                    "invalid executable target"
                );
                let target = bin.join(relative).canonicalize()?;
                ensure!(
                    target.starts_with(modules.canonicalize()?) && target.is_file(),
                    "executable escapes node_modules"
                );
                cmd = Command::new("node");
                // Node expects a normal drive path rather than the extended Win32 prefix.
                cmd.arg(modules.join(target.strip_prefix(modules.canonicalize()?)?));
            }
            #[cfg(unix)]
            {
                let local = bin.join(name);
                if !local.is_file() {
                    continue;
                }
                cmd = Command::new(local);
            }
            found = true;
            break;
        }
    }
    // Global package-manager shims can be stale or refer to unrelated projects.
    if !found
        && !local_only
        && let Some(spec) = program.to_str()
    {
        let package_spec = spec.starts_with('@') || spec.contains('@');
        let global_shim = env::var_os("PATH").is_some_and(|path| {
            env::split_paths(&path)
                .find(|dir| {
                    dir.join(format!("{spec}{}", env::consts::EXE_SUFFIX))
                        .is_file()
                })
                .is_some_and(|dir| {
                    dir.ends_with(".bun/bin")
                        || dir.ends_with("AppData/Roaming/npm")
                        || dir.ends_with("AppData/Local/pnpm")
                })
        });
        if package_spec || global_shim {
            return remote(spec, rest);
        }
    }
    cmd.args(rest);
    match spawn(cmd) {
        Err(e)
            if !local_only
                && !found
                && e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            remote(program.to_str().context("invalid package spec")?, rest)
        }
        other => other.with_context(|| format!("cannot launch {}", program.to_string_lossy())),
    }
}

fn remote(spec: &str, rest: &[OsString]) -> Result<std::process::ExitStatus> {
    use emerca::{
        acquisition::global_store,
        registry::{RegistryClient, resolve_registry},
    };
    let (name, requested) = spec
        .rsplit_once('@')
        .filter(|(name, _)| !name.is_empty())
        .unwrap_or((spec, "latest"));
    ensure!(!requested.is_empty(), "missing package version");
    let rt = tokio::runtime::Runtime::new()?;
    let client = RegistryClient::new(std::sync::Arc::new(|_| {}))?;
    let version = if requested == "latest" {
        rt.block_on(client.latest_version(name))?
    } else {
        requested.to_owned()
    };
    let input = serde_json::to_vec(&serde_json::json!({"dependencies":{(name):version}}))?;
    let graph = resolve_registry(&input, &client, &rt)?;
    let cache = global_store()?;
    eprintln!("  EMERCA   Preparing {name}@{version} in temporary storage");
    rt.block_on(client.acquire(&graph, cache.clone(), 8, false))?;
    let tmp = tempfile::Builder::new().prefix("emercax-").tempdir()?;
    let modules = tmp.path().join("node_modules");
    std::fs::create_dir(&modules)?;
    emerca::materialize(&graph, cache, &modules)?;
    let package = modules.join(name);
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(package.join("package.json"))?)?;
    let short = name.rsplit('/').next().unwrap();
    let bin = &manifest["bin"];
    let path = bin
        .as_str()
        .or_else(|| bin.get(short)?.as_str())
        .or_else(|| {
            let map = bin.as_object()?;
            let first = map.values().next()?;
            if map.values().all(|v| v == first) {
                first.as_str()
            } else {
                None
            }
        })
        .context("package has no unambiguous Node binary")?;
    let canonical = package.canonicalize()?;
    let target = package.join(path).canonicalize()?;
    let mut cmd = Command::new("node");
    cmd.arg(package.join(target.strip_prefix(&canonical)?))
        .args(rest);
    spawn_with(cmd, Some(modules.join(".bin")))
}
