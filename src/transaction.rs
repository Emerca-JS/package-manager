use crate::{publish, read};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha512};
use std::{fs, path::Path};

const JOURNAL: &str = ".emerca-install";
const MARKER: &str = ".emerca-generation";

fn exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    meta.file_attributes() & 0x400 == 0,
                    "unexpected reparse point {}",
                    path.display()
                );
            }
            ensure!(!meta.is_symlink(), "unexpected link {}", path.display());
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn generation(tree: &Path) -> Result<Option<String>> {
    if !exists(tree)? {
        return Ok(None);
    }
    let marker = tree.join(MARKER);
    ensure!(
        tree.is_dir() && exists(&marker)? && marker.is_file(),
        "refusing unmanaged {}",
        tree.display()
    );
    let id = String::from_utf8(read(&marker)?)?;
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid Emerca generation"
    );
    Ok(Some(id))
}

pub fn read_lock(path: &Path) -> Result<Option<Vec<u8>>> {
    if !exists(path)? {
        return Ok(None);
    }
    ensure!(path.is_file(), "expected regular lockfile");
    Ok(Some(read(path)?))
}

// Remove the marker last so interrupted cleanup remains recognizable.
fn discard(tree: &Path, expected: &str) -> Result<()> {
    if !exists(tree)? {
        return Ok(());
    }
    if tree.read_dir()?.next().is_some() {
        ensure!(
            generation(tree)?.as_deref() == Some(expected),
            "unrecognized installation directory"
        );
        for child in tree.read_dir()? {
            let child = child?;
            if child.file_name() == MARKER {
                continue;
            }
            if child.file_type()?.is_dir() {
                fs::remove_dir_all(child.path())?;
            } else {
                fs::remove_file(child.path())?;
            }
        }
        fs::remove_file(tree.join(MARKER))?;
    }
    fs::remove_dir(tree)?;
    Ok(())
}

