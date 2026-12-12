use emerca::acquisition::{Event, Progress};
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal, Write},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    total: usize,
    verified: usize,
    cached: usize,
    bytes: u64,
    retries: usize,
    active: BTreeMap<String, &'static str>,
}
impl State {
    fn record(&mut self, e: Event, verbose: bool) -> Option<String> {
        let message = match e {
            Event::Total(n) => {
                self.total = n;
                format!("Acquiring {n} packages")
            }
            Event::Checking(id) => {
                self.active.insert(id, "check");
                return None;
            }
            Event::Download(id) => {
                self.active.insert(id.clone(), "get");
                format!("Downloading {id}")
            }
            Event::Bytes(n) => {
                self.bytes += n as u64;
                return None;
            }
            Event::Retry(id, n, reason) => {
                self.retries += 1;
                return Some(format!("Retry {n}/2  {id}  {reason}"));
            }
            Event::Verifying(id) => {
                self.active.insert(id, "hash");
                return None;
            }
            Event::Verified(id, n, cached) => {
                self.active.remove(&id);
                self.verified += n;
                if cached {
                    self.cached += n
                }
                format!(
                    "SHA-512 OK  {id}  ({n} packages, {})",
                    if cached { "cached" } else { "downloaded" }
                )
            }
        };
        verbose.then_some(message)
    }
    fn line(&self, width: usize, unicode: bool, rate: f64) -> String {
        let mut s = format!(
            "{}/{} OK  {} active  {:.1} MiB/s",
            self.verified,
            self.total,
            self.active.len(),
            rate
        );
        if width >= 100 && self.total > 0 {
            let filled = 12 * self.verified / self.total;
            let (full, empty) = if unicode { ("━", "─") } else { ("#", "-") };
            s.insert_str(
                0,
                &format!("[{}{}] ", full.repeat(filled), empty.repeat(12 - filled)),
            );
        }
        if width >= 86 {
            s.push_str(&format!(
                "  {:.1} MiB  {} cached  {} fetched",
                self.bytes as f64 / 1048576.,
                self.cached,
                self.verified - self.cached
            ));
        }
        if width >= 55 {
            s.push_str("  SHA-512");
        }
        for (name, phase) in &self.active {
            s.push_str(if unicode { "  · " } else { "  | " });
            s.push_str(&format!("{phase} {name}"));
            if s.chars().count() >= width {
                break;
            }
        }
        s.chars().take(width.saturating_sub(1)).collect()
    }
}

pub fn run(
    quiet: bool,
    verbose: bool,
    work: impl FnOnce(Progress) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if quiet {
        return work(Arc::new(|_| {}));
    }
    let start = Instant::now();
    let tty = io::stderr().is_terminal() && std::env::var("TERM").as_deref() != Ok("dumb");
    let unicode = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok())
        .is_some_and(|s| s.to_ascii_lowercase().contains("utf"));
    let state = Arc::new(Mutex::new(State::default()));
    let update = state.clone();
    let (tx, rx) = mpsc::channel();
    let progress = Arc::new(move |event| {
        let message = update.lock().unwrap().record(event, verbose);
        if let Some(m) = message {
            let _ = tx.send(m);
        }
    });
    std::thread::scope(|scope| {
        let render = scope.spawn(move || {
            let mut last = start;
            let mut bytes = 0;
            let mut previous = 0;
            let mut output = io::stderr();
            loop {
                let event = rx.recv_timeout(Duration::from_millis(125));
                if previous > 0 {
                    let _ = write!(output, "\r{:previous$}\r", "");
                    previous = 0;
                }
                match event {
                    Ok(msg) => {
                        let _ = writeln!(output, "{msg}");
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => {}
                }
                if tty && last.elapsed() >= Duration::from_millis(120) {
                    let width = terminal_size::terminal_size_of(io::stderr())
                        .map_or(60, |s| s.0.0 as usize);
                    let s = state.lock().unwrap();
                    let rate = (s.bytes - bytes) as f64 / last.elapsed().as_secs_f64() / 1048576.;
                    last = Instant::now();
                    bytes = s.bytes;
                    let line = if s.total == 0 {
                        "Resolving npm metadata"
                            .chars()
                            .take(width.saturating_sub(1))
                            .collect()
                    } else {
                        s.line(width, unicode, rate)
                    };
                    drop(s);
                    previous = line.chars().count();
                    let _ = write!(output, "\r{line}");
                    let _ = output.flush();
                }
            }
            Arc::try_unwrap(state).ok().unwrap().into_inner().unwrap()
        });
        let result = work(progress);
        let s = render.join().unwrap();
        let _ = writeln!(
            io::stderr(),
            "{}  {}/{} SHA-512 verified  {} downloaded  {} cached  {} bytes  {} retries  {:.2}s",
            if result.is_ok() {
                "Acquired"
            } else {
                "Stopped"
            },
            s.verified,
            s.total,
            s.verified - s.cached,
            s.cached,
            s.bytes,
            s.retries,
            start.elapsed().as_secs_f64()
        );
        result
    })
}

#[test]
fn narrow_ascii_and_verified_counts() {
    let mut state = State::default();
    for event in [
        Event::Total(2),
        Event::Download("a".into()),
        Event::Bytes(25),
        Event::Verifying("a".into()),
    ] {
        state.record(event, false);
    }
    assert_eq!(state.verified, 0);
    assert!(state.line(100, false, 0.).is_ascii());
    assert_eq!(state.line(8, true, 0.).len(), 7);
    state.record(Event::Verified("a".into(), 2, true), false);
    assert_eq!((state.cached, state.verified), (2, 2));
}
