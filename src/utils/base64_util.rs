use base64::{engine::general_purpose, Engine};

/// Decode base64 string, trying standard then URL-safe, with/without padding.
pub fn decode_flexible(input: &str) -> Option<String> {
    // Subscriptions are often wrapped at 76 columns
    let compact: String = input.split_whitespace().collect();
    let trimmed = compact.as_str();

    // Try standard base64 with padding
    if let Ok(bytes) = general_purpose::STANDARD.decode(trimmed) {
        if let Ok(s) = String::from_utf8(bytes) {
            return Some(s);
        }
    }

    // Try standard base64 without padding
    if let Ok(bytes) = general_purpose::STANDARD_NO_PAD.decode(trimmed) {
        if let Ok(s) = String::from_utf8(bytes) {
            return Some(s);
        }
    }

    // Try URL-safe base64 with padding
    if let Ok(bytes) = general_purpose::URL_SAFE.decode(trimmed) {
        if let Ok(s) = String::from_utf8(bytes) {
            return Some(s);
        }
    }

    // Try URL-safe base64 without padding
    if let Ok(bytes) = general_purpose::URL_SAFE_NO_PAD.decode(trimmed) {
        if let Ok(s) = String::from_utf8(bytes) {
            return Some(s);
        }
    }

    None
}

/// Encode string to standard base64 (no padding).
pub fn encode(input: &str) -> String {
    general_purpose::STANDARD_NO_PAD.encode(input.as_bytes())
}

/// Encode string to URL-safe base64 (no padding).
pub fn encode_url_safe(input: &str) -> String {
    general_purpose::URL_SAFE_NO_PAD.encode(input.as_bytes())
}
