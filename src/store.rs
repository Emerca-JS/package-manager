use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha512};
use std::{
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
pub(crate) const MAX: usize = 256 * 1024 * 1024;

pub(crate) struct Store {
    root: PathBuf,
    _session: File,
}
fn wait_lock(mut attempt: impl FnMut() -> std::result::Result<(), fs::TryLockError>) -> Result<()> {
    let start = std::time::Instant::now();
    loop {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::Error(err)) => return Err(err.into()),
            Err(fs::TryLockError::WouldBlock) => {
                ensure!(start.elapsed().as_secs() < 5, "cache lock timed out");
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
    }
}
fn lockfile(path: &Path) -> Result<File> {
    Ok(File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Self> {
        ensure!(root.is_absolute(), "store must be absolute");
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        let tmp = root.join("tmp");
        for path in [&tmp, &root.join("sha512"), &root.join("bad")] {
            fs::create_dir_all(path)?;
            ensure!(
                fs::symlink_metadata(path)?.is_dir(),
                "invalid store directory"
            );
        }
        let session = lockfile(&root.join("session.lock"))?;
        // Only collect abandoned staging files when no other session can own them.
        if session.try_lock().is_ok() {
            for entry in tmp.read_dir()? {
                let entry = entry?;
                if entry.file_type()?.is_file()
                    && entry.file_name().to_string_lossy().starts_with("part-")
                {
                    fs::remove_file(entry.path())?;
                }
            }
            session.unlock()?;
        }
        wait_lock(|| session.try_lock_shared())?;
        Ok(Self {
            root,
            _session: session,
        })
    }
    fn blob(&self, key: &str) -> PathBuf {
        self.root.join("sha512").join(&key[..2]).join(&key[2..])
    }
    fn guard(&self, key: &str) -> Result<File> {
        let path = self.blob(key);
        let shard = path.parent().unwrap();
        fs::create_dir_all(shard)?;
        ensure!(fs::symlink_metadata(shard)?.is_dir(), "invalid store shard");
        let guard = lockfile(&path.with_extension("lock"))?;
        wait_lock(|| guard.try_lock())?;
        Ok(guard)
    }
    fn check(&self, key: &str) -> Result<bool> {
        let path = self.blob(key);
        let meta = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            other => other?,
        };
        ensure!(meta.is_file(), "invalid cache entry");
        if (1..=MAX as u64).contains(&meta.len()) {
            let mut input = File::open(&path)?.take(MAX as u64 + 1);
            let mut hash = Sha512::new();
            let mut buf = vec![0; 65536];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
            }
            if hex::encode(hash.finalize()) == key {
                return Ok(true);
            }
        }
        fs::rename(
            path,
            self.root
                .join("bad")
                .join(format!("{key}-{:x}", fastrand::u64(..))),
        )?;
        bail!("corrupt cache entry quarantined (SHA-512 mismatch), retry online")
    }
    pub fn lookup(&self, keys: &[String]) -> Result<bool> {
        for key in keys {
            if self.blob(key).try_exists()? {
                let _lock = self.guard(key)?;
                if self.check(key)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    pub fn stage(
        &self,
        keys: &[String],
        mut rx: tokio::sync::mpsc::Receiver<Option<bytes::Bytes>>,
    ) -> Result<()> {
        let mut temp = tempfile::Builder::new()
            .prefix("part-")
            .tempfile_in(self.root.join("tmp"))?;
        let mut hash = Sha512::new();
        {
            let mut out = BufWriter::with_capacity(65536, &mut temp);
            while let Some(chunk) = rx.blocking_recv().context("download cancelled")? {
                hash.update(&chunk);
                out.write_all(&chunk)?;
            }
            out.flush()?;
        }
        let key = hex::encode(hash.finalize());
        ensure!(keys.contains(&key), "archive SHA-512 mismatch");
        self.publish(&key, temp)
    }
    fn publish(&self, key: &str, temp: NamedTempFile) -> Result<()> {
        temp.as_file().sync_all()?;
        let _lock = self.guard(key)?;
        if !self.check(key)? {
            temp.persist(self.blob(key))?;
        }
        Ok(())
    }
}
