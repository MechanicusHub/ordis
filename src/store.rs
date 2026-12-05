use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Utc};

use crate::session::{
    is_valid_id, new_session_id, now_timestamp, parse, parse_header, serialize, summarize, Session,
    SessionMeta,
};

#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Parse(String),
    InvalidId(String),
    NotFound(String),
    Ambiguous(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(error) => write!(f, "session file io error: {}", error),
            StoreError::Parse(message) => write!(f, "invalid session file: {}", message),
            StoreError::InvalidId(id) => write!(f, "invalid session id: {}", id),
            StoreError::NotFound(selector) => write!(f, "session not found: {}", selector),
            StoreError::Ambiguous(selector) => {
                write!(f, "ambiguous session selector: {}", selector)
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> StoreError {
        StoreError::Io(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub created: Option<DateTime<Utc>>,
    pub summary: String,
    pub broken: bool,
    modified: SystemTime,
}

impl Entry {
    pub fn effective_time(&self) -> DateTime<Utc> {
        self.created
            .unwrap_or_else(|| DateTime::<Utc>::from(self.modified))
    }
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        Store { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn ensure_dir(&self) -> Result<(), StoreError> {
        fs::create_dir_all(&self.dir)?;
        Ok(())
    }

    pub fn path_for(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    pub fn load(&self, id: &str) -> Result<Option<Session>, StoreError> {
        if !is_valid_id(id) {
            return Err(StoreError::InvalidId(id.to_string()));
        }
        let bytes = match fs::read(self.path_for(id)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(StoreError::Io(error)),
        };
        let text = String::from_utf8(bytes)
            .map_err(|error| StoreError::Parse(format!("file is not valid UTF-8: {}", error)))?;
        parse(&text)
            .map(Some)
            .map_err(|error| StoreError::Parse(error.to_string()))
    }

    pub fn save(&self, id: &str, session: &Session) -> Result<(), StoreError> {
        if !is_valid_id(id) {
            return Err(StoreError::InvalidId(id.to_string()));
        }
        let path = self.path_for(id);
        let temporary = self.dir.join(format!("{}.tmp", id));
        let text = serialize(session);
        {
            let mut file = File::create(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temporary, &path)?;
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<bool, StoreError> {
        if !is_valid_id(id) {
            return Err(StoreError::InvalidId(id.to_string()));
        }
        let temporary = self.dir.join(format!("{}.tmp", id));
        match fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(StoreError::Io(error)),
        }
        match fs::remove_file(self.path_for(id)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(StoreError::Io(error)),
        }
        File::open(&self.dir)?.sync_all()?;
        Ok(true)
    }

    pub fn list(&self) -> Result<Vec<Entry>, StoreError> {
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !is_valid_id(id) {
                continue;
            }
            let modified = item.metadata()?.modified()?;
            let parsed = fs::read(&path)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .map(|text| parse_header(&text));
            match parsed {
                Some(Ok(meta)) => {
                    let created = DateTime::parse_from_rfc3339(&meta.created)
                        .ok()
                        .map(|value| value.with_timezone(&Utc));
                    entries.push(Entry {
                        id: id.to_string(),
                        created,
                        summary: meta.summary,
                        broken: false,
                        modified,
                    });
                }
                _ => entries.push(Entry {
                    id: id.to_string(),
                    created: None,
                    summary: String::new(),
                    broken: true,
                    modified,
                }),
            }
        }
        entries.sort_by(|left, right| {
            left.effective_time()
                .cmp(&right.effective_time())
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(entries)
    }

    /// Resolve a 1-based index or a unique id prefix into a concrete session id.
    pub fn resolve(&self, selector: &str) -> Result<String, StoreError> {
        let entries = self.list()?;
        if selector.chars().all(|character| character.is_ascii_digit()) {
            if let Ok(index) = selector.parse::<usize>() {
                if index == 0 || index > entries.len() {
                    return Err(StoreError::NotFound(selector.to_string()));
                }
                return Ok(entries[index - 1].id.clone());
            }
        }
        let matches = entries
            .iter()
            .filter(|entry| entry.id.starts_with(selector))
            .collect::<Vec<_>>();
        match matches.len() {
            0 => Err(StoreError::NotFound(selector.to_string())),
            1 => Ok(matches[0].id.clone()),
            _ => Err(StoreError::Ambiguous(selector.to_string())),
        }
    }

    pub fn create(&self, summary: &str) -> Result<(String, Session), StoreError> {
        let id = new_session_id().map_err(|error| StoreError::Parse(error.to_string()))?;
        let session = Session {
            meta: SessionMeta {
                created: now_timestamp(),
                summary: summarize(summary),
            },
            turns: Vec::new(),
        };
        Ok((id, session))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{new_session_id, Role, Turn};

    fn temp_dir(tag: &str) -> PathBuf {
        let id = new_session_id().expect("random id");
        let dir = std::env::temp_dir().join(format!("ordis-store-{}-{}", tag, &id[..8]));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn save_session(store: &Store, id: &str, created: &str, summary: &str, message: &str) {
        let session = Session {
            meta: SessionMeta {
                created: created.to_string(),
                summary: summary.to_string(),
            },
            turns: vec![
                Turn {
                    role: Role::User,
                    content: message.to_string(),
                },
                Turn {
                    role: Role::Assistant,
                    content: "answer".to_string(),
                },
            ],
        };
        store.save(id, &session).expect("save");
    }

    #[test]
    fn stores_and_loads_atomically() {
        let dir = temp_dir("save");
        let store = Store::new(dir.clone());
        let id = "0123456789abcdef0123456789abcdef";
        save_session(&store, id, "2026-12-05T10:00:00Z", "hello", "hello");
        let loaded = store.load(id).expect("load").expect("exists");
        assert_eq!(loaded.turns.len(), 2);
        assert!(!dir.join(format!("{}.tmp", id)).exists());
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn lists_oldest_first_and_skips_foreign_files() {
        let dir = temp_dir("list");
        let store = Store::new(dir.clone());
        save_session(
            &store,
            "11111111111111111111111111111111",
            "2026-12-05T10:00:00Z",
            "older",
            "older",
        );
        save_session(
            &store,
            "22222222222222222222222222222222",
            "2026-12-06T10:00:00Z",
            "newer",
            "newer",
        );
        fs::write(dir.join("notes.txt"), "ignored").expect("foreign file");

        let entries = store.list().expect("list");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].summary, "older");
        assert_eq!(entries[1].summary, "newer");
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn marks_broken_files() {
        let dir = temp_dir("broken");
        let store = Store::new(dir.clone());
        let id = "0123456789abcdef0123456789abcdef";
        fs::write(store.path_for(id), "not a session").expect("broken file");
        let entries = store.list().expect("list");
        assert_eq!(entries.len(), 1);
        assert!(entries[0].broken);
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn resolves_index_and_prefix() {
        let dir = temp_dir("resolve");
        let store = Store::new(dir.clone());
        let first = "11111111111111111111111111111111";
        let second = "abcdef0123456789abcdef0123456789";
        save_session(&store, first, "2026-12-05T10:00:00Z", "one", "one");
        save_session(&store, second, "2026-12-06T10:00:00Z", "two", "two");

        assert_eq!(store.resolve("1").expect("index"), first);
        assert_eq!(store.resolve("2").expect("index"), second);
        assert_eq!(store.resolve("abcdef").expect("prefix"), second);
        assert!(store.resolve("0").is_err());
        assert!(store.resolve("3").is_err());
        assert!(store.resolve("ffff").is_err());
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn rejects_ambiguous_prefix() {
        let dir = temp_dir("ambiguous");
        let store = Store::new(dir.clone());
        save_session(
            &store,
            "ab111111111111111111111111111111",
            "2026-12-05T10:00:00Z",
            "one",
            "one",
        );
        save_session(
            &store,
            "ab222222222222222222222222222222",
            "2026-12-06T10:00:00Z",
            "two",
            "two",
        );
        let error = store.resolve("ab").expect_err("ambiguous");
        assert!(error.to_string().contains("ambiguous"));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn deletes_sessions_and_stale_temporary_files() {
        let dir = temp_dir("delete");
        let store = Store::new(dir.clone());
        let id = "44444444444444444444444444444444";
        save_session(&store, id, "2026-12-05T10:00:00Z", "bye", "bye");
        fs::write(dir.join(format!("{}.tmp", id)), "leftover").expect("temporary file");

        assert!(store.delete(id).expect("delete"));
        assert!(!store.path_for(id).exists());
        assert!(!dir.join(format!("{}.tmp", id)).exists());
        assert!(!store.delete(id).expect("delete missing"));
        fs::remove_dir_all(&dir).expect("cleanup");
    }
}
