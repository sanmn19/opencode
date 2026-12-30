//! Writes shared CLI logs and optionally copies them to stderr.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use log::{Level, LevelFilter, Log, Metadata, Record};
use opencode_util::time;
use serde_json::Value;

use crate::args::LogLevel;

/// The log file is compacted once it passes this size, keeping about `LOG_KEEP_BYTES`.
pub const LOG_MAX_BYTES: u64 = 50 * 1024 * 1024;
pub const LOG_KEEP_BYTES: u64 = 25 * 1024 * 1024;
const LOG_TRIM_INTERVAL: Duration = Duration::from_secs(60 * 60);
const LOG_TRIM_LOCK_STALE: Duration = Duration::from_secs(5 * 60);
const LOG_TRIM_CHUNK: usize = 64 * 1024;

static LOGGER: OnceLock<&'static Logger> = OnceLock::new();

/// What `install` reads from the process: paths, environment, and the `--log-level` flag.
pub struct Options {
    pub level: LevelFilter,
    /// The log directory; `None` when it cannot be resolved (no home directory).
    pub dir: Option<PathBuf>,
    pub channel: String,
    pub print: bool,
}

impl Options {
    pub fn from_env(flag: Option<LogLevel>) -> Self {
        let var = |name: &str| std::env::var(name).ok();
        let channel = opencode_local::channel::Channels::from_env().channel;
        Self {
            level: min_level(flag, var("OPENCODE_LOG_LEVEL").as_deref()),
            dir: opencode_local::paths::Paths::from_env().ok().map(|paths| paths.log),
            print: var("OPENCODE_PRINT_LOGS").as_deref() == Some("1"),
            channel,
        }
    }
}

/// Installs the process logger once. Later calls do nothing.
pub fn install(options: Options) {
    if LOGGER.get().is_some() {
        return;
    }
    let logger: &'static Logger = Box::leak(Box::new(Logger::new(options)));
    if log::set_logger(logger).is_err() {
        return;
    }
    log::set_max_level(logger.level);
    let _ = LOGGER.set(logger);
    if let Some(path) = logger.path.clone() {
        let spawned = std::thread::Builder::new().name("opencode-log-trim".into()).spawn(move || {
            loop {
                let _ = trim(&path, LOG_MAX_BYTES, LOG_KEEP_BYTES);
                std::thread::sleep(LOG_TRIM_INTERVAL);
            }
        });
        if let Err(error) = spawned {
            log::warn!("failed to start the log trim thread: {error}; the log file grows untrimmed");
        }
    }
}

/// The log file, once `install` has run and the directory exists.
pub fn file() -> Option<&'static Path> {
    LOGGER.get().and_then(|logger| logger.path.as_deref())
}

/// `--log-level` overrides `OPENCODE_LOG_LEVEL`. The default is info.
pub fn min_level(flag: Option<LogLevel>, env: Option<&str>) -> LevelFilter {
    if let Some(flag) = flag {
        return match flag {
            LogLevel::All | LogLevel::Trace => LevelFilter::Trace,
            LogLevel::Debug => LevelFilter::Debug,
            LogLevel::Info => LevelFilter::Info,
            LogLevel::Warn | LogLevel::Warning => LevelFilter::Warn,
            LogLevel::Error => LevelFilter::Error,
            LogLevel::Fatal | LogLevel::None => LevelFilter::Off,
        };
    }
    match env.map(str::to_ascii_uppercase).as_deref() {
        Some("DEBUG") => LevelFilter::Debug,
        Some("WARN") => LevelFilter::Warn,
        Some("ERROR") => LevelFilter::Error,
        _ => LevelFilter::Info,
    }
}

/// Release channels share `opencode.log`; local builds log per channel.
pub fn file_name(channel: &str) -> String {
    if channel != "local" {
        return "opencode.log".to_owned();
    }
    let safe: String = channel
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' })
        .collect();
    format!("opencode-{safe}.log")
}

/// Run ID shared by every record from this process.
pub fn run_id() -> &'static str {
    static RUN: OnceLock<String> = OnceLock::new();
    RUN.get_or_init(|| opencode_local::id::v4()[..8].to_owned())
}

struct Logger {
    level: LevelFilter,
    path: Option<PathBuf>,
    file: Option<File>,
    print: bool,
}

