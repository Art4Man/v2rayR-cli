/// First characters of an id, as shown in lists.
pub fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// A stored timestamp in local time.
pub fn local_time(timestamp: Option<i64>, format: &str) -> String {
    timestamp
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map_or("never".to_string(), |t| {
            t.with_timezone(&chrono::Local).format(format).to_string()
        })
}

/// `1d 2h`, `3h 4m`, `5m 6s` or `7s`.
pub fn duration(seconds: i64) -> String {
    let s = seconds.max(0);
    match s {
        86400.. => format!("{}d {}h", s / 86400, s % 86400 / 3600),
        3600.. => format!("{}h {}m", s / 3600, s % 3600 / 60),
        60.. => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}s", s),
    }
}

/// Shortens text to `max` characters, marking the cut with an ellipsis.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut short: String = text.chars().take(max.saturating_sub(1)).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_on_character_boundaries() {
        assert_eq!(truncate("سرور آلمان", 5), "سرور…");
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(short_id("آب"), "آب");
    }

    #[test]
    fn durations_use_the_two_largest_units() {
        assert_eq!(duration(59), "59s");
        assert_eq!(duration(3600), "1h 0m");
        assert_eq!(duration(90061), "1d 1h");
    }
}
