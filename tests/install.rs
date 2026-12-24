use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const ROOT: &[u8] = include_bytes!("data/package.json");
const CLI: &str = "#!/usr/bin/env node\nconsole.log('from fixture', process.argv[2]);\n";

fn archive(manifest: &Value) -> Vec<u8> {
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let index = match manifest["name"].as_str().unwrap() {
        "a" | "b" => "module.exports = require('x') + require('@scope/leaf');",
        "x" => "module.exports = require('./package.json').version;",
        _ => "module.exports = '-leaf';",
    };
    for (path, contents) in [
        ("package/package.json", manifest.to_string()),
        ("package/index.js", index.into()),
        ("package/cli.js", CLI.into()),
    ] {
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o644);
        header.set_size(contents.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, path, contents.as_bytes())
            .unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

// Use the M1 diamond fixture, replacing its declaration-only SRI with real blobs.
fn prepare(project: &Path, bin: Value) -> PathBuf {
    let mut records: Vec<Value> = serde_json::from_str(include_str!("data/registry.json")).unwrap();
    let mut leaf_blob = None;
    for record in &mut records {
        let mut dist = record.as_object_mut().unwrap().remove("dist").unwrap();
        if record["name"] == "a" {
            record["bin"] = bin.clone();
        }
        if record["name"] == "@scope/leaf" {
            record["bin"] = json!("cli.js");
        }
        record["scripts"] = json!({"postinstall": "echo ran > script-ran"});
        let bytes = archive(record);
        let hash = Sha512::digest(&bytes);
        let key = hex::encode(hash);
        let path = project.join("cache/sha512").join(&key[..2]).join(&key[2..]);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        if record["name"] == "@scope/leaf" {
            leaf_blob = Some(path);
        }
        dist["integrity"] = json!(format!("sha512-{}", STANDARD.encode(hash)));
        record["dist"] = dist;
    }
    let graph = emerca::resolve(ROOT, &serde_json::to_vec(&records).unwrap()).unwrap();
    fs::write(project.join("package.json"), ROOT).unwrap();
    fs::write(project.join("emerca.lock"), graph.bytes().unwrap()).unwrap();
    leaf_blob.unwrap()
}

fn install(project: &Path) -> Output {
    install_from(project, &project.join("cache"))
}

fn install_from(project: &Path, store: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_emerca"))
        .args(["install", "--offline"])
        .env("EMERCA_STORE", store)
        .current_dir(project)
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn offline_diamond_bins_and_reinstall() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    let blob = prepare(project, json!({"example":"./cli.js"}));
    let original = fs::read(&blob).unwrap();
    let modules = project.join("node_modules");
    let mut generation = None;
    for _ in 0..2 {
        success(install(project));
        let marker = fs::read(modules.join(".emerca-generation")).unwrap();
        assert_eq!(generation.get_or_insert(marker.clone()), &marker);
        for path in ["a", "b", "@scope/leaf", "x", "b/node_modules/x"] {
            let package = modules.join(path);
            assert!(package.join("index.js").is_file(), "{path}");
            assert!(!package.join("script-ran").exists());
        }
        assert!(modules.join(".bin/leaf").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(modules.join("a/cli.js"))
                .unwrap()
                .permissions()
                .mode();
            assert_ne!(mode & 0o100, 0);
        }
        #[cfg(windows)]
        assert!(modules.join(".bin/example.cmd").is_file());
    }
    if Command::new("node").arg("--version").output().is_ok() {
        let imports = Command::new("node")
            .current_dir(project)
            .args(["-e", "console.log(require('a'), require('b'))"])
            .output()
            .unwrap();
        assert_eq!(success(imports), "1.0.0-leaf 2.0.0-leaf");
        #[cfg(windows)]
        let mut bin = {
            let mut cmd = Command::new("cmd.exe");
            cmd.args(["/d", "/c", r"node_modules\.bin\example.cmd"]);
            cmd
        };
        #[cfg(unix)]
        let mut bin = Command::new(modules.join(".bin/example"));
        assert_eq!(
            success(bin.current_dir(project).arg("two words").output().unwrap()),
            "from fixture two words"
        );
    }
    let leaf = modules.join("@scope/leaf/index.js");
    fs::write(&leaf, "local change").unwrap();
    assert_eq!(fs::read(blob).unwrap(), original);
    success(install(project));
    assert_eq!(
        fs::read_to_string(&leaf).unwrap(),
        "module.exports = '-leaf';"
    );
    let second = tempfile::tempdir().unwrap();
    for name in ["package.json", "emerca.lock"] {
        fs::copy(project.join(name), second.path().join(name)).unwrap();
    }
    success(install_from(second.path(), &project.join("cache")));
    assert_eq!(
        fs::read_to_string(second.path().join("node_modules/@scope/leaf/index.js")).unwrap(),
        "module.exports = '-leaf';"
    );
}

#[test]
fn preserves_unmanaged_modules() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    prepare(root, json!("cli.js"));
    let modules = root.join("node_modules");
    fs::create_dir(&modules).unwrap();
    fs::write(modules.join("mine"), "unchanged").unwrap();
    assert!(!install(root).status.success());
    assert_eq!(
        fs::read_to_string(modules.join("mine")).unwrap(),
        "unchanged"
    );
}

#[cfg(unix)]
#[test]
fn refuses_linked_modules() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    prepare(dir.path(), json!("cli.js"));
    std::os::unix::fs::symlink(outside.path(), dir.path().join("node_modules")).unwrap();
    assert!(!install(dir.path()).status.success());
    assert_eq!(outside.path().read_dir().unwrap().count(), 0);
}