impl Logger {
    fn new(options: Options) -> Self {
        let path = options
            .dir
            .as_ref()
            .and_then(|dir| std::fs::create_dir_all(dir).ok().map(|()| dir.join(file_name(&options.channel))));
        let file = path.as_ref().and_then(|path| OpenOptions::new().create(true).append(true).open(path).ok());
        Self { level: options.level, path: file.as_ref().and(path), file, print: options.print }
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        // Other crates' debug and trace records (HTTP connections, TLS) would drown the client's own.
        metadata.level() <= self.level && (metadata.level() <= Level::Info || metadata.target().starts_with("opencode"))
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let fields = fields(record);
        let message = record.args().to_string();
        let now = SystemTime::now();
        let line = format!("{}\n", format_line(now, record.level(), run_id(), &message, &fields));
        // One append per record: lines of concurrent processes do not interleave, and no lock is held, so
        // a panic hook can log too.
        if let Some(mut file) = self.file.as_ref() {
            let _ = file.write_all(line.as_bytes());
        }
        if self.print {
            let _ = io::stderr().write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

fn fields(record: &Record) -> Vec<(String, Field)> {
    struct Collect(Vec<(String, Field)>);
    impl<'kvs> log::kv::VisitSource<'kvs> for Collect {
        fn visit_pair(&mut self, key: log::kv::Key<'kvs>, value: log::kv::Value<'kvs>) -> Result<(), log::kv::Error> {
            let field = if let Some(value) = value.to_bool() {
                Field::Bool(value)
            } else if let Some(value) = value.to_i64() {
                Field::Int(value)
            } else if let Some(value) = value.to_f64() {
                Field::Float(value)
            } else {
                Field::Text(value.to_string())
            };
            self.0.push((key.to_string(), field));
            Ok(())
        }
    }
    let mut collect = Collect(Vec::new());
    let _ = record.key_values().visit(&mut collect);
    collect.0.push(("role".into(), Field::Text("cli".into())));
    collect.0
}

#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl Field {
    fn text(&self) -> String {
        match self {
            Field::Text(text) => text.clone(),
            Field::Int(value) => value.to_string(),
            Field::Float(value) => value.to_string(),
            Field::Bool(value) => value.to_string(),
        }
    }
}

/// Fields use bare values or JSON strings in the shared log format.
pub fn format_line(now: SystemTime, level: Level, run: &str, message: &str, fields: &[(String, Field)]) -> String {
    let timestamp = time::iso(time::millis(now)).unwrap_or_default();
    [
        ("timestamp".to_owned(), timestamp),
        ("level".to_owned(), level.as_str().to_owned()),
        ("run".to_owned(), run.to_owned()),
        ("message".to_owned(), message.to_owned()),
    ]
    .into_iter()
    .chain(fields.iter().map(|(key, value)| (key.clone(), value.text())))
    .map(|(key, value)| format!("{key}={}", quote(&value)))
    .collect::<Vec<_>>()
    .join(" ")
}

/// Bare when the value matches `^[^\s="\\]+$`, else `JSON.stringify(value)`.
fn quote(value: &str) -> String {
    let bare = !value.is_empty() && !value.chars().any(|c| c.is_whitespace() || matches!(c, '=' | '"' | '\\'));
    if bare {
        return value.to_owned();
    }
    Value::from(value).to_string()
}

/// Compact in place: other processes may still be appending through open handles. Start the retained tail on a line
/// boundary.
pub fn trim(target: &Path, max: u64, keep: u64) -> io::Result<()> {
    if std::fs::metadata(target)?.len() <= max {
        return Ok(());
    }
    let lock = PathBuf::from(format!("{}.trim", target.display()));
    match std::fs::create_dir(&lock) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let stale = std::fs::metadata(&lock)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age >= LOG_TRIM_LOCK_STALE);
            if stale {
                let _ = std::fs::remove_dir_all(&lock);
            }
            return Ok(());
        }
        Err(error) => return Err(error),
    }
    let result = compact(target, max, keep);
    let _ = std::fs::remove_dir_all(&lock);
    result
}

fn compact(target: &Path, max: u64, keep: u64) -> io::Result<()> {
    let size = std::fs::metadata(target)?.len();
    if size <= max {
        return Ok(());
    }
    let mut reader = File::open(target)?;
    let start = line_start(&mut reader, size.saturating_sub(keep))?;
    let mut writer = OpenOptions::new().write(true).open(target)?;
    reader.seek(SeekFrom::Start(start))?;
    // Reads run to the current end, so lines appended since the size was taken survive; the write
    // position always trails the read position.
    let mut chunk = vec![0u8; LOG_TRIM_CHUNK];
    let mut written = 0u64;
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        writer.write_all(&chunk[..read])?;
        written += read as u64;
    }
    writer.set_len(written)
}

