use super::{global_store, read, replay, writer};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{env, ffi::OsString, io::Write, path::Path, process::Command};

fn execute(cmd: Command) -> Result<()> {
    let status = crate::runner::spawn(cmd)?;
    ensure!(status.success(), "child exited with {status}");
    Ok(())
}
pub(super) fn dispatch(args: &[OsString]) -> Result<bool> {
    let manifest = Path::new("package.json");
    let arg = || {
        args.get(1)
            .and_then(|v| v.to_str())
            .context("missing argument")
    };
    match args[0].to_str().unwrap_or_default() {
        "--help" | "-h" | "help" => println!(
            "EMERCA {} | Engineered for execution.\ninit | import [LOCKFILE] | add [-D] NAME[@RANGE]... | remove NAME... | update | list | why NAME | run [SCRIPT] [-- ARGS...] | dev | build | start | test | lint | exec PROGRAM [ARGS...] | emercax PROGRAM [ARGS...] | doctor | cache path | cache verify\ninstall (default) | ci | fetch [--production] [--offline] [--frozen-lockfile] [--jobs 1..32] [-q|-v]\nInstall and ci skip lifecycle scripts and accept --ignore-scripts.\nresolve --fixtures DIR | --registry | --frozen-lockfile",
            env!("CARGO_PKG_VERSION")
        ),
        "--version" | "-V" => println!("{}", env!("CARGO_PKG_VERSION")),
        "init" if args.len() == 1 => {
            let _lock = writer()?;
            let mut f = tempfile::NamedTempFile::new_in(".")?;
            writeln!(
                f,
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"name":"app","version":"0.1.0","private":true,"scripts":{},"dependencies":{}})
                )?
            )?;
            f.as_file().sync_all()?;
            f.persist_noclobber(manifest)?;
        }
        "doctor" if args.len() == 1 => {
            println!(
                "emerca {}\nStore {:?}\nNode",
                env!("CARGO_PKG_VERSION"),
                global_store()?
            );
            let mut node = Command::new("node");
            node.arg("--version");
            execute(node)?;
        }
        "cache" if args.len() == 2 => match arg()? {
            "path" => println!("{}", global_store()?.display()),
            "verify" => super::fetch(
                true,
                false,
                &["--offline".into()],
                Path::new("./emerca.lock"),
            )?,
            _ => bail!("expected cache path or cache verify"),
        },
        "run" | "run-script" | "dev" | "build" | "start" | "test" | "lint" => {
            let json: Value = serde_json::from_slice(&read(manifest)?)?;
            let scripts = json.get("scripts").and_then(Value::as_object);
            let offset = if args[0] == "run" || args[0] == "run-script" {
                1
            } else {
                0
            };
            if args.len() == offset {
                println!("EMERCA   Project scripts");
                if let Some(map) = scripts {
                    for name in map.keys() {
                        println!("  emerca run {}", name.escape_default());
                    }
                } else {
                    println!("  No scripts defined in package.json");
                }
                return Ok(true);
            }
            let name = args[offset].to_str().context("invalid script name")?;
            let script = scripts
                .and_then(|m| m.get(name))
                .and_then(Value::as_str)
                .with_context(|| {
                    format!(
                        "unknown script {}. Use emerca run to list available scripts",
                        name.escape_default()
                    )
                })?;
            let extras = &args[offset + 1..];
            let extras = if extras.first().is_some_and(|s| s == "--") {
                &extras[1..]
            } else {
                extras
            };
            eprintln!("  EMERCA   Running {}", name.escape_default());
            let words: Vec<OsString> = script.split_ascii_whitespace().map(Into::into).collect();
            if !words.is_empty()
                && script
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-/@:".contains(&b))
                && (words[0] == "node"
                    || env::current_dir()?
                        .join("node_modules/.bin")
                        .join(&words[0])
                        .is_file())
            {
                let mut launch = vec![OsString::from("--no-install")];
                launch.extend(words);
                launch.extend_from_slice(extras);
                let status = crate::runner::launch(&launch)?;
                if !status.success() {
                    std::process::exit(status.code().unwrap_or(1));
                }
                return Ok(true);
            }
            #[cfg(windows)]
            let mut shell = Command::new(
                Path::new(&env::var_os("SystemRoot").context("SystemRoot missing")?)
                    .join("System32")
                    .join("cmd.exe"),
            );
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let mut script = script.to_owned();
                for value in extras {
                    let value = value.to_str().context("invalid script argument")?;
                    ensure!(
                        value
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b" ._-/@:=,".contains(&b)),
                        "unsupported shell argument; use emerca exec for literal arguments"
                    );
                    script.push_str(&format!(" \"{value}\""));
                }
                shell
                    .args(["/d", "/s", "/c"])
                    .raw_arg(format!("\"{script}\""));
            }
            #[cfg(not(windows))]
            let mut shell = Command::new("/bin/sh");
            #[cfg(not(windows))]
            shell
                .args(["-c", &format!("{script} \"$@\""), "emerca"])
                .args(extras);
            let status = crate::runner::spawn(shell)?;
            if !status.success() {
                std::process::exit(status.code().unwrap_or(1));
            }
        }
        "list" | "ls" | "why" | "explain" => {
            let query = if args[0] == "why" || args[0] == "explain" {
                Some(arg()?)
            } else {
                None
            };
            ensure!(
                args.len() == 1 + usize::from(query.is_some()),
                "unexpected arguments"
            );
            let bytes = read(Path::new("emerca.lock"))?;
            if serde_json::from_slice::<Value>(&bytes)?["schema"] == 3 {
                emerca::npm_layout::Layout::open(&read(manifest)?, &bytes, false)?
                    .inspect(query)?;
                return Ok(true);
            }
            replay(&emerca::project_input(&read(manifest)?, false)?, &bytes)?;
            let lock: Value = serde_json::from_slice(&bytes)?;
            let packages = lock["packages"].as_object().context("invalid packages")?;
            if let Some(name) = query {
                let mut found = false;
                for (parent, node) in std::iter::once(("(root)", &lock))
                    .chain(packages.iter().map(|(k, v)| (k.as_str(), v)))
                {
                    if let Some(target) = node["targets"][name].as_str() {
                        println!("{parent} -> {target}");
                        found = true;
                    }
                }
                ensure!(found, "no matching dependency");
            } else {
                for key in packages.keys() {
                    println!("{key}");
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn edit(input: &[u8], args: &[OsString]) -> Result<Option<Vec<u8>>> {
    if matches!(args[0].to_str(), Some("update" | "up" | "upgrade")) {
        ensure!(
            args.len() == 1,
            "update refreshes all dependencies within declared ranges"
        );
        return Ok(None);
    }
    emerca::project_input(input, false)?;
    let mut root: Value = serde_json::from_slice(input)?;
    let add = args[0] == "add";
    let dev = args
        .iter()
        .any(|a| a == "-D" || a == "--save-dev" || a == "--dev");
    let mut count = 0;
    for arg in &args[1..] {
        let spec = arg.to_str().context("invalid package argument")?;
        if add && matches!(spec, "-D" | "--save-dev" | "--dev") {
            continue;
        }
        ensure!(!spec.starts_with('-'), "unknown option");
        count += 1;
        if add {
            let (name, range) = spec
                .rsplit_once('@')
                .filter(|(n, _)| !n.is_empty())
                .unwrap_or((spec, "*"));
            ensure!(!range.is_empty(), "empty package range");
            let field = if dev {
                "devDependencies"
            } else {
                "dependencies"
            };
            let other = if dev {
                "dependencies"
            } else {
                "devDependencies"
            };
            ensure!(
                root[other].get(name).is_none() && root["optionalDependencies"].get(name).is_none(),
                "already declared in another dependency field"
            );
            root.as_object_mut()
                .context("manifest")?
                .entry(field)
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .context("dependencies")?
                .insert(name.to_owned(), range.into());
        } else {
            let mut removed = false;
            for field in ["dependencies", "devDependencies"] {
                if let Some(map) = root.get_mut(field).and_then(Value::as_object_mut) {
                    removed |= map.remove(spec).is_some();
                }
            }
            ensure!(removed, "no direct dependency named {spec}");
        }
    }
    ensure!(count > 0, "package name required");
    let mut bytes = serde_json::to_vec_pretty(&root)?;
    bytes.push(b'\n');
    Ok(Some(bytes))
}
