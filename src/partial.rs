use crate::store::{MAX, Store};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::{
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::PathBuf,
};
use tempfile::NamedTempFile;

#[derive(Default, Serialize, Deserialize)]
struct State {
    source: String,
    tag: String,
    total: u64,
    offset: u64,
}
pub(crate) struct Partial {
    _lease: File,
    data: PathBuf,
    journal: PathBuf,
    state: State,
    writer: Option<File>,
    saved: u64,
}
fn strong(tag: &str) -> bool {
    tag.len() >= 2
        && tag.len() <= 512
        && tag.starts_with('"')
        && tag.ends_with('"')
        && tag[1..tag.len() - 1]
            .bytes()
            .all(|b| b == 33 || (35..=126).contains(&b))
}
impl Partial {
    pub fn open(store: &Store, key: &str, url: &str) -> Result<Option<Self>> {
        let dir = store.root.join("partial");
        let lease = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{key}.lease")))?;
        if lease.try_lock().is_err() {
            return Ok(None);
        }
        let data = dir.join(format!("{key}.partial"));
        let journal = dir.join(format!("{key}.json"));
        let mut state = State::default();
        if let (Ok(j), Ok(d)) = (journal.symlink_metadata(), data.symlink_metadata())
            && j.is_file()
            && d.is_file()
            && j.len() < 4096
            && let Ok(s) = serde_json::from_reader::<_, State>(File::open(&journal)?.take(4096))
            && s.source == url
            && strong(&s.tag)
            && s.offset > 0
            && s.offset < s.total
            && s.total <= MAX as u64
            && d.len() >= s.offset
        {
            state = s;
        }
        Ok(Some(Self {
            _lease: lease,
            data,
            journal,
            state,
            writer: None,
            saved: 0,
        }))
    }
    pub fn range(&self) -> Option<(u64, &str)> {
        (self.state.offset > 0).then_some((self.state.offset, &self.state.tag))
    }
    pub fn matches(&self, r: &reqwest::Response) -> bool {
        let s = &self.state;
        r.status() == 206
            && s.offset > 0
            && r.url().as_str() == s.source
            && r.content_length() == Some(s.total - s.offset)
            && r.headers().get("etag").is_some_and(|h| h == s.tag.as_str())
            && r.headers().get("content-range").is_some_and(|h| {
                h == format!("bytes {}-{}/{}", s.offset, s.total - 1, s.total).as_str()
            })
    }
    pub fn reset(&mut self, r: &reqwest::Response, url: &str) -> Result<bool> {
        self.clear()?;
        let tag = r
            .headers()
            .get("etag")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let total = r.content_length().unwrap_or_default();
        if !strong(tag) || total == 0 || total > MAX as u64 || r.url().as_str() != url {
            return Ok(false);
        }
        self.state = State {
            tag: tag.into(),
            source: url.into(),
            total,
            offset: 0,
        };
        Ok(true)
    }
    pub fn clear(&mut self) -> Result<()> {
        self.writer = None;
        for path in [&self.journal, &self.data] {
            if path.try_exists()? {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
    pub fn prefix(&mut self, out: &mut impl Write, hash: &mut Sha512) -> Result<()> {
        // Never reopen a checkpoint for writing. Copy only its committed prefix.
        let mut fresh = NamedTempFile::new_in(self.data.parent().unwrap())?;
        if self.state.offset > 0 {
            let mut input = File::open(&self.data)?.take(self.state.offset);
            let mut buf = [0; 65536];
            while input.limit() > 0 {
                let n = input.read(&mut buf)?;
                ensure!(n > 0, "short checkpoint");
                hash.update(&buf[..n]);
                out.write_all(&buf[..n])?;
                fresh.write_all(&buf[..n])?;
            }
            fresh.as_file().sync_all()?;
        }
        self.saved = self.state.offset;
        self.writer = Some(fresh.persist(&self.data)?);
        Ok(())
    }
    pub fn record(&mut self, out: &mut BufWriter<&mut NamedTempFile>, n: u64) -> Result<()> {
        self.state.offset += n;
        if self.state.offset - self.saved >= 1048576 {
            self.save(out)?;
        }
        Ok(())
    }
    pub fn save(&mut self, out: &mut BufWriter<&mut NamedTempFile>) -> Result<()> {
        if self.state.offset <= self.saved || self.state.offset >= self.state.total {
            return Ok(());
        }
        out.flush()?;
        let mut input = File::open(out.get_ref().path())?;
        use std::io::Seek;
        input.seek(std::io::SeekFrom::Start(self.saved))?;
        let writer = self.writer.as_mut().unwrap();
        ensure!(
            std::io::copy(&mut input, writer)? == self.state.offset - self.saved,
            "checkpoint length"
        );
        writer.sync_all()?;
        let mut j = NamedTempFile::new_in(self.data.parent().unwrap())?;
        serde_json::to_writer(&mut j, &self.state)?;
        j.as_file().sync_all()?;
        j.persist(&self.journal)?;
        self.saved = self.state.offset;
        Ok(())
    }
}
