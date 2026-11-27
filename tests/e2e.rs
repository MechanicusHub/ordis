use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use folio_chat::config::{Provider, ProviderName, Settings};
use folio_chat::session::{new_session_id, Store};
use folio_chat::web::{self, App};
use serde_json::Value;
use tiny_http::{Header, Response, Server, StatusCode};

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    authorization: String,
    body: Value,
}

struct MockProvider {
    base_url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    fail: Arc<AtomicBool>,
    answer: Arc<Mutex<String>>,
}

impl MockProvider {
    fn start() -> MockProvider {
        let server = Server::http("127.0.0.1:0").expect("mock server");
        let address = server.server_addr().to_ip().expect("mock address");
        let base_url = format!("http://{}", address);
        let requests: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let fail = Arc::new(AtomicBool::new(false));
        let answer = Arc::new(Mutex::new(String::from("pong")));

        let thread_requests = Arc::clone(&requests);
        let thread_fail = Arc::clone(&fail);
        let thread_answer = Arc::clone(&answer);
        thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let authorization = request
                    .headers()
                    .iter()
                    .find(|header| header.field.equiv("Authorization"))
                    .map(|header| header.value.as_str().to_string())
                    .unwrap_or_default();
                thread_requests
                    .lock()
                    .expect("requests lock")
                    .push(Recorded {
                        path: request.url().to_string(),
                        authorization,
                        body: parsed,
                    });
                let response = if thread_fail.load(Ordering::SeqCst) {
                    Response::from_string(String::from("{\"error\":\"boom\"}"))
                        .with_status_code(StatusCode(500))
                        .with_header(json_header())
                } else {
                    let answer = thread_answer.lock().expect("answer lock").clone();
                    let payload = serde_json::json!({
                        "choices": [{ "message": { "role": "assistant", "content": answer } }]
                    })
                    .to_string();
                    Response::from_string(payload).with_header(json_header())
                };
                let _ = request.respond(response);
            }
        });

        MockProvider {
            base_url,
            requests,
            fail,
            answer,
        }
    }

    fn recorded(&self) -> Vec<Recorded> {
        self.requests.lock().expect("requests lock").clone()
    }

    fn set_answer(&self, answer: &str) {
        *self.answer.lock().expect("answer lock") = answer.to_string();
    }

    fn set_failing(&self, failing: bool) {
        self.fail.store(failing, Ordering::SeqCst);
    }
}

struct Reply {
    status: u16,
    location: Option<String>,
    body: String,
}

fn fetch(result: Result<ureq::Response, ureq::Error>) -> Reply {
    let (status, response) = match result {
        Ok(response) => (response.status(), response),
        Err(ureq::Error::Status(status, response)) => (status, response),
        Err(error) => panic!("transport error: {}", error),
    };
    let location = response.header("location").map(str::to_string);
    let body = response.into_string().unwrap_or_default();
    Reply {
        status,
        location,
        body,
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).build()
}

fn get(agent: &ureq::Agent, url: &str) -> Reply {
    fetch(agent.get(url).call())
}

fn post(agent: &ureq::Agent, url: &str, message: &str) -> Reply {
    post_form(agent, url, &encode_form(message))
}

fn post_form(agent: &ureq::Agent, url: &str, body: &str) -> Reply {
    fetch(
        agent
            .post(url)
            .set("Content-Type", "application/x-www-form-urlencoded")
            .send_string(body),
    )
}

