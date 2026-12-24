use anyhow::{Result, ensure};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

/// The same validated archive traversal can write a fresh tree or check a live
/// one. Never trust a project-local receipt as proof of the installed bytes.
pub(crate) struct Tree {
    checking: bool,
    directories: BTreeSet<PathBuf>,
    files: usize,
    package_files: BTreeSet<PathBuf>,
    bytes: u64,
}
impl Tree {
    pub fn new(checking: bool) -> Self {
        Self {
            checking,
            directories: BTreeSet::new(),
            files: 0,
            package_files: BTreeSet::new(),
            bytes: 0,
        }
    }
    fn plain(&self, path: &Path, dir: bool) -> Result<()> {
        let meta = path.symlink_metadata()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "unexpected reparse point"
            );
        }
        ensure!(
            if dir { meta.is_dir() } else { meta.is_file() },
            "unexpected file type"
        );
        Ok(())
    }
    pub fn root(&mut self, path: &Path) -> Result<()> {
        self.plain(path, true)?;
        if !self.checking {
            for entry in path.read_dir()? {
                let entry = entry?;
                ensure!(
                    entry.file_name() == ".emerca-generation" && entry.file_type()?.is_file(),
                    "expected fresh staging directory"
                );
            }
        }
        self.directories.insert(path.to_owned());
        Ok(())
    }
    pub fn directory(&mut self, path: &Path) -> Result<()> {
        if self.directories.insert(path.to_owned()) {
            ensure!(
                self.directories.len() <= 100_000,
                "installation directory limit exceeded"
            );
            if self.checking {
                self.plain(path, true)?;
            } else {
                fs::create_dir(path)?;
            }
        }
        Ok(())
    }
    pub fn begin_package(&mut self) {
        self.package_files.clear();
    }
    pub fn contains_target(&self, path: &Path) -> bool {
        self.package_files.contains(path)
    }
    pub fn file(&mut self, path: &Path, mut source: impl Read, size: u64) -> Result<()> {
        self.files += 1;
        self.bytes += size;
        ensure!(
            self.files <= 500_000 && self.bytes <= 8 * 1024 * 1024 * 1024,
            "installation file or byte limit exceeded"
        );
        self.package_files.insert(path.to_owned());
        if self.checking {
            self.plain(path, false)?;
            let mut existing = File::open(path)?;
            ensure!(existing.metadata()?.len() == size, "file length changed");
            let mut buf = [0; 8192];
            let mut other = [0; 8192];
            let mut total = 0;
            loop {
                let n = source.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                existing.read_exact(&mut other[..n])?;
                ensure!(buf[..n] == other[..n], "installed bytes changed");
                total += n as u64;
            }
            ensure!(total == size, "truncated archive file");
        } else {
            ensure!(
                io::copy(&mut source, &mut File::create_new(path)?)? == size,
                "truncated archive file"
            );
        }
        Ok(())
    }
    #[cfg(unix)]
    pub fn executable(&mut self, target: &Path, relative: &str, link: &Path) -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        self.files += 1;
        if self.checking {
            ensure!(
                fs::read_link(link)? == Path::new(relative)
                    && target.metadata()?.permissions().mode() & 0o7777 == 0o755,
                "executable changed"
            );
        } else {
            fs::set_permissions(target, fs::Permissions::from_mode(0o755))?;
            symlink(relative, link)?;
        }
        Ok(())
    }
    pub fn finish(&self) -> Result<()> {
        if self.checking {
            // Every expected entry was checked above. Include the generation
            // marker, exclude the root directory, and reject extra entries.
            let expected = self.directories.len() + self.files;
            let mut count = 0;
            for dir in &self.directories {
                for entry in dir.read_dir()? {
                    entry?;
                    count += 1;
                    ensure!(count <= expected, "unexpected installed files");
                }
            }
            ensure!(count == expected, "incomplete tree");
        }
        Ok(())
    }
}