#[test]
fn offline_cache_errors_preserve_install() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    fs::write(project.join("package.json"), ROOT).unwrap();
    assert!(!install(project).status.success());
    let blob = prepare(project, json!("cli.js"));
    success(install(project));
    let previous = project.join("node_modules/a/index.js");
    let bytes = fs::read(&previous).unwrap();
    fs::remove_file(&blob).unwrap();
    assert!(!install(project).status.success());
    assert_eq!(fs::read(&previous).unwrap(), bytes);
    fs::write(&blob, b"corrupt").unwrap();
    assert!(!install(project).status.success());
    assert!(!blob.exists());
    assert_eq!(fs::read(previous).unwrap(), bytes);
}

#[test]
fn rejects_invalid_bin_declarations() {
    for bin in [
        json!({"../escape":"cli.js"}),
        json!({"bad":"../b/cli.js"}),
        json!({"bad":"missing.js"}),
        json!({"bad":false}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        prepare(dir.path(), bin);
        assert!(!install(dir.path()).status.success());
        assert!(!dir.path().join("node_modules").exists());
    }
}

#[test]
fn frozen_cli_and_script_environment() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_emerca"))
            .args(args)
            .current_dir(root)
            .env("EMERCA_STORE", root.join("cache"))
            .env("NPM_TOKEN", "test-marker")
            .output()
            .unwrap()
    };
    success(invoke(&["init"]));
    assert!(!invoke(&["init"]).status.success());
    assert!(!invoke(&["ci"]).status.success());
    prepare(root, json!("cli.js"));
    let lock = fs::read(root.join("emerca.lock")).unwrap();
    success(invoke(&["ci", "--offline", "--quiet", "--ignore-scripts"]));
    assert_eq!(lock, fs::read(root.join("emerca.lock")).unwrap());
    assert!(success(invoke(&["list"])).contains("x@2"));
    assert!(success(invoke(&["why", "x"])).contains("b@"));
    success(invoke(&["cache", "verify"]));
    if Command::new("node").arg("--version").output().is_ok() {
        assert_eq!(
            success(invoke(&[
                "exec",
                "node",
                "--input-type=module",
                "-e",
                "import a from 'a'; import b from 'b'; console.log(a,b)"
            ])),
            "1.0.0-leaf 2.0.0-leaf"
        );
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"check":"node check.js"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("check.js"),
            "if(process.env.NPM_TOKEN) process.exit(2); console.log('clean')",
        )
        .unwrap();
        assert_eq!(success(invoke(&["run", "check"])), "clean");
    }
}

#[test]
fn production_keeps_development_lock() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    prepare(root, json!("cli.js"));
    let mut manifest: Value = serde_json::from_slice(ROOT).unwrap();
    manifest["devDependencies"] = json!({"b":"*"});
    manifest["dependencies"]
        .as_object_mut()
        .unwrap()
        .remove("b");
    fs::write(
        root.join("package.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let before = fs::read(root.join("emerca.lock")).unwrap();
    for production in [true, false] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_emerca"));
        cmd.current_dir(root)
            .env("EMERCA_STORE", root.join("cache"))
            .args(["ci", "--offline"]);
        if production {
            cmd.arg("--production");
        }
        success(cmd.output().unwrap());
        assert_eq!(root.join("node_modules/b").exists(), !production);
        assert!(root.join("node_modules/a").exists());
        assert_eq!(before, fs::read(root.join("emerca.lock")).unwrap());
    }
}

#[test]
fn failed_edit_keeps_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    prepare(root, json!("cli.js"));
    success(install(root));
    let before = fs::read(root.join("emerca.lock")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_emerca"))
        .current_dir(root)
        .args(["add", "../invalid@1"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(ROOT, fs::read(root.join("package.json")).unwrap());
    assert_eq!(before, fs::read(root.join("emerca.lock")).unwrap());
    assert!(root.join("node_modules/a/index.js").exists());
}

#[test]
fn executors_forward_arguments_and_status() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    prepare(root, json!({"example":"./cli.js"}));
    success(install(root));
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    for (binary, prefix) in [
        (env!("CARGO_BIN_EXE_emerca"), "exec"),
        (env!("CARGO_BIN_EXE_emerca"), "x"),
        (env!("CARGO_BIN_EXE_emercax"), ""),
    ] {
        let invoke = |args: &[&str]| {
            let mut c = Command::new(binary);
            if !prefix.is_empty() {
                c.arg(prefix);
            }
            c.current_dir(root).args(args).output().unwrap()
        };
        assert_eq!(
            success(invoke(&["example", "hello & world"])),
            "from fixture hello & world"
        );
        assert_eq!(
            invoke(&["node", "-e", "process.exit(17)"]).status.code(),
            Some(17)
        );
    }
}

#[test]
fn project_script_shortcuts() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"scripts":{"dev":"node probe.js","build":"node fail.js"}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("probe.js"), "console.log(process.argv[2])").unwrap();
    fs::write(dir.path().join("fail.js"), "process.exit(19)").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_emerca"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    assert!(success(run(&["run"])).contains("emerca run dev"));
    assert_eq!(success(run(&["dev", "hello & world"])), "hello & world");
    assert_eq!(
        success(run(&["run", "dev", "--", "hello & world"])),
        "hello & world"
    );
    assert_eq!(run(&["run", "build"]).status.code(), Some(19));
    assert_eq!(run(&["build"]).status.code(), Some(19));
}

#[test]
fn local_only_never_fetches() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_emercax"))
        .current_dir(root.path())
        .args(["--no-install", "no-such-emerca-xyz@1.0.0"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Preparing"));
}
