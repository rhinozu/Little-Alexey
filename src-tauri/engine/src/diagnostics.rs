//! Local diagnostic journal of Little Alexey.
//!
//! * One format for backend and window events:
//!   `2026-12-15T10:00:00.123Z INFO  [download] s=3f9a1c t=7 download.complete: …`
//! * Sensitive data is removed before anything reaches the disk (`redact`), and once more when a
//!   support report is exported (`scrub`).
//! * Files: `little-alexey.log` plus up to four archives `little-alexey.1.log` … `.4.log`, 2 MB each
//!   (10 MB in total). Only these names are ever rotated or removed.
//! * Repeated identical messages are folded into one line with a counter.
//! * Nothing is sent anywhere; the journal exists only while the app runs.

use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use regex::Regex;
use serde::Serialize;

pub const FILE_NAME: &str = "little-alexey.log";
pub const CRASH_FILE_NAME: &str = "crash_report.txt";
/// Name used by 0.3–0.5; removed on start because the new archives replace it.
const LEGACY_PREVIOUS: &str = "little-alexey.previous.log";
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_FILES: usize = 5;
const REPEAT_WINDOW_SECS: u64 = 30;
const RECENT_PROBLEMS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_uppercase().as_str() {
            "DEBUG" => Some(Self::Debug),
            "INFO" => Some(Self::Info),
            "WARN" | "WARNING" => Some(Self::Warn),
            "ERROR" => Some(Self::Error),
            _ => None,
        }
    }

    /// Level for events written through the plain `log()` call, from the event name.
    fn of_event(event: &str) -> Self {
        let name = event.to_ascii_lowercase();
        if ["error", "panic", "broken", "crash", "failed"].iter().any(|word| name.contains(word)) {
            Self::Error
        } else if ["warning", "timeout", "missing", "stderr_tail", "rejected", "retry", "low_space"]
            .iter()
            .any(|word| name.contains(word))
        {
            Self::Warn
        } else {
            Self::Info
        }
    }
}

struct Repeat {
    key: String,
    count: u64,
    since: Instant,
    level: Level,
    subsystem: String,
    event: String,
}

struct Journal {
    directory: PathBuf,
    repeat: Option<Repeat>,
    recent: VecDeque<String>,
    /// The last write failed (the window shows the journal as failed until a write succeeds).
    failed: bool,
}

static JOURNAL: OnceLock<Mutex<Journal>> = OnceLock::new();
static SESSION: OnceLock<String> = OnceLock::new();
static DEBUG: AtomicBool = AtomicBool::new(false);
static WRITE_FAILURES: AtomicU64 = AtomicU64::new(0);
static ERRORS: AtomicU64 = AtomicU64::new(0);
static WARNINGS: AtomicU64 = AtomicU64::new(0);
static WRITTEN: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static TASK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Tests of the journal itself write to a journal of their own thread, so lines that other tests
    /// (running in parallel) send to the shared journal cannot interleave with theirs.
    static PRIVATE: std::cell::Cell<Option<&'static Mutex<Journal>>> = const { std::cell::Cell::new(None) };
}

/// The journal this call writes to: the shared one; in tests, the thread's own if it has one.
fn current() -> Option<&'static Mutex<Journal>> {
    #[cfg(test)]
    if let Some(private) = PRIVATE.with(|private| private.get()) {
        return Some(private);
    }
    JOURNAL.get()
}

/// Opens the journal in `directory` (the Tauri log directory). Safe to call more than once:
/// the first directory wins.
pub fn initialize(directory: PathBuf) -> io::Result<PathBuf> {
    fs::create_dir_all(&directory)?;
    let _ = fs::remove_file(directory.join(LEGACY_PREVIOUS));
    let journal = JOURNAL.get_or_init(|| {
        Mutex::new(Journal { directory: directory.clone(), repeat: None, recent: VecDeque::new(), failed: false })
    });
    let path = journal.lock().map(|journal| journal.directory.join(FILE_NAME)).unwrap_or_else(|e| e.into_inner().directory.join(FILE_NAME));
    OpenOptions::new().create(true).append(true).open(&path)?;
    Ok(path)
}