/// The first byte after the first newline at or after `from`, or the end when the tail has none.
fn line_start(file: &mut File, from: u64) -> io::Result<u64> {
    let mut cursor = from;
    let mut chunk = vec![0u8; LOG_TRIM_CHUNK];
    file.seek(SeekFrom::Start(cursor))?;
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            return Ok(cursor);
        }
        if let Some(newline) = chunk[..read].iter().position(|byte| *byte == b'\n') {
            return Ok(cursor + newline as u64 + 1);
        }
        cursor += read as u64;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use log::{Level, LevelFilter};

    use super::*;

    fn at(millis: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
    }

    #[test]
    fn levels_take_the_flag_then_the_environment() {
        let cases = [
            (None, None, LevelFilter::Info),
            (None, Some("debug"), LevelFilter::Debug),
            (None, Some("WARN"), LevelFilter::Warn),
            (None, Some("Error"), LevelFilter::Error),
            (None, Some("trace"), LevelFilter::Info),
            (None, Some("bogus"), LevelFilter::Info),
            (Some(LogLevel::Debug), Some("error"), LevelFilter::Debug),
            (Some(LogLevel::All), None, LevelFilter::Trace),
            (Some(LogLevel::Trace), None, LevelFilter::Trace),
            (Some(LogLevel::Warning), None, LevelFilter::Warn),
            (Some(LogLevel::Fatal), None, LevelFilter::Off),
            (Some(LogLevel::None), Some("debug"), LevelFilter::Off),
        ];
        for (flag, env, expected) in cases {
            assert_eq!(min_level(flag, env), expected, "{flag:?} {env:?}");
        }
    }

    #[test]
    fn file_names_follow_the_channel() {
        assert_eq!(file_name("local"), "opencode-local.log");
        assert_eq!(file_name("latest"), "opencode.log");
        assert_eq!(file_name("oc-x"), "opencode.log");
    }

    #[test]
    fn lines_use_the_typescript_format() {
        let fields = vec![
            ("version".to_owned(), Field::Text("local".into())),
            ("args".to_owned(), Field::Text(r#"["serve","--port"]"#.into())),
            ("local".to_owned(), Field::Bool(true)),
            ("durationMs".to_owned(), Field::Int(66)),
            ("empty".to_owned(), Field::Text(String::new())),
            ("role".to_owned(), Field::Text("cli".into())),
        ];
        assert_eq!(
            format_line(at(1_793_822_581_271), Level::Info, "44c56d35", "cli starting", &fields),
            r#"timestamp=2026-11-04T20:03:01.271Z level=INFO run=44c56d35 message="cli starting" version=local args="[\"serve\",\"--port\"]" local=true durationMs=66 empty="" role=cli"#
        );
        assert_eq!(
            format_line(at(0), Level::Warn, "x", "a=b\nc\\d", &[]),
            r#"timestamp=1970-01-01T00:00:00.000Z level=WARN run=x message="a=b\nc\\d""#
        );
    }

    #[test]
    fn the_logger_writes_records_to_the_channel_file() {
        let dir = opencode_util::temp::tempdir().unwrap();
        let logger = Logger::new(Options {
            level: LevelFilter::Info,
            dir: Some(dir.path().join("log")),
            channel: "local".into(),
            print: false,
        });
        let record = |level, target, message: &str| {
            logger.log(&Record::builder().level(level).target(target).args(format_args!("{message}")).build());
        };
        record(Level::Info, "opencode_cli", "kept");
        record(Level::Debug, "opencode_cli", "below the level");
        record(Level::Warn, "hyper", "other crate warning");
        let text = std::fs::read_to_string(dir.path().join("log/opencode-local.log")).unwrap();
        let messages: Vec<&str> = text.lines().map(|line| line.split(" message=").nth(1).unwrap()).collect();
        assert_eq!(messages, [r#"kept role=cli"#, r#""other crate warning" role=cli"#]);
        assert_eq!(logger.path.as_deref(), Some(dir.path().join("log/opencode-local.log").as_path()));
    }

    #[test]
    fn other_crates_need_info_and_the_client_follows_the_level() {
        let logger = Logger::new(Options {
            level: LevelFilter::Trace,
            dir: None,
            channel: "local".into(),
            print: false,
        });
        let enabled = |level, target| logger.enabled(&Metadata::builder().level(level).target(target).build());
        assert!(enabled(Level::Trace, "opencode_service::connect"));
        assert!(!enabled(Level::Debug, "reqwest::connect"));
        assert!(enabled(Level::Info, "reqwest::connect"));
    }

    #[test]
    fn trim_keeps_the_tail_from_a_line_boundary() {
        let dir = opencode_util::temp::tempdir().unwrap();
        let path = dir.path().join("opencode-local.log");
        let lines: String = (0..100).map(|index| format!("line {index:03}\n")).collect();
        std::fs::write(&path, &lines).unwrap();
        // Under the limit: nothing changes.
        trim(&path, lines.len() as u64, 10).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), lines);
        // Over it: the head goes, the cut moves forward to the next line.
        trim(&path, 100, 25).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "line 098\nline 099\n");
        assert!(!dir.path().join("opencode-local.log.trim").exists());
        // A tail without a newline is dropped whole.
        std::fs::write(&path, "aaaa\nbbbbbbbbbb").unwrap();
        trim(&path, 4, 4).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn trim_skips_while_another_process_holds_the_lock() {
        let dir = opencode_util::temp::tempdir().unwrap();
        let path = dir.path().join("opencode.log");
        std::fs::write(&path, "a\nb\nc\n").unwrap();
        let lock = dir.path().join("opencode.log.trim");
        std::fs::create_dir(&lock).unwrap();
        trim(&path, 1, 1).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\nb\nc\n");
        // A fresh lock stays; only a stale one is removed.
        assert!(lock.exists());
        let old = SystemTime::now() - Duration::from_secs(6 * 60);
        #[cfg(unix)]
        File::open(&lock).unwrap().set_modified(old).unwrap();
        // A directory opens only with backup semantics, and its time is set only with write access.
        #[cfg(windows)]
        opencode_util::win::set_modified(&lock, old).unwrap();
        trim(&path, 1, 1).unwrap();
        assert!(!lock.exists());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\nb\nc\n");
        trim(&path, 1, 1).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }
}
