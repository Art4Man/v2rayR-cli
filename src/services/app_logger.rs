use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::utils::paths;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Logging is off until this is called. A log that grew large is moved aside.
pub fn set_enabled(enabled: bool) {
    let path = paths::app_log_file();
    if enabled && std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    ENABLED.store(enabled, Ordering::Relaxed);
}

static NEXT_IDX: OnceLock<AtomicU64> = OnceLock::new();

fn next_index() -> u64 {
    let counter = NEXT_IDX.get_or_init(|| {
        let existing = paths::app_log_file()
            .exists()
            .then(|| std::fs::read_to_string(paths::app_log_file()).ok())
            .flatten()
            .map(|s| s.lines().count() as u64)
            .unwrap_or(0);
        AtomicU64::new(existing + 1)
    });
    counter.fetch_add(1, Ordering::Relaxed)
}

fn write_entry(level: &str, event: &str, msg: &str) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths::app_log_file())
    else {
        return;
    };
    let entry = serde_json::json!({
        "idx": next_index(),
        "ts": chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
        "level": level,
        "event": event,
        "msg": msg,
    });
    let _ = file.write_all(format!("{}\n", entry).as_bytes());
}

pub fn info(event: &str, msg: &str) {
    write_entry("info", event, msg);
}

pub fn warn(event: &str, msg: &str) {
    write_entry("warn", event, msg);
}

pub fn error(event: &str, msg: &str) {
    write_entry("error", event, msg);
}
