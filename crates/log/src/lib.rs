//! Minimal internal diagnostic logging for LiuCast.
//!
//! Opt-in through environment variables:
//! - `LIOCAST_LOG=trace|debug|info|warn|error|off` (unset means silent).
//! - `LIOCAST_LOG_FILE=/path/to/crash.log` appends one line per event and
//!   flushes immediately, so the last line before a SIGSEGV/SIGABRT/panic is
//!   never lost in a stdio buffer. Without a file, enabled lines go to stderr.
//! - `LIOCAST_CAPTURE_DEBUG` keeps its old behaviour and is independent.
//!
//! Lines never contain payload bytes or secret values; callers pass only
//! lengths, pointers/alignment, module names and masked presence flags.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Level {
    Off,
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl Level {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

/// Parses the `LIOCAST_LOG` value. Unknown non-empty values enable `debug` so
/// that a mistyped switch still produces diagnostics instead of silence.
pub fn parse_level(value: &str) -> Level {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "off" | "0" | "false" | "no" => Level::Off,
        "error" | "err" => Level::Error,
        "warn" | "warning" => Level::Warn,
        "info" => Level::Info,
        "trace" => Level::Trace,
        "debug" | "1" | "true" | "yes" | "on" => Level::Debug,
        _ => Level::Debug,
    }
}

#[derive(Clone, Debug)]
struct Config {
    level: Level,
    file: Option<PathBuf>,
}

impl Config {
    fn from_env() -> Self {
        let level = std::env::var("LIOCAST_LOG")
            .map(|value| parse_level(&value))
            .unwrap_or(Level::Off);
        let file = std::env::var_os("LIOCAST_LOG_FILE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self { level, file }
    }
}

struct Logger {
    config: Config,
    start: Instant,
    file: Mutex<Option<File>>,
}

impl Logger {
    fn new(config: Config) -> Self {
        let file = config.file.as_ref().and_then(|path| {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            OpenOptions::new().create(true).append(true).open(path).ok()
        });
        Self {
            config,
            start: Instant::now(),
            file: Mutex::new(file),
        }
    }

    fn enabled(&self, level: Level) -> bool {
        self.config.level != Level::Off && level <= self.config.level
    }

    fn format(&self, level: Level, module: &str, message: &str) -> String {
        let elapsed = self.start.elapsed();
        let mut line = String::with_capacity(message.len() + 80);
        let _ = write!(
            line,
            "[{}.{:06}] {:<5} [{}] {}: {}",
            elapsed.as_secs(),
            elapsed.subsec_micros(),
            level.label(),
            thread_label(),
            module,
            message
        );
        line
    }

    /// Writes one formatted event to the configured file (flush per line) or
    /// to stderr when no file is configured.
    fn emit(&self, level: Level, module: &str, message: &str) {
        let mut line = self.format(level, module, message);
        line.push('\n');
        let mut guard = match self.file.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(file) = guard.as_mut() {
            let _ = file.write_all(line.as_bytes());
            let _ = file.flush();
        } else {
            let mut stderr = std::io::stderr().lock();
            let _ = stderr.write_all(line.as_bytes());
            let _ = stderr.flush();
        }
    }

