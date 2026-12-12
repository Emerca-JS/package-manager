use std::{fs, process::Command};

#[test]
fn redirected_progress_verbose_quiet_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_emerca"))
            .current_dir(dir.path())
            .args(flags)
            .output()
            .unwrap()
    };
    fs::write(dir.path().join("package.json"), "{}").unwrap();
    fs::write(dir.path().join("registry.json"), "[]").unwrap();
    assert!(!run(&["fetch", "--offline"]).status.success());
    assert!(run(&["resolve", "--fixtures", "."]).status.success());
    for mode in ["-q", "-v", "--offline"] {
        let result = run(&["fetch", "--offline", mode]);
        assert!(result.status.success(), "{:?}", result.stderr);
        assert!(result.stdout.is_empty());
        let text = String::from_utf8(result.stderr).unwrap();
        assert!(!text.contains(['\r', '\x1b']));
        assert_eq!(text.is_empty(), mode == "-q");
        assert_eq!(text.contains("Acquiring"), mode == "-v");
        assert_eq!(text.contains("0/0 SHA-512 verified"), mode != "-q");
    }
    assert!(!run(&["fetch", "--jobs", "0"]).status.success());
    assert!(!dir.path().join("node_modules").exists());
}
