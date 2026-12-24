use emerca::acquisition::{Event, Progress};
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal, Write},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    placed: Option<(usize, usize, String)>,
    phase: &'static str,
    transfers: BTreeMap<String, (Instant, u64, u64, Option<u64>)>,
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
                self.phase = "Acquire and verify";
                self.total = n;
                format!("Acquiring {n} packages")
            }
            Event::Placed(n, total, id) => {
                self.placed = Some((n, total, id));
                return None;
            }
            Event::Phase(phase) => {
                self.placed = None;
                self.phase = phase;
                return Some(phase.to_owned());
            }
            Event::Transfer(id, n, total) => {
                self.transfers
                    .entry(id)
                    .or_insert_with(|| (Instant::now(), n, n, total))
                    .2 = n;
                return None;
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
                self.transfers.remove(&id);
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
    let (tx, rx) = mpsc::sync_channel(128);
    let rich = tty && !verbose && std::env::var_os("NO_COLOR").is_none();
    if tty && !rich {
        eprintln!(
            "EMERCA {}    Engineered for execution.",
            env!("CARGO_PKG_VERSION")
        );
    }
    let progress = Arc::new(move |event| {
        let phase = matches!(event, Event::Phase(_));
        let message = update.lock().unwrap().record(event, verbose);
        if let Some(m) = message
            && !rich
            && (!phase || tty || verbose)
        {
            let _ = tx.try_send(m);
        }
    });
    std::thread::scope(|scope| {
        let render = scope.spawn(move || {
            let mut last = start;
            let mut bytes = 0;
            let mut output = io::stderr();
            let mut frame = Vec::new();
            let mut speed = 0.;
            let mut compact = String::new();
            let project = std::env::current_dir()
                .ok()
                .and_then(|p| {
                    p.file_name().map(|v| {
                        v.to_string_lossy()
                            .chars()
                            .filter(|c| c.is_ascii_graphic() || *c == ' ')
                            .take(36)
                            .collect::<String>()
                    })
                })
                .unwrap_or_default();
            loop {
                let event = rx.recv_timeout(Duration::from_millis(125));
                let done = matches!(event, Err(mpsc::RecvTimeoutError::Disconnected));
                if let Ok(msg) = event {
                    let _ = writeln!(output, "{msg}");
                }
                if tty && !verbose && (done || last.elapsed() >= Duration::from_millis(120)) {
                    let (width, height) = terminal_size::terminal_size_of(io::stderr())
                        .map_or((80, 24), |s| (s.0.0 as usize, s.1.0 as usize));
                    let s = state.lock().unwrap();
                    let instant = (s.bytes - bytes) as f64
                        / last.elapsed().as_secs_f64().max(0.001)
                        / 1048576.;
                    speed = if s.active.is_empty() {
                        0.
                    } else {
                        0.72 * speed + 0.28 * instant
                    };
                    last = Instant::now();
                    bytes = s.bytes;
                    if rich {
                        let rows = if done {
                            Vec::new()
                        } else {
                            s.dashboard(width, height, speed, &project, start.elapsed())
                        };
                        drop(s);
                        let patch = redraw(&frame, &rows);
                        if !patch.is_empty() {
                            let _ = output.write_all(patch.as_bytes());
                            let _ = output.flush();
                        }
                        frame = rows;
                    } else {
                        let next = s.line(width, unicode, speed);
                        drop(s);
                        if next != compact {
                            let _ = write!(output, "\r{next:len$}", len = compact.chars().count());
                            let _ = output.flush();
                            compact = next;
                        }
                    }
                }
                if done {
                    if !compact.is_empty() {
                        let _ = writeln!(output);
                    }
                    break;
                }
            }
            Arc::try_unwrap(state).ok().unwrap().into_inner().unwrap()
        });
        let result = work(progress);
        let s = render.join().unwrap();
        if rich {
            let (color, label) = if result.is_ok() {
                ("92", "Verified")
            } else {
                ("91", "Stopped")
            };
            eprintln!(
                "  \x1b[1;96mEMERCA\x1b[0m   \x1b[{color}m{label}\x1b[0m   {}/{} SHA-512   {:.2}s\n  {} cached   {} downloaded   {:.2} MiB   {} retries",
                s.verified,
                s.total,
                start.elapsed().as_secs_f64(),
                s.cached,
                s.verified - s.cached,
                s.bytes as f64 / 1048576.,
                s.retries
            );
            return result;
        }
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

impl State {
    fn dashboard(
        &self,
        width: usize,
        height: usize,
        rate: f64,
        project: &str,
        elapsed: Duration,
    ) -> Vec<String> {
        let w = width.saturating_sub(3).min(104);
        if w < 36 || height < 7 {
            return vec![self.line(width, false, rate)];
        }
        let (done, total) = self
            .placed
            .as_ref()
            .map_or((self.verified, self.total), |(i, t, _)| (*i, *t));
        let stage = match self.phase {
            "Acquire and verify" => 1,
            "Verify installation" | "Extract and link packages" => 2,
            "Commit node_modules" => 3,
            _ => 0,
        };
        let secs = elapsed.as_secs();
        let clock = format!("{:02}:{:02}", secs / 60, secs % 60);
        let title = clip(project, w - 26);
        let pad = w - 24 - title.len();
        let mut rows = vec![format!(
            "  \x1b[1;30;106m EMERCA \x1b[0m \x1b[90mv{}\x1b[0m  \x1b[1m{title}\x1b[0m{space:pad$}\x1b[90m{clock}\x1b[0m",
            env!("CARGO_PKG_VERSION"),
            space = ""
        )];
        if w >= 56 && height >= 10 {
            let mut steps = String::from("  ");
            for (i, name) in ["Resolve", "Acquire", "Install", "Commit"]
                .iter()
                .enumerate()
            {
                let color = if i < stage {
                    "92"
                } else if i == stage {
                    "1;96"
                } else {
                    "90"
                };
                let point = if i < stage {
                    "✓"
                } else if i == stage {
                    "●"
                } else {
                    "○"
                };
                steps.push_str(&format!("\x1b[{color}m{point} {name}\x1b[0m"));
                if i < 3 {
                    steps.push_str("\x1b[90m ── \x1b[0m");
                }
            }
            rows.push(steps);
        }
        let status = if total > 0 {
            format!("{done}/{total}   {:>3}%", done * 100 / total.max(1))
        } else {
            "Working".into()
        };
        let len = w - status.len() - 2;
        let full = len * done / total.max(1);
        rows.push(format!(
            "  \x1b[96m{}\x1b[90m{}\x1b[0m  \x1b[1m{status}\x1b[0m",
            "━".repeat(full),
            "─".repeat(len - full)
        ));
        let stats = format!(
            "{} cached   {} fetched   {} active   {} retries",
            self.cached,
            self.verified - self.cached,
            self.active.len(),
            self.retries
        );
        rows.push(format!("  {}", clip(&stats, w)));
        let speed = format!(
            "{:.2} MiB    {rate:.2} MiB/s    SHA-512",
            self.bytes as f64 / 1048576.
        );
        rows.push(format!("  \x1b[90m{}\x1b[0m", clip(&speed, w)));
        let room = height.saturating_sub(rows.len() + 3).min(5);
        if room > 0 {
            rows.push(format!("  \x1b[1;36m{}\x1b[0m", clip(self.phase, w)));
            if let Some((_, _, id)) = &self.placed {
                rows.push(format!("  \x1b[92m✓\x1b[0m {}", clip(id, w - 2)));
            }
            for (id, state) in self.active.iter().take(room - 1) {
                let mut detail = String::new();
                if let Some((start, initial, n, total)) = self.transfers.get(id) {
                    let bps = (n - initial) as f64 / start.elapsed().as_secs_f64().max(0.001);
                    detail = match total {
                        Some(size) if *size < 1024 => format!("{n}/{size} B"),
                        Some(size) => format!(
                            "{:.1}/{:.1} MiB",
                            *n as f64 / 1048576.,
                            *size as f64 / 1048576.
                        ),
                        None => format!("{:.1} MiB", *n as f64 / 1048576.),
                    };
                    if w >= 64 {
                        detail.push_str(&format!("  {:>6.1} KiB/s", bps / 1024.));
                    }
                    if w >= 80
                        && let Some(size) = total
                        && bps > 0.
                        && size > n
                    {
                        detail.push_str(&format!("  ETA {:>3.0}s", (size - n) as f64 / bps));
                    }
                }
                let detail = clip(&detail, w - 20);
                let col = w - detail.len() - 7;
                let label = clip(id, col);
                rows.push(format!(
                    "  \x1b[96m{state:5}\x1b[0m {label:col$} \x1b[90m{detail}\x1b[0m"
                ));
            }
        }
        rows.resize(height.saturating_sub(2).min(10), String::new());
        rows
    }
}

fn clip(s: &str, width: usize) -> String {
    if s.len() <= width {
        return s.to_owned();
    }
    let mut text = s.chars().take(width.saturating_sub(3)).collect::<String>();
    text.push_str(&".".repeat(width.min(3)));
    text
}
#[test]
fn dashboard_tracks_jobs() {
    let mut s = State::default();
    for event in [
        Event::Total(2),
        Event::Download("a".into()),
        Event::Transfer("a".into(), 0, Some(100)),
        Event::Transfer("a".into(), 50, Some(100)),
    ] {
        s.record(event, false);
    }
    assert!(
        s.dashboard(100, 12, 1., "demo", Duration::ZERO)
            .join(" ")
            .contains("50/100 B")
    );
    s.record(Event::Verified("a".into(), 1, false), false);
    assert!(s.transfers.is_empty());
    assert!(
        s.dashboard(60, 10, 0., "demo", Duration::ZERO)
            .join(" ")
            .contains("1/2")
    );
}

// Keep the cursor below the frame. Only overwrite changed rows, never clear the screen.
fn redraw(old: &[String], new: &[String]) -> String {
    let mut out = String::new();
    if old == new {
        return out;
    }
    if new.len() > old.len() {
        out.push_str(&"\r\n".repeat(new.len() - old.len()));
    }
    let height = old.len().max(new.len());
    for i in 0..height {
        if old.get(i) == new.get(i) {
            continue;
        }
        let up = height - i;
        let line = new.get(i).map_or("", String::as_str);
        out.push_str(&format!("\x1b[{up}A\r{line}\x1b[K\x1b[{up}B\r"));
    }
    if old.len() > new.len() {
        out.push_str(&format!("\x1b[{}A", old.len() - new.len()));
    }
    out
}
#[test]
fn redraw_only_changes_one_line() {
    let old = ["static".into(), "a".into()];
    assert!(redraw(&old, &old).is_empty());
    let change = redraw(&old, &["static".into(), "b".into()]);
    assert!(!change.contains("static") && !change.contains("\x1b[J") && change.contains('b'));
}

#[test]
fn resize_and_progress_are_bounded() {
    let mut state = State::default();
    state.record(Event::Total(1158), false);
    state.record(Event::Placed(431, 1158, "@scope/package".into()), false);
    for width in [24, 42, 60, 80, 130] {
        let rows = state.dashboard(
            width,
            16,
            0.,
            "a long project name for wrapping",
            Duration::from_secs(51),
        );
        for row in rows {
            let mut ansi = false;
            let visible = row
                .chars()
                .filter(|c| {
                    if *c == '\x1b' {
                        ansi = true;
                    }
                    if ansi {
                        if *c == 'm' {
                            ansi = false;
                        }
                        false
                    } else {
                        true
                    }
                })
                .count();
            assert!(visible < width, "{visible} columns in {width}: {row}");
        }
    }
}