    /// Writes to the log file only (used by the panic hook, which already
    /// printed to stderr). No-op if no file is configured.
    fn emit_file_only(&self, level: Level, module: &str, message: &str) {
        let mut guard = match self.file.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(file) = guard.as_mut() else {
            return;
        };
        let mut line = self.format(level, module, message);
        line.push('\n');
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

/// Thread label for trace lines: the OS thread name when set, otherwise the
/// stable `ThreadId` debug form (e.g. `ThreadId(3)`) so unnamed worker threads
/// (currently `liucast-stream`) are still distinguishable.
pub fn thread_label() -> String {
    match std::thread::current().name() {
        Some(name) => name.to_string(),
        None => format!("{:?}", std::thread::current().id()),
    }
}

fn logger() -> &'static Logger {
    static LOGGER: OnceLock<Logger> = OnceLock::new();
    LOGGER.get_or_init(|| Logger::new(Config::from_env()))
}

/// Initializes the logger from the environment once. Safe to call repeatedly
/// and from any thread; subsequent calls are no-ops.
pub fn init_from_env() {
    let _ = logger();
}

pub fn enabled(level: Level) -> bool {
    logger().enabled(level)
}

/// Emits one event. Payload bytes and secrets must never be passed here.
pub fn log(level: Level, module: &str, message: &str) {
    let logger = logger();
    if logger.enabled(level) {
        logger.emit(level, module, message);
    }
}

/// Always masks a secret value. Kept as a function so every call site is
/// explicit about intent and the formatted log can never leak the input.
pub fn redact(_secret: &str) -> &'static str {
    "[REDACTED]"
}

/// Reports whether an optional secret exists without revealing its value.
pub fn secret_presence(value: Option<&str>) -> &'static str {
    match value {
        Some(text) if !text.is_empty() => "present [REDACTED]",
        _ => "absent",
    }
}

/// Builds the panic report text (message, exact location, thread, backtrace).
fn panic_report_text(payload: &(dyn std::any::Any + Send), location: Option<&str>) -> String {
    let message = if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "<non-string panic payload>".to_string()
    };
    let backtrace = std::backtrace::Backtrace::force_capture();
    format!(
        "panic at {} thread={}: {}\n{backtrace}",
        location.unwrap_or("<unknown location>"),
        thread_label(),
        message
    )
}

/// Installs a panic hook that records the message, exact `file:line:column`,
/// thread name and a captured backtrace to stderr and to `LIOCAST_LOG_FILE`
/// (flushed immediately), then delegates to the previous hook. Call once at
/// process start.
pub fn install_panic_hook() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    if INSTALLED.set(()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info.location().map(|location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        });
        let text = panic_report_text(info.payload(), location.as_deref());
        {
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "liucast: {text}");
            let _ = stderr.flush();
        }
        let logger = logger();
        logger.emit_file_only(Level::Error, "panic", &text);
        previous(info);
    }));
}

#[macro_export]
macro_rules! log_event {
    ($level:expr, $module:expr, $($arg:tt)*) => {{
        if $crate::enabled($level) {
            $crate::log($level, $module, &format!($($arg)*));
        }
    }};
}

#[macro_export]
macro_rules! trace {
    ($module:expr, $($arg:tt)*) => {
        $crate::log_event!($crate::Level::Trace, $module, $($arg)*)
    };
}

#[macro_export]
macro_rules! debug {
    ($module:expr, $($arg:tt)*) => {
        $crate::log_event!($crate::Level::Debug, $module, $($arg)*)
    };
}

#[macro_export]
macro_rules! info {
    ($module:expr, $($arg:tt)*) => {
        $crate::log_event!($crate::Level::Info, $module, $($arg)*)
    };
}

#[macro_export]
macro_rules! warn {
    ($module:expr, $($arg:tt)*) => {
        $crate::log_event!($crate::Level::Warn, $module, $($arg)*)
    };
}

