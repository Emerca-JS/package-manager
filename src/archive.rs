use crate::{Package, input};
use anyhow::{Context, Result, bail, ensure};
use flate2::bufread::GzDecoder;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    path::Path,
    time::{Duration, Instant},
};

const MAX_STREAM: u64 = 512 * 1024 * 1024;
const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
const MAX_PATH: usize = 1024;

// Restrict spelling on every host so a lock cannot introduce different aliases
// on NTFS, APFS, or a case-sensitive filesystem.
pub(crate) fn component(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && s.len() <= 255
            && !s.ends_with(['.', ' '])
            && s.bytes()
                .all(|b| b.is_ascii() && !b.is_ascii_control() && !b"<>:\"/\\|?*".contains(&b)),
        "unsafe or unsupported path component"
    );
    let lower = s.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    ensure!(
        !matches!(stem, "aux" | "con" | "prn" | "nul" | "conin$" | "conout$")
            && !(stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.as_bytes()[3].is_ascii_digit()),
        "reserved device name"
    );
    Ok(())
}

struct Deadline<R> {
    reader: R,
    started: Instant,
}
impl<R: Read> Read for Deadline<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.started.elapsed() > Duration::from_secs(120) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.reader.read(buf)
    }
}

// Parse raw entries so sparse maps and extended names cannot allocate memory
// based on untrusted sizes before we enforce our limits.
fn extension<R: Read>(entry: &mut tar::Entry<'_, R>) -> Result<(String, Option<u64>)> {
    ensure!(entry.size() <= 16 * 1024, "oversized tar extension");
    if entry.header().entry_type().is_gnu_longname() {
        let mut path = String::new();
        entry.read_to_string(&mut path)?;
        if path.ends_with('\0') {
            path.pop();
        }
        return Ok((path, None));
    }
    let mut path = None;
    let mut size = None;
    for field in entry.pax_extensions()?.context("missing PAX data")? {
        let field = field?;
        match field.key()? {
            "path" if path.is_none() => path = Some(field.value()?.to_owned()),
            "mtime" | "atime" | "ctime" | "uid" | "gid" | "uname" | "gname" | "dev" | "ino"
            | "nlink" | "SCHILY.dev" | "SCHILY.ino" | "SCHILY.nlink" => (),
            key if key.starts_with("NODETAR.") => (),
            "size" if size.is_none() => size = Some(field.value()?.parse::<u64>()?),
            _ => bail!("unsupported or duplicate PAX extension"),
        }
    }
    Ok((path.context("unsupported PAX record without path")?, size))
}

