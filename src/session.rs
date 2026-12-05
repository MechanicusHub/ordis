use std::fmt;

use chrono::{SecondsFormat, Utc};

pub const SESSION_ID_LEN: usize = 32;
pub const USER_MARKER: &str = "❯";
pub const ORDIS_MARKER: &str = "❮";
pub const SUMMARY_LIMIT: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn marker(self) -> &'static str {
        match self {
            Role::User => USER_MARKER,
            Role::Assistant => ORDIS_MARKER,
        }
    }

    fn from_marker(line: &str) -> Option<Role> {
        match line {
            USER_MARKER => Some(Role::User),
            ORDIS_MARKER => Some(Role::Assistant),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub role: Role,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMeta {
    pub created: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub meta: SessionMeta,
    pub turns: Vec<Turn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionError {
    message: String,
}

impl SessionError {
    fn new(message: impl Into<String>) -> SessionError {
        SessionError {
            message: message.into(),
        }
    }
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SessionError {}

pub fn is_valid_id(id: &str) -> bool {
    id.len() == SESSION_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn new_session_id() -> Result<String, SessionError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| SessionError::new(format!("cannot read random bytes: {}", error)))?;
    let mut id = String::with_capacity(SESSION_ID_LEN);
    for byte in bytes {
        id.push_str(&format!("{:02x}", byte));
    }
    Ok(id)
}

pub fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Collapse whitespace and truncate to a single-line summary.
pub fn summarize(text: &str) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = normalized.chars();
    let mut summary: String = chars.by_ref().take(SUMMARY_LIMIT).collect();
    if chars.next().is_some() {
        summary.push_str("...");
    }
    summary
}

fn strip_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

fn escape_line(line: &str) -> String {
    if line.starts_with('\\') || Role::from_marker(line).is_some() {
        let mut escaped = String::with_capacity(line.len() + 1);
        escaped.push('\\');
        escaped.push_str(line);
        escaped
    } else {
        line.to_string()
    }
}

fn unescape_line(line: &str) -> &str {
    line.strip_prefix('\\').unwrap_or(line)
}

fn sanitize_header(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character == '\n' || character == '\r' {
                ' '
            } else {
                character
            }
        })
        .collect()
}

pub fn serialize(session: &Session) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "created: {}",
        sanitize_header(&session.meta.created)
    ));
    lines.push(format!(
        "summary: {}",
        sanitize_header(&session.meta.summary)
    ));
    lines.push(String::new());
    for turn in &session.turns {
        lines.push(turn.role.marker().to_string());
        for line in turn.content.split('\n') {
            lines.push(escape_line(line));
        }
    }
    lines.join("\n")
}

struct HeaderScan {
    meta: SessionMeta,
    next: usize,
}

fn scan_header(lines: &[&str]) -> Result<HeaderScan, SessionError> {
    let mut created: Option<String> = None;
    let mut summary: Option<String> = None;
    let mut index = 0;
    while index < lines.len() {
        let line = strip_cr(lines[index]);
        if Role::from_marker(line).is_some() {
            break;
        }
        if line.is_empty() {
            index += 1;
            continue;
        }
        if let Some((key, value)) = parse_meta_line(line) {
            match key {
                "created" => created = Some(value.to_string()),
                "summary" => summary = Some(value.to_string()),
                _ => {}
            }
        }
        index += 1;
    }
    let created = created.ok_or_else(|| SessionError::new("missing created header"))?;
    Ok(HeaderScan {
        meta: SessionMeta {
            created,
            summary: summary.unwrap_or_default(),
        },
        next: index,
    })
}

fn parse_meta_line(line: &str) -> Option<(&str, &str)> {
    line.split_once(": ")
}

pub fn parse_header(text: &str) -> Result<SessionMeta, SessionError> {
    let lines: Vec<&str> = text.split('\n').collect();
    Ok(scan_header(&lines)?.meta)
}

