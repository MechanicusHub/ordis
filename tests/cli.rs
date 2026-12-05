use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

struct MockProvider {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    fail: Arc<Mutex<bool>>,
    answer: Arc<Mutex<String>>,
}

impl MockProvider {
    fn start() -> MockProvider {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock");
        let address = listener.local_addr().expect("mock address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let fail = Arc::new(Mutex::new(false));
        let answer = Arc::new(Mutex::new(String::from("pong")));

        let thread_requests = Arc::clone(&requests);
        let thread_fail = Arc::clone(&fail);
        let thread_answer = Arc::clone(&answer);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = match stream {
                    Ok(stream) => stream,
                    Err(_) => continue,
                };
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let mut content_length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let trimmed = line.trim_end();
                    if trimmed.is_empty() {
                        break;
                    }
                    let lower = trimmed.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        content_length = value.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; content_length];
                let _ = reader.read_exact(&mut body);
                let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                thread_requests.lock().expect("requests").push(parsed);

                let failing = *thread_fail.lock().expect("fail");
                let (status, payload) = if failing {
                    (
                        "500 Internal Server Error",
                        String::from("{\"error\":\"boom\"}"),
                    )
                } else {
                    let answer = thread_answer.lock().expect("answer").clone();
                    let payload = serde_json::json!({
                        "choices": [{ "message": { "role": "assistant", "content": answer } }]
                    })
                    .to_string();
                    ("200 OK", payload)
                };
                let response = format!(
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    status,
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        MockProvider {
            base_url: format!("http://{}", address),
            requests,
            fail,
            answer,
        }
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().expect("requests").clone()
    }

    fn set_answer(&self, answer: &str) {
        *self.answer.lock().expect("answer") = answer.to_string();
    }

    fn set_failing(&self, failing: bool) {
        *self.fail.lock().expect("fail") = failing;
    }
}

struct Workspace {
    root: PathBuf,
    config: PathBuf,
    data: PathBuf,
}

fn workspace(tag: &str, base_url: &str) -> Workspace {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ordis-cli-{}-{}-{}",
        tag,
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&root).expect("workspace");
    let data = root.join("data");
    let config = root.join("config.toml");
    let text = format!(
        "data_dir = {:?}\nactive_provider = \"deepseek\"\n\n[deepseek]\nbase_url = {:?}\nmodel = \"deepseek-chat\"\napi_key = \"test-key\"\n",
        data, base_url
    );
    fs::write(&config, text).expect("config");
    Workspace { root, config, data }
}

