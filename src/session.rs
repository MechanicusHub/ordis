use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

pub const SESSION_ID_LEN: usize = 32;
pub const TURN_HEADER_PREFIX: &str = "<!-- folio turn: ";
pub const TURN_HEADER_SUFFIX: &str = " -->";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }

    fn parse(value: &str) -> Option<Role> {
        match value {
            "user" => Some(Role::User),
            "assistant" => Some(Role::Assistant),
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
    pub id: String,
    pub created: String,
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub meta: SessionMeta,
    pub turns: Vec<Turn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub provider: String,
    pub model: String,
    pub turns: usize,
    pub first_user_message: Option<String>,
    pub modified: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEntry {
    Session(SessionSummary),
    Broken { id: String, modified: SystemTime },
}

impl SessionEntry {
    pub fn modified(&self) -> SystemTime {
        match self {
            SessionEntry::Session(summary) => summary.modified,
            SessionEntry::Broken { modified, .. } => *modified,
        }
    }

    pub fn id(&self) -> &str {
        match self {
            SessionEntry::Session(summary) => &summary.id,
            SessionEntry::Broken { id, .. } => id,
        }
    }
}

pub fn format_minute(timestamp: SystemTime) -> String {
    let value = OffsetDateTime::from(timestamp);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute()
    )
}

#[derive(Debug)]
pub enum SessionError {
    Io(std::io::Error),
    Parse(String),
    Exists(String),
    Clock(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Io(error) => write!(f, "session file io error: {}", error),
            SessionError::Parse(message) => write!(f, "invalid session file: {}", message),
            SessionError::Exists(id) => write!(f, "session file already exists: {}", id),
            SessionError::Clock(message) => write!(f, "cannot format timestamp: {}", message),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<std::io::Error> for SessionError {
    fn from(error: std::io::Error) -> SessionError {
        SessionError::Io(error)
    }
}

pub fn is_valid_id(id: &str) -> bool {
    id.len() == SESSION_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn new_session_id() -> Result<String, SessionError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| SessionError::Clock(format!("cannot read random bytes: {}", error)))?;
    let mut id = String::with_capacity(SESSION_ID_LEN);
    for byte in bytes {
        id.push_str(&format!("{:02x}", byte));
    }
    Ok(id)
}

pub fn now_timestamp() -> Result<String, SessionError> {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(|error| SessionError::Clock(error.to_string()))
}

pub fn parse_session(id: &str, text: &str) -> Result<Session, SessionError> {
    if !is_valid_id(id) {
        return Err(SessionError::Parse(format!("invalid session id: {}", id)));
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut meta_session: Option<String> = None;
    let mut meta_created: Option<String> = None;
    let mut meta_provider: Option<String> = None;
    let mut meta_model: Option<String> = None;
    let mut turns: Vec<Turn> = Vec::new();
    let mut index = 0;

    while index < lines.len() {
        let line = strip_cr(lines[index]);
        if let Some(role) = parse_turn_header(line) {
            index += 1;
            while index < lines.len() && strip_cr(lines[index]).is_empty() {
                index += 1;
            }
            if index >= lines.len() {
                return Err(SessionError::Parse(format!(
                    "turn header at line {} has no content block",
                    index
                )));
            }
            let fence_line = strip_cr(lines[index]);
            if !is_fence(fence_line) {
                return Err(SessionError::Parse(format!(
                    "expected a backtick fence after a turn header, got {:?}",
                    fence_line
                )));
            }
            let fence = fence_line.to_string();
            index += 1;
            let start = index;
            while index < lines.len() && strip_cr(lines[index]) != fence {
                index += 1;
            }
            if index >= lines.len() {
                return Err(SessionError::Parse(
                    "unterminated content fence".to_string(),
                ));
            }
            let content = lines[start..index].join("\n");
            turns.push(Turn { role, content });
            index += 1;
            continue;
        }

        if turns.is_empty() {
            if let Some((key, value)) = parse_meta_line(line) {
                match key {
                    "session" => meta_session = Some(value.to_string()),
                    "created" => meta_created = Some(value.to_string()),
                    "provider" => meta_provider = Some(value.to_string()),
                    "model" => meta_model = Some(value.to_string()),
                    _ => {}
                }
            }
        }
        index += 1;
    }

    let session_id = meta_session
        .ok_or_else(|| SessionError::Parse("missing session line in file header".to_string()))?;
    if session_id != id {
        return Err(SessionError::Parse(format!(
            "file header session {} does not match requested session {}",
            session_id, id
        )));
    }
    let created = meta_created
        .ok_or_else(|| SessionError::Parse("missing created line in file header".to_string()))?;
    let provider = meta_provider
        .ok_or_else(|| SessionError::Parse("missing provider line in file header".to_string()))?;
    let model = meta_model
        .ok_or_else(|| SessionError::Parse("missing model line in file header".to_string()))?;

    Ok(Session {
        meta: SessionMeta {
            id: session_id,
            created,
            provider,
            model,
        },
        turns,
    })
}

pub fn serialize_session(session: &Session) -> String {
    let mut out = String::new();
    out.push_str("# folio-chat session\n\n");
    out.push_str(&format!("- session: {}\n", session.meta.id));
    out.push_str(&format!("- created: {}\n", session.meta.created));
    out.push_str(&format!("- provider: {}\n", session.meta.provider));
    out.push_str(&format!("- model: {}\n\n", session.meta.model));
    for turn in &session.turns {
        out.push_str(TURN_HEADER_PREFIX);
        out.push_str(turn.role.as_str());
        out.push_str(TURN_HEADER_SUFFIX);
        out.push('\n');
        let fence = "`".repeat(fence_length(&turn.content));
        out.push_str(&fence);
        out.push('\n');
        out.push_str(&turn.content);
        out.push('\n');
        out.push_str(&fence);
        out.push('\n');
    }
    out
}

fn strip_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

fn parse_turn_header(line: &str) -> Option<Role> {
    let inner = line.strip_prefix(TURN_HEADER_PREFIX)?;
    let inner = inner.strip_suffix(TURN_HEADER_SUFFIX)?;
    Role::parse(inner)
}

fn is_fence(line: &str) -> bool {
    line.len() >= 3 && line.bytes().all(|byte| byte == b'`')
}

fn fence_length(content: &str) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for character in content.chars() {
        if character == '`' {
            current += 1;
            if current > longest {
                longest = current;
            }
        } else {
            current = 0;
        }
    }
    longest + 3
}

fn parse_meta_line(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("- ")?;
    let (key, value) = rest.split_once(": ")?;
    Some((key, value))
}

pub struct Store {
    dir: PathBuf,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        Store {
            dir,
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn ensure_dir(&self) -> Result<(), SessionError> {
        fs::create_dir_all(&self.dir)?;
        Ok(())
    }

    pub fn path_for(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{}.md", id))
    }

    pub fn lock_for(&self, id: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub fn create(&self, id: &str, provider: &str, model: &str) -> Result<Session, SessionError> {
        if !is_valid_id(id) {
            return Err(SessionError::Parse(format!("invalid session id: {}", id)));
        }
        if self.path_for(id).exists() {
            return Err(SessionError::Exists(id.to_string()));
        }
        let session = Session {
            meta: SessionMeta {
                id: id.to_string(),
                created: now_timestamp()?,
                provider: provider.to_string(),
                model: model.to_string(),
            },
            turns: Vec::new(),
        };
        self.save(&session)?;
        Ok(session)
    }

    pub fn load(&self, id: &str) -> Result<Option<Session>, SessionError> {
        if !is_valid_id(id) {
            return Err(SessionError::Parse(format!("invalid session id: {}", id)));
        }
        let bytes = match fs::read(self.path_for(id)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(SessionError::Io(error)),
        };
        let text = String::from_utf8(bytes)
            .map_err(|error| SessionError::Parse(format!("file is not valid UTF-8: {}", error)))?;
        parse_session(id, &text).map(Some)
    }

    pub fn save(&self, session: &Session) -> Result<(), SessionError> {
        if !is_valid_id(&session.meta.id) {
            return Err(SessionError::Parse(format!(
                "invalid session id: {}",
                session.meta.id
            )));
        }
        let path = self.path_for(&session.meta.id);
        let temporary = self.dir.join(format!("{}.md.tmp", session.meta.id));
        let text = serialize_session(session);
        {
            let mut file = File::create(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temporary, &path)?;
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<bool, SessionError> {
        if !is_valid_id(id) {
            return Err(SessionError::Parse(format!("invalid session id: {}", id)));
        }
        let temporary = self.dir.join(format!("{}.md.tmp", id));
        match fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(SessionError::Io(error)),
        }
        match fs::remove_file(self.path_for(id)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(SessionError::Io(error)),
        }
        File::open(&self.dir)?.sync_all()?;
        Ok(true)
    }

    pub fn list(&self) -> Result<Vec<SessionEntry>, SessionError> {
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(id) = file_name.strip_suffix(".md") else {
                continue;
            };
            if !is_valid_id(id) {
                continue;
            }
            let modified = item.metadata()?.modified()?;
            let session = fs::read(&path)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .and_then(|text| parse_session(id, &text).ok());
            match session {
                Some(session) => entries.push(SessionEntry::Session(SessionSummary {
                    id: session.meta.id.clone(),
                    provider: session.meta.provider.clone(),
                    model: session.meta.model.clone(),
                    turns: session.turns.len(),
                    first_user_message: session
                        .turns
                        .iter()
                        .find(|turn| turn.role == Role::User)
                        .map(|turn| turn.content.clone()),
                    modified,
                })),
                None => entries.push(SessionEntry::Broken {
                    id: id.to_string(),
                    modified,
                }),
            }
        }
        entries.sort_by(|left, right| {
            right
                .modified()
                .cmp(&left.modified())
                .then_with(|| left.id().cmp(right.id()))
        });
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_session(turns: Vec<Turn>) -> Session {
        Session {
            meta: SessionMeta {
                id: "0123456789abcdef0123456789abcdef".to_string(),
                created: "2026-11-24T10:00:00Z".to_string(),
                provider: "deepseek".to_string(),
                model: "deepseek-chat".to_string(),
            },
            turns,
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let id = new_session_id().expect("random id");
        let dir = std::env::temp_dir().join(format!("folio-chat-{}-{}", tag, &id[..8]));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn validates_session_ids() {
        assert!(is_valid_id("0123456789abcdef0123456789abcdef"));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("0123456789abcdef0123456789abcde"));
        assert!(!is_valid_id("0123456789abcdef0123456789abcdef0"));
        assert!(!is_valid_id("0123456789ABCDEF0123456789abcdef"));
        assert!(!is_valid_id("../0123456789abcdef0123456789ab"));
        assert!(!is_valid_id("0123456789abcdef0123456789abcde%"));
    }

    #[test]
    fn groups_random_into_32_hex_chars() {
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
            "<!-- folio turn: user -->".to_string(),
            "line one\r\nline two\r\n".to_string(),
            "\n\nleading and trailing blanks\n\n".to_string(),
            "中文内容, 包含标点.".to_string(),
            "```````````".to_string(),
            "ends with backticks ```".to_string(),
            String::new(),
        ];
        let turns = contents
            .iter()
            .enumerate()
            .map(|(index, content)| Turn {
                role: if index % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                },
                content: content.clone(),
            })
            .collect::<Vec<_>>();
        let session = sample_session(turns.clone());
        let text = serialize_session(&session);
        let parsed = parse_session(&session.meta.id, &text).expect("parse round trip");
        assert_eq!(parsed.meta, session.meta);
        assert_eq!(parsed.turns, turns);
    }

    #[test]
    fn keeps_content_with_short_fences() {
        let session = sample_session(vec![Turn {
            role: Role::User,
            content: "```".to_string(),
        }]);
        let text = serialize_session(&session);
        assert!(text.contains("``````\n```\n``````"));
        let parsed = parse_session(&session.meta.id, &text).expect("parse");
        assert_eq!(parsed.turns[0].content, "```");
    }

    #[test]
    fn stores_and_loads_through_atomic_write() {
        let dir = temp_dir("store");
        let store = Store::new(dir.clone());
        let session = store
            .create(
                "0123456789abcdef0123456789abcdef",
                "deepseek",
                "deepseek-chat",
            )
            .expect("create");
        assert_eq!(session.turns.len(), 0);
        assert!(session.meta.created.ends_with('Z'));
        assert!(session.meta.created.contains('T'));

        let mut updated = session.clone();
        updated.turns.push(Turn {
            role: Role::User,
            content: "hello".to_string(),
        });
        store.save(&updated).expect("save");

        let loaded = store
            .load(&updated.meta.id)
            .expect("load")
            .expect("session exists");
        assert_eq!(loaded, updated);
        assert!(!dir.join(format!("{}.md.tmp", updated.meta.id)).exists());
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn lists_sessions_newest_first_with_broken_entries() {
        let dir = temp_dir("list");
        let store = Store::new(dir.clone());
        let first_id = "11111111111111111111111111111111";
        let second_id = "22222222222222222222222222222222";
        store.create(first_id, "deepseek", "m1").expect("first");
        std::thread::sleep(std::time::Duration::from_millis(20));
        store.create(second_id, "openrouter", "m2").expect("second");

        let mut session = store.load(second_id).expect("load").expect("exists");
        session.turns.push(Turn {
            role: Role::User,
            content: "hello".to_string(),
        });
        store.save(&session).expect("save");

        let entries = store.list().expect("list");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id(), second_id);
        assert_eq!(entries[1].id(), first_id);
        match &entries[0] {
            SessionEntry::Session(summary) => {
                assert_eq!(summary.turns, 1);
                assert_eq!(summary.first_user_message.as_deref(), Some("hello"));
            }
            SessionEntry::Broken { .. } => panic!("expected a readable session"),
        }

        let broken_id = "33333333333333333333333333333333";
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(store.path_for(broken_id), "broken").expect("broken file");
        fs::write(dir.join("notes.txt"), "ignored").expect("unrelated file");

        let entries = store.list().expect("list");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].id(), broken_id);
        assert!(matches!(entries[0], SessionEntry::Broken { .. }));
        assert!(!format_minute(SystemTime::now()).is_empty());
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn deletes_sessions_and_stale_temporary_files() {
        let dir = temp_dir("delete");
        let store = Store::new(dir.clone());
        let id = "44444444444444444444444444444444";
        store.create(id, "deepseek", "model").expect("create");
        fs::write(dir.join(format!("{}.md.tmp", id)), "leftover").expect("temporary file");

        assert!(store.delete(id).expect("delete"));
        assert!(!store.path_for(id).exists());
        assert!(!dir.join(format!("{}.md.tmp", id)).exists());
        assert!(store.load(id).expect("load").is_none());
        assert!(!store.delete(id).expect("delete missing"));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn missing_session_returns_none() {
        let dir = temp_dir("missing");
        let store = Store::new(dir.clone());
        assert!(store
            .load("0123456789abcdef0123456789abcdef")
            .expect("load")
            .is_none());
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn rejects_broken_files() {
        let dir = temp_dir("broken");
        let store = Store::new(dir.clone());
        let id = "0123456789abcdef0123456789abcdef";
        fs::write(store.path_for(id), "# folio-chat session\n").expect("write");
        let error = store.load(id).expect_err("broken file");
        assert!(error.to_string().contains("missing"));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn rejects_session_metadata_mismatch() {
        let session = sample_session(Vec::new());
        let text = serialize_session(&session).replace(
            "0123456789abcdef0123456789abcdef",
            "fedcba9876543210fedcba9876543210",
        );
        let error = parse_session(&session.meta.id, &text).expect_err("mismatch");
        assert!(error.to_string().contains("does not match"));
    }

    #[test]
    fn ignores_unknown_header_lines() {
        let session = sample_session(Vec::new());
        let text = serialize_session(&session).replace(
            "- model: deepseek-chat\n",
            "- model: deepseek-chat\n- extra: value\n",
        );
        let parsed = parse_session(&session.meta.id, &text).expect("parse");
        assert_eq!(parsed.meta.model, "deepseek-chat");
    }

    #[test]
    fn keeps_content_bytes_in_crlf_files() {
        let session = sample_session(vec![Turn {
            role: Role::Assistant,
            content: "answer".to_string(),
        }]);
        let text = serialize_session(&session).replace('\n', "\r\n");
        let parsed = parse_session(&session.meta.id, &text).expect("crlf parse");
        assert_eq!(parsed.turns[0].content, "answer\r");
    }
}
