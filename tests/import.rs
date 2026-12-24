use std::{fs, process::Command};

const ROOT: &[u8] = include_bytes!("data/import/package.json");
const NPM: &[u8] = include_bytes!("data/import/package-lock.json");

#[test]
fn canonical_foreign_locks() {
    let expected = emerca::foreign::import(ROOT, "package-lock.json", NPM).unwrap();
    for (file, data) in [
        ("npm-shrinkwrap.json", NPM),
        (
            "bun.lock",
            include_bytes!("data/import/bun.lock").as_slice(),
        ),
        (
            "yarn.lock",
            include_bytes!("data/import/yarn.lock").as_slice(),
        ),
    ] {
        let graph = emerca::foreign::import(ROOT, file, data).unwrap();
        assert_eq!(graph.bytes().unwrap(), expected.bytes().unwrap());
        assert_eq!(
            emerca::replay(ROOT, &graph.bytes().unwrap()).unwrap(),
            graph
        );
    }
}

#[test]
fn refuses_unsafe_migrations() {
    for (from, to) in [
        ("sha512-", "sha1-"),
        ("registry.npmjs.org", "example.org"),
        (
            "node_modules/is-number",
            "node_modules/a/node_modules/is-number",
        ),
        ("^3.0.0", "^2.0.0"),
    ] {
        let changed = std::str::from_utf8(NPM).unwrap().replace(from, to);
        assert!(emerca::foreign::import(ROOT, "package-lock.json", changed.as_bytes()).is_err());
    }
    let pnpm =
        include_str!("data/import/pnpm-lock.yaml").replace("version: 3.0.1", "version: 3.0.2");
    assert!(emerca::foreign::import(ROOT, "pnpm-lock.yaml", pnpm.as_bytes()).is_err());
}

#[test]
fn import_requires_unambiguous_source_and_preserves_files() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("package.json"), ROOT).unwrap();
    fs::write(root.join("package-lock.json"), NPM).unwrap();
    fs::write(root.join("bun.lock"), b"invalid").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_emerca"))
            .current_dir(root)
            .arg("import")
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!run(&[]));
    assert!(!run(&["bun.lock"]));
    assert!(!root.join("emerca.lock").exists());
    assert!(run(&["package-lock.json"]));
    let old = fs::read(root.join("emerca.lock")).unwrap();
    assert!(!run(&["package-lock.json"]));
    assert_eq!(old, fs::read(root.join("emerca.lock")).unwrap());
    assert_eq!(NPM, fs::read(root.join("package-lock.json")).unwrap());
}

#[test]
#[ignore = "explicit npm metadata access"]
fn pnpm_exact_metadata() {
    let graph = emerca::foreign::import(
        ROOT,
        "pnpm-lock.yaml",
        include_bytes!("data/import/pnpm-lock.yaml"),
    )
    .unwrap();
    assert_eq!(
        graph,
        emerca::foreign::import(ROOT, "package-lock.json", NPM).unwrap()
    );
}

#[test]
fn npm_layout_rejects_missing_edges_and_bad_paths() {
    use emerca::npm_layout::Layout;
    let layout = Layout::open(ROOT, NPM, false).unwrap();
    assert_eq!(
        layout.bytes,
        Layout::open(ROOT, &layout.bytes, false).unwrap().bytes
    );
    let mut npm: serde_json::Value = serde_json::from_slice(NPM).unwrap();
    let packages = npm["packages"].as_object_mut().unwrap();
    let item = packages.remove("node_modules/is-number").unwrap();
    assert!(Layout::open(ROOT, &serde_json::to_vec(&npm).unwrap(), false).is_err());
    npm["packages"]["node_modules/../escape"] = item;
    assert!(Layout::open(ROOT, &serde_json::to_vec(&npm).unwrap(), false).is_err());
}