fn run(workspace: &Workspace, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ordis"))
        .arg("--config")
        .arg(&workspace.config)
        .args(args)
        .env("HOME", &workspace.root)
        .env("XDG_CONFIG_HOME", workspace.root.join("xdg-config"))
        .env("XDG_DATA_HOME", workspace.root.join("xdg-data"))
        .env_remove("ORDIS_CONFIG")
        .stdin(Stdio::null())
        .output()
        .expect("run ordis")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn session_files(workspace: &Workspace) -> Vec<PathBuf> {
    match fs::read_dir(&workspace.data) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.len() == 32)
                    .unwrap_or(false)
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn only_session_id(workspace: &Workspace) -> String {
    let files = session_files(workspace);
    assert_eq!(files.len(), 1, "expected one session file");
    files[0]
        .file_name()
        .and_then(|name| name.to_str())
        .expect("session file name")
        .to_string()
}

#[test]
fn ephemeral_ask_does_not_persist() {
    let mock = MockProvider::start();
    let workspace = workspace("ephemeral", &mock.base_url);

    let output = run(&workspace, &["-p", "hello"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "pong");
    assert!(session_files(&workspace).is_empty());
    assert_eq!(mock.requests().len(), 1);
}

#[test]
fn new_session_persists_and_reports_id() {
    let mock = MockProvider::start();
    mock.set_answer("hi there");
    let workspace = workspace("new", &mock.base_url);

    let output = run(&workspace, &["-p", "hello", "-s"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "hi there");
    assert!(stderr(&output).contains("new session"));

    let id = only_session_id(&workspace);
    assert_eq!(id.len(), 32);
    let text = fs::read_to_string(workspace.data.join(&id)).expect("session file");
    assert!(text.contains("created: "));
    assert!(text.contains("summary: hello"));
    assert!(text.contains("❯"));
    assert!(text.contains("❮"));
    assert!(text.contains("hello"));
    assert!(text.contains("hi there"));
}

#[test]
fn continue_session_sends_full_history() {
    let mock = MockProvider::start();
    let workspace = workspace("continue", &mock.base_url);

    assert!(run(&workspace, &["-p", "first", "-s"]).status.success());
    let id = only_session_id(&workspace);
    assert!(run(&workspace, &["-p", "second", "-s", &id])
        .status
        .success());

    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    let messages = requests[1]["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "first");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "pong");
    assert_eq!(messages[2]["role"], "user");
    assert_eq!(messages[2]["content"], "second");
}

#[test]
fn list_reports_index_time_and_summary() {
    let mock = MockProvider::start();
    let workspace = workspace("list", &mock.base_url);
    assert!(run(&workspace, &["-p", "hello", "-s"]).status.success());

    let output = run(&workspace, &["list"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let body = stdout(&output);
    let line = body.lines().next().expect("list line");
    let fields: Vec<&str> = line.split('\t').collect();
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0], "1");
    assert!(fields[1].contains(':'));
    assert_eq!(fields[2], "hello");
}

#[test]
fn show_prints_transcript_without_header() {
    let mock = MockProvider::start();
    let workspace = workspace("show", &mock.base_url);
    assert!(run(&workspace, &["-p", "hello", "-s"]).status.success());
    let id = only_session_id(&workspace);

    let output = run(&workspace, &["-s", &id, "show"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let body = stdout(&output);
    assert!(!body.contains("created:"));
    assert!(body.contains("❯"));
    assert!(body.contains("❮"));
    assert!(body.contains("hello"));
    assert!(body.contains("pong"));
}

#[test]
fn session_selector_accepts_index() {
    let mock = MockProvider::start();
    let workspace = workspace("index", &mock.base_url);
    assert!(run(&workspace, &["-p", "hello", "-s"]).status.success());

    let output = run(&workspace, &["-s", "1", "show"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("hello"));
}

#[test]
fn delete_removes_session_with_yes() {
    let mock = MockProvider::start();
    let workspace = workspace("delete", &mock.base_url);
    assert!(run(&workspace, &["-p", "hello", "-s"]).status.success());
    let id = only_session_id(&workspace);

    let output = run(&workspace, &["-s", &id, "-y", "delete"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(stderr(&output).contains("deleted"));
    assert!(session_files(&workspace).is_empty());
}

#[test]
fn delete_without_yes_requires_terminal() {
    let mock = MockProvider::start();
    let workspace = workspace("delete-confirm", &mock.base_url);
    assert!(run(&workspace, &["-p", "hello", "-s"]).status.success());
    let id = only_session_id(&workspace);

    let output = run(&workspace, &["-s", &id, "delete"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(session_files(&workspace).len(), 1);
}

#[test]
fn provider_failure_does_not_persist() {
    let mock = MockProvider::start();
    mock.set_failing(true);
    let workspace = workspace("failure", &mock.base_url);

    let output = run(&workspace, &["-p", "hello", "-s"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("500"));
    assert!(session_files(&workspace).is_empty());
}

#[test]
fn escapes_marker_lines_in_content() {
    let mock = MockProvider::start();
    let workspace = workspace("escape", &mock.base_url);
    let prompt = "line one\n❯\nline two";
    assert!(run(&workspace, &["-p", prompt, "-s"]).status.success());

    let id = only_session_id(&workspace);
    let text = fs::read_to_string(workspace.data.join(&id)).expect("session file");
    assert!(text.contains("\\❯"));

    let output = run(&workspace, &["-s", &id, "show"]);
    assert!(output.status.success());
    assert!(stdout(&output).contains("line one\n❯\nline two"));
}
