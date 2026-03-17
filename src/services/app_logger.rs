use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::utils::paths;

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

fn write_entry(level: &str, event: &str, msg: &str, extra: Option<&str>) {
    let path = paths::app_log_file();
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) else {
        return;
    };

    let idx = next_index();
    let now = chrono::Local::now();
    let ts = now.format("%Y-%m-%dT%H:%M:%S%.3f%:z");
    let msg_json = serde_json::to_string(msg).unwrap_or_else(|_| format!("\"{}\"", msg));

    let line = if let Some(data) = extra {
        format!("{{\"idx\":{idx},\"ts\":\"{ts}\",\"level\":\"{level}\",\"event\":\"{event}\",\"msg\":{msg_json},\"data\":{data}}}\n")
    } else {
        format!("{{\"idx\":{idx},\"ts\":\"{ts}\",\"level\":\"{level}\",\"event\":\"{event}\",\"msg\":{msg_json}}}\n")
    };

    let _ = file.write_all(line.as_bytes());
}

pub fn info(event: &str, msg: &str) {
    write_entry("info", event, msg, None);
}

pub fn warn(event: &str, msg: &str) {
    write_entry("warn", event, msg, None);
}

pub fn error(event: &str, msg: &str) {
    write_entry("error", event, msg, None);
}

pub fn info_with(event: &str, msg: &str, data: &str) {
    write_entry("info", event, msg, Some(data));
}
