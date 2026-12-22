use super::*;

pub fn parse_singbox_line(line: &str) -> (Option<LogLevel>, String) {
    let line = strip_ansi(line);
    let rest = strip_timestamp(line.as_ref()).unwrap_or(line.as_ref());
    let (level, rest) = strip_level(rest);
    (level, rest.trim_start().to_string())
}

pub(super) fn strip_ansi(line: &str) -> Cow<'_, str> {
    if !line.contains('\x1b') {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(next) = chars.next() {
                    if next == '\x07' {
                        break;
                    }
                    if next == '\x1b' && chars.clone().next() == Some('\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some('(' | ')' | '#' | '%') => {
                chars.next();
            }
            Some(_) | None => {}
        }
    }
    Cow::Owned(out)
}

pub(super) fn strip_timestamp(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let mut tokens = trimmed.split_whitespace();
    let first = tokens.next()?;
    let second = tokens.next();
    let third = tokens.next();

    if is_offset(first) {
        let date = second?;
        let time = third?;
        if is_date(date) && is_time(time) {
            return Some(skip_tokens(trimmed, 3));
        }
    }
    if is_date(first) {
        let time = second?;
        if is_time(time) {
            return Some(skip_tokens(trimmed, 2));
        }
    }
    if first.parse::<jiff::Timestamp>().is_ok() {
        return Some(skip_tokens(trimmed, 1));
    }
    None
}

pub(super) fn skip_tokens(line: &str, count: usize) -> &str {
    let mut rest = line;
    for _ in 0..count {
        rest = rest.trim_start();
        let Some(index) = rest.find(char::is_whitespace) else {
            return "";
        };
        rest = &rest[index..];
    }
    rest
}

pub(super) fn is_offset(value: &str) -> bool {
    value.len() == 5
        && matches!(value.as_bytes()[0], b'+' | b'-')
        && value[1..].bytes().all(|byte| byte.is_ascii_digit())
}

pub(super) fn is_date(value: &str) -> bool {
    value.len() == 10
        && value.as_bytes()[4] == b'-'
        && value.as_bytes()[7] == b'-'
        && value
            .bytes()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

pub(super) fn is_time(value: &str) -> bool {
    value.len() >= 8
        && value.as_bytes()[2] == b':'
        && value.as_bytes()[5] == b':'
        && value
            .bytes()
            .enumerate()
            .all(|(index, byte)| index == 2 || index == 5 || byte == b'.' || byte.is_ascii_digit())
}

pub(super) fn strip_level(line: &str) -> (Option<LogLevel>, &str) {
    let trimmed = line.trim_start();
    let Some(index) = trimmed.find(char::is_whitespace) else {
        return match level_token(trimmed) {
            Some(level) => (Some(level), ""),
            None => (None, trimmed),
        };
    };
    let (token, rest) = trimmed.split_at(index);
    match level_token(token) {
        Some(level) => (Some(level), rest),
        None => (None, trimmed),
    }
}

pub(super) fn level_token(token: &str) -> Option<LogLevel> {
    let token = token.trim_start_matches('[');
    let token = token.split(']').next().unwrap_or(token);
    let token = token.split('[').next().unwrap_or(token);
    let token = token.trim_end_matches(':');
    if token.eq_ignore_ascii_case("TRACE") {
        Some(LogLevel::Trace)
    } else if token.eq_ignore_ascii_case("DEBUG") {
        Some(LogLevel::Debug)
    } else if token.eq_ignore_ascii_case("INFO") {
        Some(LogLevel::Info)
    } else if token.eq_ignore_ascii_case("WARN") || token.eq_ignore_ascii_case("WARNING") {
        Some(LogLevel::Warn)
    } else if token.eq_ignore_ascii_case("ERROR")
        || token.eq_ignore_ascii_case("FATAL")
        || token.eq_ignore_ascii_case("PANIC")
    {
        Some(LogLevel::Error)
    } else {
        None
    }
}