pub fn parse(text: &str) -> Result<Session, SessionError> {
    let lines: Vec<&str> = text.split('\n').collect();
    let scan = scan_header(&lines)?;
    let mut turns = Vec::new();
    let mut index = scan.next;
    while index < lines.len() {
        let line = strip_cr(lines[index]);
        let role = Role::from_marker(line).ok_or_else(|| {
            SessionError::new(format!(
                "unexpected content outside a turn at line {}",
                index + 1
            ))
        })?;
        index += 1;
        let start = index;
        while index < lines.len() && Role::from_marker(strip_cr(lines[index])).is_none() {
            index += 1;
        }
        let content = lines[start..index]
            .iter()
            .map(|line| unescape_line(line))
            .collect::<Vec<_>>()
            .join("\n");
        turns.push(Turn { role, content });
    }
    Ok(Session {
        meta: scan.meta,
        turns,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(turns: Vec<Turn>) -> Session {
        Session {
            meta: SessionMeta {
                created: "2026-12-05T10:00:00Z".to_string(),
                summary: "hello".to_string(),
            },
            turns,
        }
    }

    fn turn(role: Role, content: &str) -> Turn {
        Turn {
            role,
            content: content.to_string(),
        }
    }

    #[test]
    fn validates_session_ids() {
        assert!(is_valid_id("0123456789abcdef0123456789abcdef"));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("0123456789abcdef0123456789abcde"));
        assert!(!is_valid_id("0123456789ABCDEF0123456789abcdef"));
        assert!(!is_valid_id("../0123456789abcdef0123456789ab"));
    }

    #[test]
    fn generates_unique_hex_ids() {
        let id = new_session_id().expect("random id");
        assert_eq!(id.len(), SESSION_ID_LEN);
        assert!(is_valid_id(&id));
        assert_ne!(id, new_session_id().expect("random id"));
    }

    #[test]
    fn round_trips_adversarial_content() {
        let contents = vec![
            "plain question".to_string(),
            "```\ncode fence inside\n```".to_string(),
            "❯".to_string(),
            "❮".to_string(),
            "\\❯".to_string(),
            "\\backslash start".to_string(),
            "line one\r\nline two\r\n".to_string(),
            "\n\nleading and trailing blanks\n\n".to_string(),
            "中文内容, 包含标点.".to_string(),
            String::new(),
        ];
        for (index, content) in contents.into_iter().enumerate() {
            let role = if index % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            let session = sample(vec![turn(role, &content)]);
            let text = serialize(&session);
            let parsed = parse(&text).expect("round trip");
            assert_eq!(parsed.meta, session.meta);
            assert_eq!(parsed.turns.len(), 1);
            assert_eq!(parsed.turns[0].content, content);
        }
    }

    #[test]
    fn round_trips_multiple_turns() {
        let session = sample(vec![
            turn(Role::User, "first"),
            turn(Role::Assistant, "second\nwith newline"),
            turn(Role::User, ""),
            turn(Role::Assistant, "last"),
        ]);
        let parsed = parse(&serialize(&session)).expect("round trip");
        assert_eq!(parsed, session);
    }

    #[test]
    fn parses_header_only() {
        let session = sample(Vec::new());
        let meta = parse_header(&serialize(&session)).expect("header");
        assert_eq!(meta, session.meta);
    }

    #[test]
    fn rejects_missing_header() {
        let error = parse("❯\nhello").expect_err("missing header");
        assert!(error.to_string().contains("created"));
    }

    #[test]
    fn summarizes_on_character_boundaries() {
        let text = "答案".repeat(100);
        let summary = summarize(&text);
        assert_eq!(summary.chars().count(), SUMMARY_LIMIT + 3);
        assert!(summary.ends_with("..."));
    }

    #[test]
    fn summarizes_multiline_input() {
        assert_eq!(summarize("  a\n\nb\t c  "), "a b c");
    }
}