pub fn session() -> &'static str {
    SESSION.get_or_init(|| {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let mixed = (nanos as u64) ^ (u64::from(std::process::id()) << 32) ^ 0x9e37_79b9_7f4a_7c15;
        format!("{:06x}", (mixed.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40) & 0xff_ffff)
    })
}

pub fn set_debug(enabled: bool) {
    DEBUG.store(enabled, Ordering::Relaxed);
}

pub fn directory() -> Option<PathBuf> {
    current().and_then(|journal| journal.lock().ok().map(|journal| journal.directory.clone()))
}

pub fn path() -> Option<PathBuf> {
    directory().map(|directory| directory.join(FILE_NAME))
}

/// Archive `n` (1 = newest).
fn archive(directory: &Path, n: usize) -> PathBuf {
    directory.join(format!("little-alexey.{n}.log"))
}

/// Journal files from newest to oldest that exist now.
pub fn files() -> Vec<PathBuf> {
    let Some(directory) = directory() else { return Vec::new() };
    std::iter::once(directory.join(FILE_NAME))
        .chain((1..MAX_FILES).map(|n| archive(&directory, n)))
        .filter(|path| path.is_file())
        .collect()
}

/// Marks log lines written by this thread with a task id (anonymous number from the window).
pub fn set_task(task: Option<u64>) {
    TASK.with(|cell| cell.set(task));
}

pub fn task() -> Option<u64> {
    TASK.with(std::cell::Cell::get)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: &'static str,
    pub session: String,
    pub errors: u64,
    pub warnings: u64,
    pub written: u64,
    pub write_failures: u64,
    pub debug: bool,
}

pub fn status() -> Status {
    let state = if current().is_none() {
        "off"
    } else if current().is_some_and(|journal| journal.lock().map(|journal| journal.failed).unwrap_or(true)) {
        "failed"
    } else {
        "recording"
    };
    Status {
        state,
        session: session().to_owned(),
        errors: ERRORS.load(Ordering::Relaxed),
        warnings: WARNINGS.load(Ordering::Relaxed),
        written: WRITTEN.load(Ordering::Relaxed),
        write_failures: WRITE_FAILURES.load(Ordering::Relaxed),
        debug: DEBUG.load(Ordering::Relaxed),
    }
}

/// Last WARN and ERROR lines of this session, newest last.
pub fn recent_problems() -> Vec<String> {
    current()
        .and_then(|journal| journal.lock().ok().map(|journal| journal.recent.iter().cloned().collect()))
        .unwrap_or_default()
}

fn regexes() -> &'static [Regex; 6] {
    static SET: OnceLock<[Regex; 6]> = OnceLock::new();
    SET.get_or_init(|| {
        [
            // 0: URLs
            Regex::new(r#"(?i)\b(?:https?|ftp|wss?)://[^\s"'<>]+|\bwww\.[^\s"'<>]+"#).unwrap(),
            // 1: lines that carry credentials as a header or setting
            Regex::new(r"(?i)\b(authorization|proxy-authorization|set-cookie|cookie|password|passwd|private[ _-]?key)\s*[:=]").unwrap(),
            // 2: key=value secrets and bearer tokens
            Regex::new(
                r"(?i)\b(access_token|refresh_token|id_token|token|api_?key|sessionid|session|csrftoken|signature|sig|key|auth|secret|client_secret|pwd|pass)=[^\s&;|]+|\b(bearer)\s+[^\s&;|]+",
            )
            .unwrap(),
            // 3: user profile folders: C:\Users\name\…, /home/name/…, /Users/name/…
            Regex::new(r"(?i)(?:[a-z]:)?[\\/](?:users|documents and settings)[\\/][^\\/:*?<>|\r\n]+").unwrap(),
            // 4: PEM blocks and long base64/hex secrets
            Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----|\b[A-Za-z0-9+/_-]{48,}={0,2}").unwrap(),
            // 5: /home/name
            Regex::new(r"/home/[^/\s]+").unwrap(),
        ]
    })
}