// Only called under the project writer lock. A new tree commits when its
// matching lock is visible. All other transitions can be rolled back.
fn hash(data: &[u8]) -> String {
    hex::encode(Sha512::digest(data))
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Journal(
    u128,
    String,
    Option<String>,
    #[serde(default)] Option<String>,
    #[serde(default)] Option<(String, String)>,
);
pub fn recover(root: &Path) -> Result<()> {
    let journal = root.join(JOURNAL);
    if !exists(&journal)? {
        return Ok(());
    }
    ensure!(journal.is_file(), "invalid installation journal");
    let Journal(nonce, digest, previous, prior, edit) = serde_json::from_slice(&read(&journal)?)?;
    let id = format!("{nonce:032x}");
    let live = root.join("node_modules");
    let old = root.join(format!(".emerca-old-{id}"));
    let new = root.join(format!(".emerca-new-{id}"));
    let lock = root.join("emerca.lock");
    let staged = root.join(format!(".emerca-manifest-{id}"));
    let current = generation(&live)?;
    if current.as_ref() == Some(&id) {
        ensure!(!exists(&new)?, "ambiguous staged generation");
        let actual = read_lock(&lock)?.map(|b| hash(&b));
        if actual.as_ref() == Some(&digest) {
            if let Some((before, after)) = &edit {
                let path = root.join("package.json");
                ensure!(exists(&path)?, "project manifest missing");
                let original = read(&path)?;
                if hash(&original) != *after {
                    ensure!(
                        hash(&original) == *before && exists(&staged)?,
                        "manifest changed during recovery"
                    );
                    let next = read(&staged)?;
                    ensure!(hash(&next) == *after, "invalid staged manifest");
                    let strip = |data: &[u8]| -> Result<serde_json::Value> {
                        let mut v: serde_json::Value = serde_json::from_slice(data)?;
                        let obj = v.as_object_mut().context("manifest")?;
                        obj.remove("dependencies");
                        obj.remove("devDependencies");
                        Ok(v)
                    };
                    ensure!(
                        strip(&next)? == strip(&original)?,
                        "unexpected manifest change"
                    );
                    emerca::replay(&emerca::project_input(&next, false)?, &read(&lock)?)?;
                    publish(&path, &next, || Ok(()))?;
                }
            }
        } else {
            ensure!(actual == prior, "lock changed during interrupted install");
        }
        if actual.as_ref() == Some(&digest) {
            if let Some(expected) = &previous {
                discard(&old, expected)?;
            }
        } else {
            fs::rename(&live, &new)?;
        }
    }
    if exists(&old)? {
        ensure!(
            !exists(&live)? && previous.is_some() && generation(&old)? == previous,
            "ambiguous backup"
        );
        fs::rename(&old, &live)?;
    }
    discard(&new, &id)?;
    if edit.is_some() && exists(&staged)? {
        fs::remove_file(staged)?;
    }
    fs::remove_file(journal)?;
    Ok(())
}

pub fn install(
    root: &Path,
    lock_bytes: &[u8],
    existing: Option<&[u8]>,
    edit: Option<(&[u8], &[u8])>,
    check: impl FnOnce(&Path) -> Result<usize>,
    build: impl FnOnce(&Path) -> Result<usize>,
) -> Result<usize> {
    let live = root.join("node_modules");
    let previous = generation(&live)?;
    // A failed read-only comparison forces a clean build. Any cache or
    // archive failure must still pass the full verification during staging.
    if previous.is_some()
        && existing == Some(lock_bytes)
        && edit.is_none()
        && let Ok(count) = check(&live)
    {
        return Ok(count);
    }
    let nonce = fastrand::u128(..);
    let id = format!("{nonce:032x}");
    let old = root.join(format!(".emerca-old-{id}"));
    let new = root.join(format!(".emerca-new-{id}"));
    let journal = root.join(JOURNAL);
    let lock = root.join("emerca.lock");
    ensure!(
        !exists(&old)? && !exists(&new)? && !exists(&journal)?,
        "installation path in use"
    );
    let staged = root.join(format!(".emerca-manifest-{id}"));
    ensure!(!exists(&staged)?, "manifest staging path occupied");
    let bytes = serde_json::to_vec(&Journal(
        nonce,
        hash(lock_bytes),
        previous.clone(),
        existing.map(hash),
        edit.map(|(a, b)| (hash(a), hash(b))),
    ))?;
    publish(&journal, &bytes, || Ok(()))?;
    let result = (|| {
        let dir = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&new)?;
        fs::write(new.join(MARKER), id)?;
        let count = build(&new)?;
        if let Some((_, next)) = edit {
            publish(&staged, next, || Ok(()))?;
        }
        ensure!(
            read_lock(&lock)?.as_deref() == existing,
            "lock changed during installation"
        );
        ensure!(
            generation(&live)? == previous,
            "node_modules changed during installation"
        );
        if previous.is_some() {
            fs::rename(&live, &old)?;
        }
        fs::rename(&new, &live)?;
        if existing != Some(lock_bytes) {
            publish(&lock, lock_bytes, || Ok(()))?;
        }
        Ok(count)
    })();
    recover(root).context("installation recovery failed, preserve journal and retry")?;
    result
}

#[test]
fn refuses_unrecognized_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unknown");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("mine"), b"keep").unwrap();
    assert!(discard(&path, &"a".repeat(32)).is_err());
    assert!(path.join("mine").exists());
}

#[test]
fn interrupted_publication() {
    for phase in 0..=3 {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let live = root.join("node_modules");
        let id = format!("{:032x}", 1);
        let new = root.join(format!(".emerca-new-{id}"));
        let old = root.join(format!(".emerca-old-{id}"));
        fs::create_dir(&live).unwrap();
        fs::write(live.join(MARKER), "0".repeat(32)).unwrap();
        fs::create_dir(&new).unwrap();
        fs::write(new.join(MARKER), id.clone()).unwrap();
        fs::write(
            root.join(JOURNAL),
            serde_json::to_vec(&(1, hex::encode(Sha512::digest(b"lock")), "0".repeat(32))).unwrap(),
        )
        .unwrap();
        if phase >= 1 {
            fs::rename(&live, &old).unwrap();
        }
        if phase >= 2 {
            fs::rename(&new, &live).unwrap();
        }
        if phase >= 3 {
            fs::write(root.join("emerca.lock"), b"lock").unwrap();
        }
        recover(root).unwrap();
        recover(root).unwrap();
        assert_eq!(
            generation(&live).unwrap().unwrap(),
            if phase == 3 { id } else { "0".repeat(32) }
        );
        assert!(!old.exists() && !new.exists());
    }
}