fn encode_form(message: &str) -> String {
    let mut out = String::from("message=");
    for byte in message.bytes() {
        match byte {
            b' ' => out.push('+'),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

fn json_header() -> Header {
    Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).expect("json header")
}

fn temp_dir(tag: &str) -> PathBuf {
    let id = new_session_id().expect("random id");
    let dir = std::env::temp_dir().join(format!("folio-chat-e2e-{}-{}", tag, &id[..8]));
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn settings(data_dir: PathBuf, provider: ProviderName, base_url: &str, model: &str) -> Settings {
    Settings {
        listen: "127.0.0.1:0".to_string(),
        data_dir,
        provider: Provider {
            name: provider,
            base_url: base_url.to_string(),
            model: model.to_string(),
            api_key: "test-key".to_string(),
        },
        timeout_secs: 5,
        max_message_bytes: 4096,
        system_prompt: None,
    }
}

fn start_app(settings: Settings) -> String {
    let app = Arc::new(App::new(settings).expect("app"));
    let server = Server::http("127.0.0.1:0").expect("app server");
    let address = server.server_addr().to_ip().expect("app address");
    let url = format!("http://{}", address);
    thread::spawn(move || web::serve(server, app));
    url
}

fn create_session(agent: &ureq::Agent, base: &str) -> String {
    let reply = get(agent, &format!("{}/", base));
    assert_eq!(reply.status, 303);
    let location = reply.location.expect("location header");
    let id = location.rsplit('/').next().expect("session id").to_string();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    id
}

fn deepseek_settings(mock: &MockProvider, dir: PathBuf) -> Settings {
    settings(dir, ProviderName::DeepSeek, &mock.base_url, "deepseek-chat")
}

#[test]
fn creates_session_and_renders_form() {
    let mock = MockProvider::start();
    let dir = temp_dir("create");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();

    let reply = get(&agent, &format!("{}/", base));
    assert_eq!(reply.status, 303);
    assert!(reply.location.expect("location").starts_with("/chat/"));

    let id = create_session(&agent, &base);
    let page = get(&agent, &format!("{}/chat/{}", base, id));
    assert_eq!(page.status, 200);
    assert!(page.body.contains("<form method=\"post\""));
    assert!(page
        .body
        .contains("<textarea name=\"message\" rows=\"1\"></textarea>"));
    assert!(page.body.contains("<input type=\"submit\" value=\"发送\">"));
    assert!(!page.body.contains("placeholder"));
    assert!(page.body.contains("<a href=\"/sessions\">会话列表</a>"));
    assert!(!page.body.contains(">你<"));
    assert!(!page.body.contains(">助手<"));
    assert!(page.body.contains("deepseek-chat"));
    assert!(!page.body.contains("<script"));

    let missing = get(&agent, &format!("{}/chat/{}", base, "f".repeat(32)));
    assert_eq!(missing.status, 404);

    let invalid = get(&agent, &format!("{}/chat/../../etc/passwd", base));
    assert_eq!(invalid.status, 404);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn completes_a_turn_and_persists_markdown() {
    let mock = MockProvider::start();
    mock.set_answer("**pong** <script>alert(1)</script>");
    let dir = temp_dir("turn");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();
    let id = create_session(&agent, &base);

    let reply = post(&agent, &format!("{}/chat/{}", base, id), "hello world");
    assert_eq!(reply.status, 303);
    let expected = format!("/chat/{}#bottom", id);
    assert_eq!(reply.location.as_deref(), Some(expected.as_str()));

    let page = get(&agent, &format!("{}/chat/{}", base, id));
    assert_eq!(page.status, 200);
    assert!(page.body.contains("<strong>pong</strong>"));
    assert!(page.body.contains("&lt;script&gt;"));
    assert!(!page.body.contains("<script>"));
    assert!(page.body.contains("hello world"));

    let recorded = mock.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].path, "/chat/completions");
    assert_eq!(recorded[0].authorization, "Bearer test-key");
    assert_eq!(recorded[0].body["model"], "deepseek-chat");
    assert_eq!(recorded[0].body["messages"][0]["role"], "user");
    assert_eq!(recorded[0].body["messages"][0]["content"], "hello world");

    let file = fs::read_to_string(dir.join(format!("{}.md", id))).expect("session file");
    assert!(file.starts_with("# folio-chat session"));
    assert!(file.contains("<!-- folio turn: user -->"));
    assert!(file.contains("<!-- folio turn: assistant -->"));
    assert!(file.contains("hello world"));
    assert!(file.contains("**pong**"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sends_full_history_on_second_turn() {
    let mock = MockProvider::start();
    let dir = temp_dir("history");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();
    let id = create_session(&agent, &base);

    assert_eq!(
        post(&agent, &format!("{}/chat/{}", base, id), "first").status,
        303
    );
    assert_eq!(
        post(&agent, &format!("{}/chat/{}", base, id), "second").status,
        303
    );

    let recorded = mock.recorded();
    assert_eq!(recorded.len(), 2);
    let messages = recorded[1].body["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "first");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "pong");
    assert_eq!(messages[2]["content"], "second");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn keeps_sessions_isolated() {
    let mock = MockProvider::start();
    let dir = temp_dir("isolation");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();

    let first = create_session(&agent, &base);
    let second = create_session(&agent, &base);
    assert_ne!(first, second);

    assert_eq!(
        post(&agent, &format!("{}/chat/{}", base, first), "alpha").status,
        303
    );
    assert_eq!(
        post(&agent, &format!("{}/chat/{}", base, second), "beta").status,
        303
    );

    let recorded = mock.recorded();
    let second_messages = recorded[1].body["messages"].as_array().expect("messages");
    assert_eq!(second_messages.len(), 1);
    assert_eq!(second_messages[0]["content"], "beta");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn restores_history_after_restart() {
    let mock = MockProvider::start();
    let dir = temp_dir("restart");
    let first_base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();
    let id = create_session(&agent, &first_base);
    assert_eq!(
        post(
            &agent,
            &format!("{}/chat/{}", first_base, id),
            "remember me"
        )
        .status,
        303
    );

    let second_base = start_app(deepseek_settings(&mock, dir.clone()));
    let page = get(&agent, &format!("{}/chat/{}", second_base, id));
    assert_eq!(page.status, 200);
    assert!(page.body.contains("remember me"));
    assert!(page.body.contains("pong"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn switches_provider_from_config() {
    let mock = MockProvider::start();
    let dir = temp_dir("provider");
    let base = start_app(settings(
        dir.clone(),
        ProviderName::OpenRouter,
        &format!("{}/v1", mock.base_url),
        "deepseek/deepseek-chat-v3-0324:free",
    ));
    let agent = agent();
    let id = create_session(&agent, &base);

    assert_eq!(
        post(&agent, &format!("{}/chat/{}", base, id), "hi").status,
        303
    );

    let recorded = mock.recorded();
    assert_eq!(recorded[0].path, "/v1/chat/completions");
    assert_eq!(
        recorded[0].body["model"],
        "deepseek/deepseek-chat-v3-0324:free"
    );
    assert_eq!(recorded[0].authorization, "Bearer test-key");

    let page = get(&agent, &format!("{}/chat/{}", base, id));
    assert!(page.body.contains("openrouter"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn serializes_concurrent_posts() {
    let mock = MockProvider::start();
    let dir = temp_dir("concurrent");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let id = create_session(&agent(), &base);

    let mut handles = Vec::new();
    for message in ["one", "two"] {
        let base = base.clone();
        let id = id.clone();
        handles.push(thread::spawn(move || {
            let agent = agent();
            post(&agent, &format!("{}/chat/{}", base, id), message).status
        }));
    }
    for handle in handles {
        assert_eq!(handle.join().expect("thread"), 303);
    }

    let store = Store::new(dir.clone());
    let session = store.load(&id).expect("load").expect("session");
    assert_eq!(session.turns.len(), 4);
    let contents: Vec<&str> = session
        .turns
        .iter()
        .map(|turn| turn.content.as_str())
        .collect();
    assert!(contents.contains(&"one"));
    assert!(contents.contains(&"two"));
    assert_eq!(mock.recorded().len(), 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reports_provider_failure_without_leaking_key() {
    let mock = MockProvider::start();
    let dir = temp_dir("failure");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();
    let id = create_session(&agent, &base);
    let path = dir.join(format!("{}.md", id));
    let before = fs::read(&path).expect("session file");

    mock.set_failing(true);
    let reply = post(&agent, &format!("{}/chat/{}", base, id), "will fail");
    assert_eq!(reply.status, 502);
    assert!(reply.body.contains("deepseek"));
    assert!(reply.body.contains("500"));
    assert!(!reply.body.contains("test-key"));

    let after = fs::read(&path).expect("session file");
    assert_eq!(before, after);

    let page = get(&agent, &format!("{}/chat/{}", base, id));
    assert_eq!(page.status, 200);
    assert!(!page.body.contains("will fail"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_oversized_message() {
    let mock = MockProvider::start();
    let dir = temp_dir("oversized");
    let mut config = deepseek_settings(&mock, dir.clone());
    config.max_message_bytes = 16;
    let base = start_app(config);
    let agent = agent();
    let id = create_session(&agent, &base);

    let reply = post(&agent, &format!("{}/chat/{}", base, id), &"x".repeat(40));
    assert_eq!(reply.status, 413);
    assert!(mock.recorded().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_unsupported_method() {
    let mock = MockProvider::start();
    let dir = temp_dir("method");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();
    let id = create_session(&agent, &base);

    let reply = fetch(
        agent
            .request("PUT", &format!("{}/chat/{}", base, id))
            .send_string(""),
    );
    assert_eq!(reply.status, 405);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_wrong_content_type() {
    let mock = MockProvider::start();
    let dir = temp_dir("content-type");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();
    let id = create_session(&agent, &base);

    let reply = fetch(
        agent
            .post(&format!("{}/chat/{}", base, id))
            .set("Content-Type", "text/plain")
            .send_string("message=hello"),
    );
    assert_eq!(reply.status, 415);
    assert!(mock.recorded().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn renders_empty_message_without_calling_provider() {
    let mock = MockProvider::start();
    let dir = temp_dir("empty");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();
    let id = create_session(&agent, &base);

    let reply = post(&agent, &format!("{}/chat/{}", base, id), "   ");
    assert_eq!(reply.status, 200);
    assert!(reply
        .body
        .contains("<textarea name=\"message\" rows=\"1\"></textarea>"));
    assert!(mock.recorded().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lists_sessions_newest_first() {
    let mock = MockProvider::start();
    let dir = temp_dir("list");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();

    let older = create_session(&agent, &base);
    assert_eq!(
        post(
            &agent,
            &format!("{}/chat/{}", base, older),
            "older question"
        )
        .status,
        303
    );

    thread::sleep(std::time::Duration::from_millis(20));
    let newer = create_session(&agent, &base);
    assert_eq!(
        post(
            &agent,
            &format!("{}/chat/{}", base, newer),
            "newer question"
        )
        .status,
        303
    );

    let page = get(&agent, &format!("{}/sessions", base));
    assert_eq!(page.status, 200);
    assert!(page.body.contains("<a href=\"/\">新会话</a>"));
    assert!(page.body.contains(&format!("href=\"/chat/{}\"", newer)));
    assert!(page.body.contains(&format!("href=\"/chat/{}\"", older)));
    assert!(page.body.contains("newer question"));
    let newer_position = page.body.find(&format!("/chat/{}", newer)).expect("newer");
    let older_position = page.body.find(&format!("/chat/{}", older)).expect("older");
    assert!(newer_position < older_position);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lists_empty_directory() {
    let mock = MockProvider::start();
    let dir = temp_dir("list-empty");
    let base = start_app(deepseek_settings(&mock, dir.clone()));

    let page = get(&agent(), &format!("{}/sessions", base));
    assert_eq!(page.status, 200);
    assert!(page.body.contains("还没有会话"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lists_broken_sessions_without_link() {
    let mock = MockProvider::start();
    let dir = temp_dir("list-broken");
    let broken_id = "abcdef0123456789abcdef0123456789";
    fs::write(dir.join(format!("{}.md", broken_id)), "not a session").expect("broken file");
    let base = start_app(deepseek_settings(&mock, dir.clone()));

    let page = get(&agent(), &format!("{}/sessions", base));
    assert_eq!(page.status, 200);
    assert!(page.body.contains("无法读取"));
    assert!(!page.body.contains(&format!("href=\"/chat/{}\"", broken_id)));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deletes_session_after_confirmation() {
    let mock = MockProvider::start();
    let dir = temp_dir("delete-confirm");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();
    let id = create_session(&agent, &base);
    assert_eq!(
        post(&agent, &format!("{}/chat/{}", base, id), "delete me").status,
        303
    );

    let list = get(&agent, &format!("{}/sessions", base));
    assert!(list
        .body
        .contains(&format!("action=\"/sessions/{}/delete\"", id)));

    let delete_url = format!("{}/sessions/{}/delete", base, id);
    let pending = post_form(&agent, &delete_url, "");
    assert_eq!(pending.status, 200);
    assert!(pending.body.contains("value=\"删除\""));
    assert!(!pending.body.contains("<h1"));
    assert!(!pending.body.contains("会话列表"));
    assert!(!pending.body.contains("取消"));
    assert!(dir.join(format!("{}.md", id)).exists());

    let cancelled = get(&agent, &format!("{}/sessions", base));
    assert!(cancelled.body.contains(&format!("/chat/{}", id)));

    let done = post_form(&agent, &delete_url, "confirm=yes");
    assert_eq!(done.status, 303);
    assert_eq!(done.location.as_deref(), Some("/sessions"));
    assert!(!dir.join(format!("{}.md", id)).exists());

    assert_eq!(get(&agent, &format!("{}/chat/{}", base, id)).status, 404);
    let list_after = get(&agent, &format!("{}/sessions", base));
    assert!(!list_after.body.contains(&id));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deletes_broken_session_file_after_confirmation() {
    let mock = MockProvider::start();
    let dir = temp_dir("delete-broken");
    let broken_id = "abcdef0123456789abcdef0123456789";
    fs::write(dir.join(format!("{}.md", broken_id)), "broken").expect("broken file");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();

    let list = get(&agent, &format!("{}/sessions", base));
    assert!(list
        .body
        .contains(&format!("action=\"/sessions/{}/delete\"", broken_id)));

    let delete_url = format!("{}/sessions/{}/delete", base, broken_id);
    assert_eq!(post_form(&agent, &delete_url, "").status, 200);
    let done = post_form(&agent, &delete_url, "confirm=yes");
    assert_eq!(done.status, 303);
    assert!(!dir.join(format!("{}.md", broken_id)).exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_delete_for_unknown_sessions() {
    let mock = MockProvider::start();
    let dir = temp_dir("delete-missing");
    let base = start_app(deepseek_settings(&mock, dir.clone()));
    let agent = agent();

    let missing_id = "f".repeat(32);
    assert_eq!(
        get(&agent, &format!("{}/sessions/{}/delete", base, missing_id)).status,
        405
    );
    assert_eq!(
        post_form(
            &agent,
            &format!("{}/sessions/{}/delete", base, missing_id),
            "confirm=yes"
        )
        .status,
        404
    );
    assert_eq!(
        post_form(
            &agent,
            &format!("{}/sessions/{}/delete", base, "F".repeat(32)),
            "confirm=yes"
        )
        .status,
        404
    );

    let _ = fs::remove_dir_all(&dir);
}