/// Removes URLs, secrets and user names from text before it is written.
pub fn redact(text: &str) -> String {
    let [urls, secrets, pairs, profile, blobs, home] = regexes();
    let clean: Vec<String> = text
        .lines()
        .take(80)
        .map(|line| {
            if secrets.is_match(line) {
                return "[строка с секретом скрыта]".to_owned();
            }
            // Windows verbatim prefix (\\?\C:\...) only makes paths harder to read.
            let line = line.replace("\\\\?\\", "");
            let line = urls.replace_all(&line, "[URL скрыт]");
            let line = pairs.replace_all(&line, "$1$2=[скрыто]");
            let line = profile.replace_all(&line, "%USERPROFILE%");
            let line = home.replace_all(&line, "~");
            let line = blobs.replace_all(&line, "[скрыто]");
            line.chars().filter(|ch| !ch.is_control()).take(2000).collect()
        })
        .collect();
    clean.join(" | ")
}

/// Second pass for exported files: the same rules over whole text, line by line.
pub fn scrub(text: &str) -> String {
    text.lines().map(|line| redact(line)).collect::<Vec<_>>().join("\n")
}

/// True if text still contains something the journal must never hold.
pub fn looks_sensitive(text: &str) -> bool {
    let [urls, secrets, pairs, profile, _, home] = regexes();
    text.lines().any(|line| {
        urls.is_match(line)
            || secrets.is_match(line)
            || pairs.find_iter(line).any(|found| !found.as_str().ends_with("=[скрыто]") && !found.as_str().ends_with(" [скрыто]"))
            || profile.find_iter(line).any(|found| !found.as_str().is_empty())
            || home.is_match(line)
    })
}

/// UTC time in ISO 8601 with milliseconds, e.g. 2026-12-15T00:52:13.129Z.
pub fn timestamp(time: SystemTime) -> String {
    let elapsed = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = elapsed.as_secs();
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        elapsed.subsec_millis()
    )
}

/// Shifts archives when the current file is full: .3 → .4, … , current → .1. The oldest is removed.
fn rotate(directory: &Path) {
    let current = directory.join(FILE_NAME);
    if !current.metadata().is_ok_and(|file| file.len() >= MAX_FILE_BYTES) {
        return;
    }
    let _ = fs::remove_file(archive(directory, MAX_FILES - 1));
    for n in (1..MAX_FILES - 1).rev() {
        let from = archive(directory, n);
        if from.is_file() {
            let _ = fs::rename(&from, archive(directory, n + 1));
        }
    }
    let _ = fs::rename(&current, archive(directory, 1));
}

fn subsystem_of(event: &str) -> String {
    let head = event.split('.').next().unwrap_or("app");
    let head: String = head.chars().filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_').take(16).collect();
    if head.is_empty() { "app".into() } else { head }
}

fn format_line(level: Level, subsystem: &str, task: Option<u64>, event: &str, detail: &str) -> String {
    let task = task.map(|id| format!(" t={id}")).unwrap_or_default();
    format!(
        "{} {:<5} [{}] s={}{} {}: {}",
        timestamp(SystemTime::now()),
        level.tag(),
        subsystem,
        session(),
        task,
        event,
        detail
    )
}