#[macro_export]
macro_rules! error {
    ($module:expr, $($arg:tt)*) => {
        $crate::log_event!($crate::Level::Error, $module, $($arg)*)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_log_path(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "liucast-log-test-{}-{tag}-{unique}.log",
            std::process::id()
        ))
    }

    fn test_logger(level: Level, path: Option<PathBuf>) -> Logger {
        Logger::new(Config { level, file: path })
    }

    #[test]
    fn level_parsing_covers_documented_values() {
        assert_eq!(parse_level("trace"), Level::Trace);
        assert_eq!(parse_level(" TRACE "), Level::Trace);
        assert_eq!(parse_level("debug"), Level::Debug);
        assert_eq!(parse_level("info"), Level::Info);
        assert_eq!(parse_level("warn"), Level::Warn);
        assert_eq!(parse_level("error"), Level::Error);
        assert_eq!(parse_level("off"), Level::Off);
        assert_eq!(parse_level(""), Level::Off);
        assert_eq!(parse_level("1"), Level::Debug);
        assert_eq!(parse_level("something-else"), Level::Debug);
    }

    #[test]
    fn level_filter_orders_severity() {
        let logger = test_logger(Level::Info, None);
        assert!(logger.enabled(Level::Error));
        assert!(logger.enabled(Level::Warn));
        assert!(logger.enabled(Level::Info));
        assert!(!logger.enabled(Level::Debug));
        assert!(!logger.enabled(Level::Trace));
        let silent = test_logger(Level::Off, None);
        assert!(!silent.enabled(Level::Error));
        assert!(!silent.enabled(Level::Trace));
    }

    #[test]
    fn redaction_never_reveals_input() {
        assert_eq!(redact("super-secret-stream-key"), "[REDACTED]");
        assert_eq!(secret_presence(Some("token")), "present [REDACTED]");
        assert_eq!(secret_presence(Some("")), "absent");
        assert_eq!(secret_presence(None), "absent");
    }

    #[test]
    fn file_output_is_appended_and_flushed_per_line() {
        let path = temp_log_path("append");
        let _ = std::fs::remove_file(&path);
        let logger = test_logger(Level::Trace, Some(path.clone()));

        logger.emit(Level::Info, "stream", "worker started id=1");
        // Read while the logger is still alive: the line must already be on disk.
        let first = std::fs::read_to_string(&path).expect("read after first line");
        assert!(first.contains("INFO"), "missing level: {first}");
        assert!(first.contains(" stream: worker started id=1"), "{first}");
        assert!(first.ends_with('\n'));
        assert!(first.starts_with('['), "missing timestamp: {first}");

        logger.emit(Level::Error, "vaapi", "vaInitialize failed status=1");
        let second = std::fs::read_to_string(&path).expect("read after second line");
        assert_eq!(second.lines().count(), 2, "{second}");
        assert!(second.contains("vaInitialize failed status=1"), "{second}");

        // A fresh logger appends instead of truncating.
        let reopened = test_logger(Level::Trace, Some(path.clone()));
        reopened.emit(Level::Trace, "ui", "present frame=1");
        let third = std::fs::read_to_string(&path).expect("read after reopen");
        assert_eq!(third.lines().count(), 3, "{third}");
        assert!(third
            .lines()
            .nth(2)
            .is_some_and(|line| line.contains(" ui: present frame=1")));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn formatted_line_contains_monotonic_timestamp_and_thread() {
        let logger = test_logger(Level::Trace, None);
        let line = logger.format(Level::Trace, "blood", "probe entry input_len=7 abi=1");
        assert!(line.starts_with('['), "missing timestamp: {line}");
        let close = line.find(']').expect("closing bracket");
        let timestamp = &line[1..close];
        let seconds = timestamp.split('.').next().unwrap_or("");
        assert!(seconds.chars().all(|c| c.is_ascii_digit()), "{line}");
        assert_eq!(timestamp.matches('.').count(), 1, "{line}");
        let rest = line[close + 1..].trim_start();
        assert!(rest.starts_with("TRACE"), "{line}");
        let thread_start = rest.find('[').expect("thread label");
        let thread_end = rest[thread_start..].find(']').expect("thread end");
        assert!(thread_end > 1, "empty thread label: {line}");
        let after_thread = rest[thread_start + thread_end + 1..].trim_start();
        assert_eq!(after_thread, "blood: probe entry input_len=7 abi=1");
    }

    #[test]
    fn panic_report_includes_location_and_message() {
        let payload: &(dyn std::any::Any + Send) = &"index out of bounds";
        let text = panic_report_text(payload, Some("crates/ui/src/native/mod.rs:123:9"));
        assert!(
            text.contains("panic at crates/ui/src/native/mod.rs:123:9"),
            "{text}"
        );
        assert!(text.contains("index out of bounds"), "{text}");
        assert!(text.contains("thread="), "{text}");
        assert!(text.lines().count() > 1, "missing backtrace frames: {text}");
    }
}
