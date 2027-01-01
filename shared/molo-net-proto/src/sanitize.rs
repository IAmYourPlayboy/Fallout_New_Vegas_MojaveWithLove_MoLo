use unicode_general_category::{get_general_category, GeneralCategory};

use crate::{
    ProtoError, MAX_CALLSIGN_BYTES, MAX_CALLSIGN_CHARS, MAX_CHAT_BODY_BYTES, MAX_CHAT_BODY_CHARS,
    MAX_LOCATION_BYTES, MAX_LOCATION_CHARS, MAX_MOTD_BYTES, MAX_MOTD_CHARS, MIN_CALLSIGN_CHARS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SanitizeKind {
    Callsign,
    Location,
    ChatBody,
    Motd,
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

fn is_zero_width(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200D}' | '\u{FEFF}')
}

fn is_combining_mark(c: char) -> bool {
    matches!(
        get_general_category(c),
        GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark
    )
}

fn is_url_delimiter(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            ',' | ';' | ')' | '(' | ']' | '[' | '>' | '<' | '"' | '\''
        )
}

fn match_url_prefix(lower_rest: &str) -> Option<usize> {
    const PATTERNS: [&str; 5] = ["https://", "http://", "www.", "t.me/", "discord.gg/"];
    for pat in PATTERNS {
        if lower_rest.starts_with(pat) {
            return Some(pat.len());
        }
    }
    None
}

fn scan_urls_and_strip(text: &str) -> (usize, String) {
    let lower_ascii: String = text.chars().map(|c| c.to_ascii_lowercase()).collect();
    let mut count = 0usize;
    let mut stripped = String::with_capacity(text.len());
    let mut i = 0usize;

    while i < text.len() {
        let rest_lower = &lower_ascii[i..];
        if let Some(mut pat_len) = match_url_prefix(rest_lower) {
            count += 1;
            // Treat "https://www.example.com" as 1 URL, not 2
            if (rest_lower.starts_with("https://") || rest_lower.starts_with("http://"))
                && rest_lower[pat_len..].starts_with("www.")
            {
                pat_len += 4;
            }
            let mut j = i + pat_len;
            while j < text.len() {
                let tail_lower = &lower_ascii[j..];
                if tail_lower.starts_with("https://")
                    || tail_lower.starts_with("http://")
                    || tail_lower.starts_with("t.me/")
                    || tail_lower.starts_with("discord.gg/")
                {
                    break;
                }
                let Some(ch) = text[j..].chars().next() else {
                    break;
                };
                if is_url_delimiter(ch) {
                    break;
                }
                j += ch.len_utf8();
            }
            i = j;
        } else if let Some(ch) = text[i..].chars().next() {
            stripped.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    (count, stripped)
}

pub fn sanitize_text(kind: SanitizeKind, raw: &str) -> Result<String, ProtoError> {
    let (min_chars, max_chars, max_bytes, max_urls, allow_newlines) = match kind {
        SanitizeKind::Callsign => (
            MIN_CALLSIGN_CHARS,
            MAX_CALLSIGN_CHARS,
            MAX_CALLSIGN_BYTES,
            0usize,
            false,
        ),
        SanitizeKind::Location => (
            1usize,
            MAX_LOCATION_CHARS,
            MAX_LOCATION_BYTES,
            0usize,
            false,
        ),
        SanitizeKind::ChatBody => (
            1usize,
            MAX_CHAT_BODY_CHARS,
            MAX_CHAT_BODY_BYTES,
            1usize,
            true,
        ),
        SanitizeKind::Motd => (0usize, MAX_MOTD_CHARS, MAX_MOTD_BYTES, 1usize, true),
    };

    let mut cleaned = String::with_capacity(raw.len().min(max_bytes));
    let mut combining_run = 0usize;
    let mut prev_was_cr = false;

    for c in raw.chars() {
        if is_bidi_control(c) {
            return Err(ProtoError::Sanitize("bidi override character forbidden"));
        }
        if is_zero_width(c) {
            continue;
        }
        if c == '\r' {
            if !allow_newlines {
                return Err(ProtoError::Sanitize("control character forbidden"));
            }
            cleaned.push('\n');
            prev_was_cr = true;
            combining_run = 0;
            continue;
        }
        if c == '\n' {
            if !allow_newlines {
                return Err(ProtoError::Sanitize("control character forbidden"));
            }
            if prev_was_cr {
                prev_was_cr = false;
                continue;
            }
            cleaned.push('\n');
            combining_run = 0;
            continue;
        }
        prev_was_cr = false;

        if c.is_control() {
            return Err(ProtoError::Sanitize("control character forbidden"));
        }
        if is_combining_mark(c) {
            combining_run += 1;
            if combining_run > 2 {
                return Err(ProtoError::Sanitize("excessive combining marks"));
            }
        } else {
            combining_run = 0;
        }
        cleaned.push(c);
    }

    let trimmed = cleaned.trim();
    let char_count = trimmed.chars().count();
    if char_count < min_chars {
        return Err(ProtoError::Sanitize("text is too short or empty"));
    }
    if char_count > max_chars {
        return Err(ProtoError::Sanitize("text exceeds max character limit"));
    }
    if trimmed.len() > max_bytes {
        return Err(ProtoError::Sanitize("text exceeds max UTF-8 byte limit"));
    }

    let (url_count, stripped) = scan_urls_and_strip(trimmed);
    if url_count > max_urls {
        return Err(ProtoError::Sanitize("URL count exceeds allowed limit"));
    }
    if matches!(kind, SanitizeKind::ChatBody) && url_count > 0 && stripped.trim().is_empty() {
        return Err(ProtoError::Sanitize(
            "chat body must contain text beyond a bare URL",
        ));
    }

    Ok(trimmed.to_string())
}

pub fn sanitize_optional_location(raw: &str) -> Result<String, ProtoError> {
    if raw.trim().is_empty() {
        // Still reject explicit bidi/control characters even in whitespace-only payloads
        for c in raw.chars() {
            if is_bidi_control(c) || (c.is_control() && !c.is_whitespace()) {
                return Err(ProtoError::Sanitize("forbidden character in location"));
            }
        }
        return Ok(String::new());
    }
    sanitize_text(SanitizeKind::Location, raw)
}

pub fn validate_callsign(raw: &str) -> Result<String, ProtoError> {
    sanitize_text(SanitizeKind::Callsign, raw)
}

pub fn normalize_for_dedup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for c in raw.chars() {
        if is_zero_width(c) || is_bidi_control(c) || c.is_control() {
            continue;
        }
        if c.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if c.is_alphanumeric() || c == '+' {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}