fn append(journal: &mut Journal, line: &str, durable: bool) {
    rotate(&journal.directory);
    let path = journal.directory.join(FILE_NAME);
    let result = OpenOptions::new().create(true).append(true).open(&path).and_then(|mut file| {
        writeln!(file, "{line}")?;
        if durable {
            file.sync_data()?;
        }
        Ok(())
    });
    match result {
        Ok(()) => {
            journal.failed = false;
            WRITTEN.fetch_add(1, Ordering::Relaxed);
        }
        Err(_) => {
            // The journal never stops the app. The window shows the failed state.
            journal.failed = true;
            WRITE_FAILURES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn flush_repeat(journal: &mut Journal) {
    if let Some(repeat) = journal.repeat.take() {
        if repeat.count > 0 {
            let line = format_line(
                repeat.level,
                &repeat.subsystem,
                None,
                &repeat.event,
                &format!("предыдущее сообщение повторилось ещё {} раз", repeat.count),
            );
            append(journal, &line, false);
        }
    }
}

/// Writes one event. `subsystem` defaults to the first part of `event` ("download.start" → download).
pub fn write(level: Level, subsystem: Option<&str>, task: Option<u64>, event: &str, detail: &str) {
    if level == Level::Debug && !DEBUG.load(Ordering::Relaxed) {
        return;
    }
    let Some(journal) = current() else { return };
    let Ok(mut journal) = journal.lock() else { return };
    let subsystem = subsystem.map(subsystem_of).unwrap_or_else(|| subsystem_of(event));
    let event: String = event.chars().filter(|ch| !ch.is_control()).take(64).collect();
    let detail = redact(detail);
    let task = task.or_else(self::task);
    match level {
        Level::Error => ERRORS.fetch_add(1, Ordering::Relaxed),
        Level::Warn => WARNINGS.fetch_add(1, Ordering::Relaxed),
        _ => 0,
    };
    // Fold identical messages that come again within 30 s.
    let key = format!("{}|{}|{}|{:?}", level.tag(), event, detail, task);
    if let Some(repeat) = journal.repeat.as_mut() {
        if repeat.key == key && repeat.since.elapsed().as_secs() < REPEAT_WINDOW_SECS {
            repeat.count += 1;
            return;
        }
    }
    flush_repeat(&mut journal);
    let line = format_line(level, &subsystem, task, &event, &detail);
    append(&mut journal, &line, level == Level::Error);
    if level >= Level::Warn {
        if journal.recent.len() == RECENT_PROBLEMS {
            journal.recent.pop_front();
        }
        journal.recent.push_back(line);
    }
    journal.repeat = Some(Repeat { key, count: 0, since: Instant::now(), level, subsystem, event });
}

/// Plain event; the level follows from its name (`*.error` → ERROR, `*.warning` → WARN, …).
pub fn log(event: &str, detail: impl AsRef<str>) {
    write(Level::of_event(event), None, None, event, detail.as_ref());
}

pub fn info(event: &str, detail: impl AsRef<str>) {
    write(Level::Info, None, None, event, detail.as_ref());
}

pub fn warn(event: &str, detail: impl AsRef<str>) {
    write(Level::Warn, None, None, event, detail.as_ref());
}

pub fn error(event: &str, detail: impl AsRef<str>) {
    write(Level::Error, None, None, event, detail.as_ref());
}

/// Writes pending repeat counters and syncs the file (normal exit and crashes).
pub fn flush() {
    let Some(journal) = current() else { return };
    let mut journal = match journal.lock() {
        Ok(journal) => journal,
        Err(poisoned) => poisoned.into_inner(),
    };
    flush_repeat(&mut journal);
    if let Ok(file) = OpenOptions::new().append(true).open(journal.directory.join(FILE_NAME)) {
        let _ = file.sync_all();
    }
}

/// Copies the current journal while holding the writer lock, so a line is never cut in half.
pub fn snapshot_current() -> io::Result<Vec<u8>> {
    let journal = current().ok_or_else(|| io::Error::other("журнал не открыт"))?;
    let mut journal = journal.lock().map_err(|_| io::Error::other("журнал занят"))?;
    flush_repeat(&mut journal);
    fs::read(journal.directory.join(FILE_NAME))
}

/// Records a panic: one ERROR line and a crash report next to the journal.
pub fn record_panic(message: &str, backtrace: &str) {
    let detail = redact(message);
    error("panic", &detail);
    if let Some(directory) = directory() {
        let report = format!(
            "Little Alexey {}\nСеанс: {}\nВремя: {}\nСообщение: {}\n\nСтек вызовов:\n{}\n",
            env!("CARGO_PKG_VERSION"),
            session(),
            timestamp(SystemTime::now()),
            detail,
            scrub(backtrace)
        );
        let _ = fs::write(directory.join(CRASH_FILE_NAME), report);
    }
    flush();
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub time: String,
    pub level: String,
    pub subsystem: String,
    pub session: String,
    pub task: Option<u64>,
    pub text: String,
}

/// Parses a journal line. Lines from 0.3–0.5 (`time pid=… [event] text`) are read as INFO.
pub fn parse_line(line: &str) -> Option<Entry> {
    static NEW: OnceLock<Regex> = OnceLock::new();
    static OLD: OnceLock<Regex> = OnceLock::new();
    let new = NEW.get_or_init(|| {
        Regex::new(r"^(\S+Z) (DEBUG|INFO|WARN|ERROR)\s+\[([^\]]+)\] s=([0-9a-f]+)(?: t=(\d+))? (.*)$").unwrap()
    });
    let old = OLD.get_or_init(|| Regex::new(r"^(\S+Z) pid=\d+ \[([^\]]+)\] (.*)$").unwrap());
    if let Some(found) = new.captures(line) {
        return Some(Entry {
            time: found[1].to_owned(),
            level: found[2].to_owned(),
            subsystem: found[3].to_owned(),
            session: found[4].to_owned(),
            task: found.get(5).and_then(|value| value.as_str().parse().ok()),
            text: found[6].to_owned(),
        });
    }
    old.captures(line).map(|found| Entry {
        time: found[1].to_owned(),
        level: Level::of_event(&found[2]).tag().to_owned(),
        subsystem: subsystem_of(&found[2]),
        session: String::new(),
        task: None,
        text: format!("{}: {}", &found[2], &found[3]),
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub entries: Vec<Entry>,
    pub matched: usize,
    pub has_more: bool,
}

/// Newest-first page of journal entries with the given levels. `skip` entries are skipped,
/// at most `limit` (≤ 500) are returned, so the window never holds the whole journal.
pub fn read_page(levels: &[Level], skip: usize, limit: usize) -> Page {
    let limit = limit.clamp(1, 500);
    let mut all = Vec::new();
    for file in files().iter().rev() {
        let Ok(file) = File::open(file) else { continue };
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            if let Some(entry) = parse_line(&line) {
                if Level::parse(&entry.level).is_some_and(|level| levels.contains(&level)) {
                    all.push(entry);
                }
            }
        }
    }
    let matched = all.len();
    let entries: Vec<Entry> = all.into_iter().rev().skip(skip).take(limit).collect();
    Page { has_more: skip + entries.len() < matched, entries, matched }
}

#[cfg(test)]
pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

/// A journal for this test thread only (see PRIVATE).
#[cfg(test)]
pub(crate) fn private_journal_for_tests(directory: PathBuf) {
    let journal: &'static Mutex<Journal> = Box::leak(Box::new(Mutex::new(Journal { directory, repeat: None, recent: VecDeque::new(), failed: false })));
    PRIVATE.with(|private| private.set(Some(journal)));
}

#[cfg(test)]
pub(crate) fn reset_for_tests(directory: PathBuf) {
    let journal = JOURNAL.get_or_init(|| Mutex::new(Journal { directory: directory.clone(), repeat: None, recent: VecDeque::new(), failed: false }));
    let mut journal = journal.lock().unwrap_or_else(|e| e.into_inner());
    journal.directory = directory;
    journal.repeat = None;
    journal.recent.clear();
    journal.failed = false;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;


    #[test]
    fn logs_hide_urls_secrets_and_user_names() {
        let result = redact(
            "download https://host.test/path?token=abc\nCookie: abc\nnormal error\nretry with token=abc&x=1 www.youtube.com/watch?v=1\nUse --cookies-from-browser to sign in",
        );
        assert!(result.contains("[URL скрыт]"));
        assert!(result.contains("normal error"));
        assert!(result.contains("token=[скрыто]"));
        assert!(!result.contains("host.test"));
        assert!(!result.contains("youtube"));
        assert!(!result.contains("abc"));
        assert!(result.contains("--cookies-from-browser"));
        assert_eq!(redact(r"yt-dlp=\\?\C:\Users\rhino\yt-dlp.exe"), r"yt-dlp=%USERPROFILE%\yt-dlp.exe");
        assert_eq!(redact(r"D:\Video\clip.mp4"), r"D:\Video\clip.mp4");
        assert_eq!(redact("/home/alexey/x"), "~/x");
        assert!(redact("Authorization: Bearer abc.def").contains("скрыта"));
        assert!(redact("-----BEGIN RSA PRIVATE KEY-----").contains("[скрыто]"));
        assert!(!looks_sensitive(&redact(r"C:\Users\rhino\Downloads https://x.test/?sig=1 password=2")));
        assert!(looks_sensitive(r"C:\Users\rhino\Downloads"));
    }

    #[test]
    fn timestamps_are_readable_utc() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let moment = UNIX_EPOCH + Duration::from_millis(1_797_296_000_129);
        assert_eq!(timestamp(moment), "2026-12-15T00:53:20.129Z");
        let leap = UNIX_EPOCH + Duration::from_secs(951_782_400); // 2000-02-29
        assert_eq!(timestamp(leap), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn levels_follow_event_names() {
        assert_eq!(Level::of_event("download.error"), Level::Error);
        assert_eq!(Level::of_event("panic"), Level::Error);
        assert_eq!(Level::of_event("download.warning"), Level::Warn);
        assert_eq!(Level::of_event("process.timeout"), Level::Warn);
        assert_eq!(Level::of_event("download.complete"), Level::Info);
    }

    #[test]
    fn rotation_keeps_five_files_of_two_megabytes() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        private_journal_for_tests(dir.path().to_owned());
        let line = "слово ".repeat(250);
        for n in 0..(MAX_FILE_BYTES as usize * 7 / 2500) {
            write(Level::Info, None, None, "test.fill", &format!("{n} {line}"));
        }
        let mut total = 0;
        let mut names = Vec::new();
        for entry in fs::read_dir(dir.path()).unwrap().flatten() {
            let size = entry.metadata().unwrap().len();
            assert!(size <= MAX_FILE_BYTES + 5000, "{size}");
            total += size;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        assert_eq!(names, ["little-alexey.1.log", "little-alexey.2.log", "little-alexey.3.log", "little-alexey.4.log", "little-alexey.log"]);
        assert!(total <= MAX_FILES as u64 * (MAX_FILE_BYTES + 5000));
        // Foreign files in the folder are never touched.
        fs::write(dir.path().join("notes.txt"), b"keep").unwrap();
        for n in 0..1200 {
            write(Level::Info, None, None, "test.fill", &format!("x{n} {line}"));
        }
        assert!(dir.path().join("notes.txt").is_file());
    }

    #[test]
    fn repeats_are_folded_and_entries_parse() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        private_journal_for_tests(dir.path().to_owned());
        for _ in 0..50 {
            write(Level::Warn, Some("ui"), Some(7), "ui.media", "audio failed");
        }
        write(Level::Error, None, None, "download.error", "Ошибка https://x.test/?token=1");
        flush();
        let text = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(text.matches("audio failed").count(), 1, "{text}");
        assert!(text.contains("повторилось ещё 49 раз"));
        assert!(!text.contains("x.test"));
        let page = read_page(&[Level::Warn, Level::Error], 0, 10);
        assert_eq!(page.entries[0].level, "ERROR");
        assert_eq!(page.entries.last().unwrap().task, Some(7));
        assert_eq!(page.entries.last().unwrap().subsystem, "ui");
        let errors = read_page(&[Level::Error], 0, 10);
        assert_eq!(errors.matched, 1);
        let old = parse_line("2026-12-15T00:00:00.000Z pid=12 [download.error] boom").unwrap();
        assert_eq!((old.level.as_str(), old.subsystem.as_str()), ("ERROR", "download"));
        assert!(recent_problems().iter().any(|line| line.contains("download.error")));
    }

    #[test]
    fn a_journal_that_cannot_be_written_is_reported_not_fatal() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // The journal path is a folder: every write fails.
        fs::create_dir(dir.path().join(FILE_NAME)).unwrap();
        private_journal_for_tests(dir.path().to_owned());
        write(Level::Info, None, None, "test.event", "one");
        assert_eq!(status().state, "failed");
        fs::remove_dir(dir.path().join(FILE_NAME)).unwrap();
        write(Level::Info, None, None, "test.event", "two");
        assert_eq!(status().state, "recording");
    }
}
