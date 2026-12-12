use emerca::{LIMIT, replay, resolve};
use serde_json::{Value, json};
use std::{fs, process::Command};
const ROOT: &[u8] = include_bytes!("data/package.json");
const FIX: &[u8] = include_bytes!("data/registry.json");
const LOCK: &[u8] = include_bytes!("data/emerca.lock");
fn value(b: &[u8]) -> Value {
    serde_json::from_slice(b).unwrap()
}
fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}
fn pkg(n: &str, v: &str) -> Value {
    json!({"name":n,"version":v,"dist":value(FIX)[0]["dist"]})
}
#[test]
fn golden_diamond_cycles_conflicts_and_replay() {
    let g = resolve(ROOT, FIX).unwrap();
    assert_eq!(g.bytes().unwrap(), LOCK);
    assert_eq!(g, replay(ROOT, LOCK).unwrap());
    let mut f = value(FIX);
    f.as_array_mut().unwrap().reverse();
    assert_eq!(
        resolve(&bytes(&value(ROOT)), &bytes(&f))
            .unwrap()
            .bytes()
            .unwrap(),
        LOCK
    );
    let p = &value(LOCK)["packages"];
    assert_eq!(p["a@1.0.0"]["targets"]["x"], "x@1.0.0");
    assert_eq!(p["b@1.0.0"]["targets"]["x"], "x@2.0.0");
    assert_eq!(p["x@1.0.0"]["targets"]["a"], "a@1.0.0");
    assert_eq!(
        p["@scope/leaf@1.0.0"]["targets"]["@scope/leaf"],
        "@scope/leaf@1.0.0"
    );
}
#[test]
fn npm_semver_vectors() {
    let table = value(include_bytes!("data/ranges.json"));
    let records: Vec<_> = table["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| pkg("x", v.as_str().unwrap()))
        .collect();
    let fixtures = bytes(&json!(records));
    for row in table["cases"].as_array().unwrap() {
        let root = json!({"optionalDependencies":{"x":row[0]}});
        let g = resolve(&bytes(&root), &fixtures).unwrap();
        let lock = value(&g.bytes().unwrap());
        assert_eq!(
            lock["targets"]["x"],
            row[1]
                .as_str()
                .map_or(Value::Null, |s| json!(format!("x@{s}"))),
            "{row}"
        );
    }
}
#[test]
fn peer_contexts_and_optional_override() {
    let root =
        json!({"dependencies":{"a":"*","b":"*","gone":"1"},"optionalDependencies":{"gone":"2"}});
    let mut f = json!([
        pkg("a", "1.0.0"),
        pkg("b", "1.0.0"),
        pkg("plugin", "1.0.0"),
        pkg("host", "1.0.0"),
        pkg("host", "2.0.0")
    ]);
    f[0]["dependencies"] = json!({"plugin":"*","host":"1"});
    f[1]["dependencies"] = json!({"plugin":"*","host":"2"});
    f[2]["peerDependencies"] = json!({"host":"1 || 2"});
    let run = |f: &Value| resolve(&bytes(&root), &bytes(f));
    let g = run(&f).unwrap();
    assert_eq!(replay(&bytes(&root), &g.bytes().unwrap()).unwrap(), g);
    f[2]["peerDependencies"]["host"] = json!("1");
    assert!(run(&f).unwrap_err().to_string().contains("incompatible"));
    f[1]["dependencies"] = json!({"plugin":"*"});
    assert!(run(&f).unwrap_err().to_string().contains("missing peer"));
}
#[test]
fn malformed_and_unsupported() {
    for case in value(include_bytes!("data/invalid.json"))
        .as_array()
        .unwrap()
    {
        assert!(resolve(&bytes(case), FIX).is_err(), "{case}");
    }
    for raw in [
        "{",
        "[]",
        "null",
        r#"{"foo":{"a":1,"a":2}}"#,
        r#"{"dependencies":null}"#,
        r#"{"devDependencies":{}}"#,
        r#"{"dependencies":{"../x":"1"}}"#,
        r#"{"version":"1.0"}"#,
    ] {
        assert!(resolve(raw.as_bytes(), FIX).is_err(), "{raw}");
    }
    for s in [
        "latest",
        "1 || bogus",
        "file:foo",
        "npm:a",
        "1.2.3.4",
        "git+https://token@example.com",
        "^",
        "1 ||",
        "1..2",
        "01.0.0",
        "1.0.0-01",
        "^18446744073709551615",
    ] {
        let root = json!({"optionalDependencies":{"x":s}});
        assert!(resolve(&bytes(&root), FIX).is_err(), "{s}");
    }
    assert!(
        resolve(ROOT, b"[]")
            .unwrap_err()
            .to_string()
            .contains("no matching fixture")
    );
    assert!(resolve(&vec![b' '; LIMIT + 1], FIX).is_err());
    assert!(resolve(b"{}", &bytes(&Value::Array(vec![Value::Null; 4097]))).is_err());
}
#[test]
fn bad_metadata_even_if_optional() {
    let root = br#"{"optionalDependencies":{"x":"*"}}"#;
    for s in [
        "v1.0.0",
        "1.0",
        "1.2.3-01",
        "01.0.0",
        "9007199254740992.0.0",
    ] {
        assert!(resolve(root, &bytes(&json!([pkg("x", s)]))).is_err());
    }
    for s in ["1.0.0", "1.0.0+other"] {
        assert!(resolve(root, &bytes(&json!([pkg("x", "1.0.0"), pkg("x", s)]))).is_err());
    }
    for (field, s) in [
        ("integrity", "sha512-AAAA"),
        ("integrity", "sha1-AAAA"),
        ("integrity", ""),
        ("tarball", "https://user:secret@registry.npmjs.org/x"),
        ("tarball", "http://registry.npmjs.org/x"),
        ("tarball", "https://registry.npmjs.org/x?q"),
        ("tarball", "https://registry.npmjs.org/x#f"),
        ("tarball", "https://evil.test/x"),
    ] {
        let mut p = pkg("x", "1.0.0");
        p["dist"][field] = json!(s);
        let e = resolve(root, &bytes(&json!([p]))).unwrap_err();
        assert!(!format!("{e:#}").contains("secret"));
    }
}
#[test]
fn frozen_tampering() {
    assert!(replay(b"{}", LOCK).is_err());
    for (pointer, v) in [
        ("/schema", json!(1)),
        ("/policy", json!(9)),
        ("/registry", json!("http://bad")),
        ("/targets/a", json!("a@9.0.0")),
        ("/packages/a@1.0.0/targets/x", json!("x@2.0.0")),
        ("/packages/a@1.0.0/dist/integrity", json!("sha512-?")),
        ("/packages/a@1.0.0/dist/tarball", json!("file:x")),
        ("/packages/b@1.0.0/targets", json!({})),
    ] {
        let mut lock = value(LOCK);
        *lock.pointer_mut(pointer).unwrap() = v;
        assert!(replay(ROOT, &bytes(&lock)).is_err(), "{pointer}");
    }
    let mut lock = value(LOCK);
    lock["unknown"] = json!(true);
    assert!(replay(ROOT, &bytes(&lock)).is_err());
    let mut lock = value(LOCK);
    lock["packages"]["z@1.0.0"] = lock["packages"]["a@1.0.0"].clone();
    lock["packages"]["z@1.0.0"]["name"] = json!("z");
    assert!(
        replay(ROOT, &bytes(&lock))
            .unwrap_err()
            .to_string()
            .contains("unreachable")
    );
}
#[test]
fn cli_offline_and_writer_contention() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::write(path.join("package.json"), ROOT).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_emerca"))
            .current_dir(path)
            .arg("resolve")
            .args(args)
            .output()
            .unwrap()
    };
    let frozen = ["--frozen-lockfile"];
    let generate = ["--fixtures", "."];
    assert!(!run(&frozen).status.success());
    fs::write(path.join("registry.json"), FIX).unwrap();
    let out = run(&generate);
    assert!(out.status.success(), "{:?}", out.stderr);
    let writer = fs::File::options()
        .write(true)
        .open(path.join(".emerca.writer"))
        .unwrap();
    writer.lock().unwrap();
    assert!(!run(&generate).status.success());
    drop(writer);
    fs::remove_file(path.join("registry.json")).unwrap();
    assert!(!run(&generate).status.success());
    let replay = run(&frozen);
    assert!(replay.status.success());
    assert_eq!(out.stdout, replay.stdout);
    assert_eq!(fs::read(path.join("emerca.lock")).unwrap(), LOCK);
    assert!(!path.join("node_modules").exists());
}
#[test]
fn optional_peer_is_checked_when_present() {
    let mut f = json!([pkg("plugin", "1.0.0"), pkg("host", "2.0.0")]);
    f[0]["peerDependencies"] = json!({"host":"1"});
    f[0]["peerDependenciesMeta"] = json!({"host":{"optional":true}});
    let root = br#"{"dependencies":{"plugin":"*"}}"#;
    let g = resolve(root, &bytes(&f)).unwrap();
    assert_eq!(replay(root, &g.bytes().unwrap()).unwrap(), g);
    assert!(resolve(br#"{"dependencies":{"plugin":"*","host":"*"}}"#, &bytes(&f)).is_err());
}
#[test]
fn canonical_sri_and_duplicate_keys() {
    let mut f = value(FIX);
    let digest = f[0]["dist"]["integrity"].as_str().unwrap().to_owned();
    let other = digest.replacen('A', "B", 1);
    f[0]["dist"]["integrity"] = json!(format!("{other} {digest}"));
    let a = resolve(ROOT, &bytes(&f)).unwrap();
    f[0]["dist"]["integrity"] = json!(format!("{digest} {other}"));
    assert_eq!(
        a.bytes().unwrap(),
        resolve(ROOT, &bytes(&f)).unwrap().bytes().unwrap()
    );
    let bad = String::from_utf8(LOCK.to_vec())
        .unwrap()
        .replacen('{', r#"{"schema":2,"#, 1);
    assert!(replay(ROOT, bad.as_bytes()).is_err());
}
#[test]
fn deep_json_and_graph_limits() {
    let nested = format!(r#"{{"ignored":{}0{}}}"#, "[".repeat(130), "]".repeat(130));
    assert!(resolve(nested.as_bytes(), FIX).is_err());
    let mut root = json!({"optionalDependencies":{}});
    for i in 0..16385 {
        root["optionalDependencies"][format!("p{i}")] = json!("*");
    }
    assert!(
        resolve(&bytes(&root), b"[]")
            .unwrap_err()
            .to_string()
            .contains("edge limit")
    );
}