pub(crate) fn extract(
    file: File,
    dest: &Path,
    package: &Package,
    tree: &mut crate::tree::Tree,
    npm: bool,
) -> Result<Value> {
    let decoder = GzDecoder::new(BufReader::new(file));
    let mut stream = Deadline {
        reader: decoder,
        started: Instant::now(),
    }
    .take(MAX_STREAM + 1);
    let mut paths: BTreeMap<String, (String, bool, bool)> = BTreeMap::new();
    let mut dotted = std::collections::BTreeSet::new();
    let mut pending = None;
    let mut manifest = None;
    let mut root_seen = false;
    let mut prefix_name = None;
    let mut archive = tar::Archive::new(&mut stream);
    'entries: for (index, entry) in archive.entries()?.raw(true).enumerate() {
        ensure!(index < MAX_ENTRIES, "too many archive records");
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if kind.is_gnu_longname() || kind.is_pax_local_extensions() {
            ensure!(pending.is_none(), "stacked tar extensions");
            pending = Some(extension(&mut entry)?);
            continue;
        }
        ensure!(
            kind.is_file() || (kind.is_dir() && entry.size() == 0),
            "unsupported tar entry type"
        );

        let name = match pending.take() {
            Some((path, size)) => {
                ensure!(
                    size.is_none_or(|n| n == entry.size()),
                    "conflicting PAX size"
                );
                path
            }
            None => String::from_utf8(entry.path_bytes().into_owned())?,
        };
        let name = if kind.is_dir() {
            name.strip_suffix('/').unwrap_or(&name)
        } else {
            &name
        };
        // Some DefinitelyTyped archives use the unscoped name as their root.
        let (root, relative) = name
            .split_once('/')
            .map_or((name, None), |(r, p)| (r, Some(p)));
        ensure!(
            root == "package"
                || Some(root) == package.name.rsplit('/').next()
                || (package.name.starts_with("@types/")
                    && package.version.rsplit_once('.').is_some_and(
                        |(series, _)| root == format!("{} v{series}", &package.name[7..])
                    )),
            "unexpected archive prefix"
        );
        ensure!(
            prefix_name.get_or_insert_with(|| root.to_owned()) == root,
            "mixed archive roots"
        );
        if kind.is_dir() && relative.is_none() {
            ensure!(!root_seen, "duplicate archive root");
            root_seen = true;
            continue;
        }
        let relative = relative.context("file outside package directory")?;
        // Normalize the npm tar spelling package/./file before collision checks.
        let dot = relative.starts_with("./");
        let relative = relative.strip_prefix("./").unwrap_or(relative);
        ensure!(relative.len() <= MAX_PATH, "archive path too long");
        // Large prebuilt Node addons (including SWC) are streamed under the same archive budget.
        let limit = if relative.ends_with(".node") {
            192 * 1024 * 1024
        } else {
            MAX_FILE
        };
        ensure!(entry.size() <= limit, "archive file too large");
        let mut path = dest.to_path_buf();
        let mut prefix = String::new();
        let mut parts = relative.split('/').enumerate().peekable();
        while let Some((depth, part)) = parts.next() {
            ensure!(depth < 32, "archive path too deep");
            component(part)?;
            ensure!(
                !part.eq_ignore_ascii_case("node_modules")
                    || (depth > 0 && relative.starts_with("test/")),
                "bundled dependencies unsupported"
            );
            path.push(part);
            prefix.push('/');
            prefix.push_str(part);
            let last = parts.peek().is_none();
            let dir = !last || kind.is_dir();
            let key = prefix.to_ascii_lowercase();
            // Only traverse directories created here. Exclusive creation also
            // catches filesystem aliases not covered by lexical checks.
            if let Some((spelling, explicit, was_dir)) = paths.get_mut(&key) {
                if last && !dir && !*was_dir && !dot && spelling == &prefix && dotted.remove(&key) {
                    // npm archives sometimes repeat ./dist/index.js as dist/index.js. Never overwrite it.
                    let mut file = File::open(&path)?;
                    ensure!(
                        file.metadata()?.len() == entry.size(),
                        "conflicting duplicate size"
                    );
                    let mut buf = [0u8; 8192];
                    let mut other = [0u8; 8192];
                    loop {
                        let n = entry.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        file.read_exact(&mut other[..n])?;
                        ensure!(buf[..n] == other[..n], "conflicting duplicate bytes");
                    }
                    continue 'entries;
                }
                ensure!(
                    spelling == &prefix && dir && *was_dir && !(last && *explicit),
                    "duplicate or conflicting archive path"
                );
                *explicit |= last;
            } else {
                ensure!(paths.len() < MAX_ENTRIES, "too many archive paths");
                if dot && !dir && relative != "package.json" {
                    dotted.insert(key.clone());
                }
                paths.insert(key, (prefix.clone(), last, dir));
                if dir {
                    tree.directory(&path)?;
                }
            }
        }
        if kind.is_file() {
            if relative == "package.json" {
                ensure!(
                    entry.size() <= input::LIMIT as u64,
                    "oversized package manifest"
                );
            }
            let size = entry.size();
            tree.file(&path, &mut entry, size)?;
            if relative == "package.json" {
                let value = input::json(&fs::read(&path)?)?;
                ensure!(
                    value["name"] == package.name && value["version"] == package.version,
                    "archive identity mismatch"
                );
                ensure!(
                    (if npm {
                        crate::npm_layout::requests(&value)?
                    } else {
                        input::manifest(&value, false)?
                    }) == package.requests,
                    "archive dependency metadata mismatch"
                );
                manifest = Some(value);
            }
        }
    }
    ensure!(pending.is_none(), "dangling tar extension");
    // tar consumes the first end block. Require a second, drain through
    // the gzip CRC, then reject concatenated members or trailing garbage.
    let mut tail = [0; 8192];
    let mut padding = 0;
    loop {
        let n = stream.read(&mut tail)?;
        if n == 0 {
            break;
        }
        ensure!(
            tail[..n].iter().all(|&b| b == 0),
            "unexpected data after tar end"
        );
        padding += n;
    }
    ensure!(stream.limit() > 0, "expanded archive exceeds limit");
    ensure!(padding >= 512 && padding % 512 == 0, "invalid tar trailer");
    ensure!(
        stream
            .into_inner()
            .reader
            .into_inner()
            .fill_buf()?
            .is_empty(),
        "unexpected data after gzip member"
    );
    manifest.context("missing package.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::{Seek, Write};
    use tar::{Builder, EntryType, Header};

    const VALID: &[u8] = br#"{"name":"x","version":"2.0.0"}"#;

    fn tgz(manifest: &[u8], extras: &[(&str, EntryType, &[u8])]) -> Vec<u8> {
        let mut writer = Builder::new(GzEncoder::new(vec![], Compression::fast()));
        let first = ("package/package.json", EntryType::Regular, manifest);
        for (path, kind, data) in std::iter::once(first).chain(extras.iter().copied()) {
            let mut header = Header::new_gnu();
            header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
            header.set_entry_type(kind);
            header.set_size(data.len() as u64);
            header.set_mode(0o6777);
            header.set_cksum();
            writer.append(&header, data).unwrap();
        }
        writer.into_inner().unwrap().finish().unwrap()
    }

    fn check(bytes: &[u8]) -> Result<Value> {
        let mut file = tempfile::tempfile()?;
        file.write_all(bytes)?;
        file.rewind()?;
        let graph: crate::Graph = serde_json::from_str(include_str!("../tests/data/emerca.lock"))?;
        let root = tempfile::tempdir()?;
        let dest = root.path().join("stage");
        fs::create_dir(&dest)?;
        let result = extract(
            file,
            &dest,
            &graph.packages["x@2.0.0"],
            &mut crate::tree::Tree::new(false),
            false,
        );
        assert!(!root.path().join("escape").exists());
        result
    }

    #[test]
    fn paths_and_types() {
        use EntryType::*;
        check(&tgz(VALID, &[("package/lib/index.js", Regular, b"ok")])).unwrap();
        check(&tgz(
            VALID,
            &[
                ("package/./lib/index.js", Regular, b"ok"),
                ("package/lib/index.js", Regular, b"ok"),
            ],
        ))
        .unwrap();
        assert!(
            check(&tgz(
                VALID,
                &[
                    ("package/./lib/index.js", Regular, b"ok"),
                    ("package/lib/index.js", Regular, b"no")
                ]
            ))
            .is_err()
        );
        for path in [
            "package/../escape",
            "x/other",
            "package/C:/bad",
            "/absolute",
            "package/aux.js",
            "package/x:ads",
            "package/..\\escape",
            "package/pkg.",
            "package/a//b",
            "package/node_modules/x",
            "package/package.json",
            "package/Package.json",
        ] {
            assert!(
                check(&tgz(VALID, &[(path, Regular, b"x")])).is_err(),
                "{path}"
            );
        }
        for kind in [Link, Symlink, Char, Block, Fifo, GNUSparse] {
            assert!(check(&tgz(VALID, &[("package/a", kind, b"")])).is_err());
        }
        assert!(
            check(&tgz(
                VALID,
                &[
                    ("././@LongLink", GNULongName, b"package/../escape\0"),
                    ("package/safe", Regular, b"x")
                ]
            ))
            .is_err()
        );
        assert!(
            check(&tgz(
                VALID,
                &[("package/a/b", Regular, b""), ("package/A/c", Regular, b"")]
            ))
            .is_err()
        );
    }

    #[test]
    fn extension_paths_and_depth_limit() {
        use EntryType::{Regular, XHeader};
        let pax = |path: &str| {
            let body = format!(" path={path}\n");
            let line = format!("{}{body}", body.len() + 2);
            check(&tgz(
                VALID,
                &[
                    ("PaxHeader", XHeader, line.as_bytes()),
                    ("package/f", Regular, b"ok"),
                ],
            ))
        };
        pax(&format!("package/{}f", "d/".repeat(31))).unwrap();
        assert!(pax(&format!("package/{}f", "d/".repeat(32))).is_err());
        assert!(pax("package/../escape").is_err());
    }

    #[test]
    fn identity_requests_and_trailers() {
        assert!(check(&tgz(br#"{"name":"z","version":"2.0.0"}"#, &[])).is_err());
        assert!(
            check(&tgz(
                br#"{"name":"x","version":"2.0.0","dependencies":{"y":"*"}}"#,
                &[]
            ))
            .is_err()
        );
        let mut data = tgz(VALID, &[]);
        assert!(check(&data[..data.len() - 1]).is_err());
        data.extend(tgz(VALID, &[]));
        assert!(check(&data).is_err());
    }
}
