use std::io::Read;
use std::sync::Arc;

use percent_encoding::percent_decode_str;
use pulldown_cmark::{html, Event, Options, Parser, Tag, TagEnd};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::chat::{ChatError, Client};
use crate::config::Settings;
use crate::session::{
    format_minute, is_valid_id, new_session_id, Role, Session, SessionEntry, SessionError, Store,
    Turn,
};

type HttpResponse = Response<std::io::Cursor<Vec<u8>>>;

const CONTENT_SECURITY_POLICY: &str =
    "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'";

pub struct App {
    pub settings: Settings,
    pub store: Store,
    pub client: Client,
}

impl App {
    pub fn new(settings: Settings) -> Result<App, SessionError> {
        let store = Store::new(settings.data_dir.clone());
        store.ensure_dir()?;
        let client = Client::new(settings.provider.clone(), settings.timeout_secs);
        Ok(App {
            settings,
            store,
            client,
        })
    }
}

pub fn serve(server: Server, app: Arc<App>) {
    for mut request in server.incoming_requests() {
        let response = handle(&app, &mut request);
        if let Err(error) = request.respond(response) {
            eprintln!("failed to write response: {}", error);
        }
    }
}

fn handle(app: &App, request: &mut Request) -> HttpResponse {
    let method = request.method().clone();
    let url = request.url().split('?').next().unwrap_or("").to_string();
    if url == "/" {
        return match method {
            Method::Get => create_session(app),
            _ => method_not_allowed(),
        };
    }
    if url == "/sessions" {
        return match method {
            Method::Get => list_sessions(app),
            _ => method_not_allowed(),
        };
    }
    if let Some(id) = delete_id(&url) {
        return match method {
            Method::Post => delete_session(app, request, &id),
            _ => method_not_allowed(),
        };
    }
    let Some(id) = chat_id(&url) else {
        return not_found("页面不存在.");
    };
    if !is_valid_id(&id) {
        return not_found("会话不存在.");
    }
    match method {
        Method::Get => get_session(app, &id),
        Method::Post => post_message(app, request, &id),
        _ => method_not_allowed(),
    }
}

fn chat_id(url: &str) -> Option<String> {
    let rest = url.strip_prefix("/chat/")?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(rest.to_string())
}

fn delete_id(url: &str) -> Option<String> {
    let rest = url.strip_prefix("/sessions/")?;
    let id = rest.strip_suffix("/delete")?;
    if id.is_empty() || id.contains('/') {
        return None;
    }
    Some(id.to_string())
}

fn create_session(app: &App) -> HttpResponse {
    let id = match new_session_id() {
        Ok(id) => id,
        Err(error) => {
            eprintln!("cannot create session id: {}", error);
            return server_error("无法创建会话.");
        }
    };
    let provider = app.settings.provider.name.as_str();
    let model = &app.settings.provider.model;
    match app.store.create(&id, provider, model) {
        Ok(_) => redirect(&format!("/chat/{}", id)),
        Err(error) => {
            eprintln!("cannot create session {}: {}", id, error);
            server_error("无法创建会话.")
        }
    }
}

fn get_session(app: &App, id: &str) -> HttpResponse {
    match app.store.load(id) {
        Ok(Some(session)) => html_page(200, render_page(app, &session, None)),
        Ok(None) => not_found("会话不存在."),
        Err(error) => {
            eprintln!("cannot load session {}: {}", id, error);
            server_error("无法读取会话文件, 请查看服务端日志.")
        }
    }
}

fn delete_session(app: &App, request: &mut Request, id: &str) -> HttpResponse {
    if !is_valid_id(id) {
        return not_found("会话不存在.");
    }
    let body = match read_form_body(app, request) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let confirmed = match form_field(&body, "confirm") {
        Ok(value) => value.trim() == "yes",
        Err(()) => return bad_request(app, "表单内容无法解码."),
    };

    let lock = app.store.lock_for(id);
    let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    match app.store.load(id) {
        Ok(None) => not_found("会话不存在."),
        Ok(Some(session)) => {
            if confirmed {
                finish_delete(app, id)
            } else {
                html_page(200, render_delete_page(id, Some(&session)))
            }
        }
        Err(SessionError::Parse(_)) => {
            if confirmed {
                finish_delete(app, id)
            } else {
                html_page(200, render_delete_page(id, None))
            }
        }
        Err(error) => {
            eprintln!("cannot load session {} for deletion: {}", id, error);
            server_error("无法读取会话文件, 请查看服务端日志.")
        }
    }
}

fn finish_delete(app: &App, id: &str) -> HttpResponse {
    match app.store.delete(id) {
        Ok(true) => redirect("/sessions"),
        Ok(false) => not_found("会话不存在."),
        Err(error) => {
            eprintln!("cannot delete session {}: {}", id, error);
            server_error("无法删除会话文件, 请查看服务端日志.")
        }
    }
}

fn render_delete_page(id: &str, session: Option<&Session>) -> String {
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n");
    out.push_str("<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<title>folio-chat</title>\n");
    out.push_str(STYLE);
    out.push_str("</head>\n<body>\n<main>\n<h2>删除会话</h2>\n");
    out.push_str(&format!("<p>会话 <code>{}</code></p>\n", escape_html(id)));
    match session {
        Some(session) => {
            let snippet = session
                .turns
                .iter()
                .find(|turn| turn.role == Role::User)
                .map(|turn| summarize(&turn.content, 40))
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| "暂无提问".to_string());
            out.push_str(&format!(
                "<p>{} 条消息 · {}</p>\n",
                session.turns.len(),
                escape_html(&snippet)
            ));
        }
        None => out.push_str("<p>该会话文件无法解析.</p>\n"),
    }
    out.push_str("<p>删除后无法恢复.</p>\n");
    out.push_str(&format!(
        "<form method=\"post\" action=\"/sessions/{}/delete\">\n<input type=\"hidden\" name=\"confirm\" value=\"yes\">\n<input type=\"submit\" value=\"删除\">\n</form>\n",
        escape_html(id)
    ));
    out.push_str("</main>\n</body>\n</html>\n");
    out
}

fn read_form_body(app: &App, request: &mut Request) -> Result<String, HttpResponse> {
    if !content_type(request).eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        return Err(html_page(
            415,
            error_page(
                app,
                "请求格式不支持",
                "表单必须以 application/x-www-form-urlencoded 提交.",
            ),
        ));
    }
    if let Some(length) = content_length(request) {
        if length > app.settings.max_message_bytes {
            return Err(payload_too_large(app));
        }
    }
    let limit = app.settings.max_message_bytes as u64 + 1;
    let mut body = Vec::new();
    if let Err(error) = request.as_reader().take(limit).read_to_end(&mut body) {
        eprintln!("cannot read request body: {}", error);
        return Err(bad_request(app, "无法读取请求内容."));
    }
    if body.len() > app.settings.max_message_bytes {
        return Err(payload_too_large(app));
    }
    String::from_utf8(body).map_err(|_| bad_request(app, "表单内容不是有效的 UTF-8."))
}

fn post_message(app: &App, request: &mut Request, id: &str) -> HttpResponse {
    let body = match read_form_body(app, request) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let message = match form_field(&body, "message") {
        Ok(message) => message,
        Err(()) => return bad_request(app, "表单内容无法解码."),
    };
    let trimmed = message.trim();

    let lock = app.store.lock_for(id);
    let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let mut session = match app.store.load(id) {
        Ok(Some(session)) => session,
        Ok(None) => return not_found("会话不存在."),
        Err(error) => {
            eprintln!("cannot load session {}: {}", id, error);
            return server_error("无法读取会话文件, 请查看服务端日志.");
        }
    };

    if trimmed.is_empty() {
        return html_page(200, render_page(app, &session, None));
    }

    let answer = match app.client.complete(
        &session.turns,
        trimmed,
        app.settings.system_prompt.as_deref(),
    ) {
        Ok(answer) => answer,
        Err(error) => {
            eprintln!("provider request failed for session {}: {}", id, error);
            let banner = format!(
                "{} 请求失败: {}",
                app.settings.provider.name.as_str(),
                error_summary(&error)
            );
            return html_page(502, render_page(app, &session, Some(&banner)));
        }
    };

    session.turns.push(Turn {
        role: Role::User,
        content: trimmed.to_string(),
    });
    session.turns.push(Turn {
        role: Role::Assistant,
        content: answer,
    });
    session.meta.provider = app.settings.provider.name.as_str().to_string();
    session.meta.model = app.settings.provider.model.clone();
    if let Err(error) = app.store.save(&session) {
        eprintln!("cannot save session {}: {}", id, error);
        return server_error("无法保存会话文件, 请查看服务端日志.");
    }
    redirect(&format!("/chat/{}#bottom", id))
}

fn error_summary(error: &ChatError) -> String {
    match error {
        ChatError::Status(status, body) => {
            format!("HTTP {}: {}", status, truncate_chars(body, 800))
        }
        ChatError::Request(message) => format!("网络错误: {}", message),
        ChatError::Decode(message) => format!("响应解析失败: {}", message),
        ChatError::Empty => "模型返回了空回答.".to_string(),
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push_str("...");
    out
}

fn content_type(request: &Request) -> String {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv("Content-Type"))
        .map(|header| {
            header
                .value
                .as_str()
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        })
        .unwrap_or_default()
}

fn content_length(request: &Request) -> Option<usize> {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv("Content-Length"))
        .and_then(|header| header.value.as_str().trim().parse::<usize>().ok())
}

fn form_field(body: &str, name: &str) -> Result<String, ()> {
    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = match pair.split_once('=') {
            Some(parts) => parts,
            None => (pair, ""),
        };
        let key = decode_component(key)?;
        if key == name {
            return decode_component(value);
        }
    }
    Ok(String::new())
}

fn decode_component(value: &str) -> Result<String, ()> {
    let replaced = value.replace('+', " ");
    percent_decode_str(&replaced)
        .decode_utf8()
        .map(|decoded| decoded.into_owned())
        .map_err(|_| ())
}

fn list_sessions(app: &App) -> HttpResponse {
    match app.store.list() {
        Ok(entries) => html_page(200, render_sessions_page(&entries)),
        Err(error) => {
            eprintln!("cannot list sessions: {}", error);
            server_error("无法读取会话目录, 请查看服务端日志.")
        }
    }
}

fn render_sessions_page(entries: &[SessionEntry]) -> String {
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n");
    out.push_str("<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<title>folio-chat</title>\n");
    out.push_str(STYLE);
    out.push_str("</head>\n<body>\n<header>\n");
    out.push_str("<h1>folio-chat</h1>\n");
    out.push_str("<p class=\"nav\"><a href=\"/\">新会话</a></p>\n");
    out.push_str("</header>\n<main>\n");
    if entries.is_empty() {
        out.push_str("<p>还没有会话.</p>\n");
    } else {
        out.push_str("<ul class=\"sessions\">\n");
        for entry in entries {
            let stamp = format_minute(entry.modified());
            match entry {
                SessionEntry::Session(summary) => {
                    let snippet = summary
                        .first_user_message
                        .as_deref()
                        .map(|text| summarize(text, 40))
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| "暂无提问".to_string());
                    out.push_str(&format!(
                        "<li><form class=\"delete\" method=\"post\" action=\"/sessions/{}/delete\"><input type=\"submit\" value=\"删除\"></form> <a href=\"/chat/{}\">{} · {} / {} · {} 条 · {}</a></li>\n",
                        escape_html(&summary.id),
                        escape_html(&summary.id),
                        escape_html(&stamp),
                        escape_html(&summary.provider),
                        escape_html(&summary.model),
                        summary.turns,
                        escape_html(&snippet)
                    ));
                }
                SessionEntry::Broken { id, .. } => {
                    let short: String = id.chars().take(8).collect();
                    out.push_str(&format!(
                        "<li class=\"broken\"><form class=\"delete\" method=\"post\" action=\"/sessions/{}/delete\"><input type=\"submit\" value=\"删除\"></form> {} · {} · 无法读取</li>\n",
                        escape_html(id),
                        escape_html(&stamp),
                        escape_html(&short)
                    ));
                }
            }
        }
        out.push_str("</ul>\n");
    }
    out.push_str("</main>\n</body>\n</html>\n");
    out
}

fn summarize(text: &str, limit: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&normalized, limit)
}

fn render_page(app: &App, session: &Session, error: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n");
    out.push_str("<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<title>folio-chat</title>\n");
    out.push_str(STYLE);
    out.push_str("</head>\n<body>\n<header>\n");
    out.push_str("<h1>folio-chat</h1>\n");
    out.push_str(&format!(
        "<p class=\"meta\">会话 <code>{}</code> · {} / {}</p>\n",
        escape_html(&session.meta.id),
        escape_html(app.settings.provider.name.as_str()),
        escape_html(&app.settings.provider.model)
    ));
    out.push_str("<p class=\"nav\"><a href=\"/sessions\">会话列表</a></p>\n");
    out.push_str("</header>\n");
    if let Some(error) = error {
        out.push_str(&format!("<p class=\"error\">{}</p>\n", escape_html(error)));
    }
    out.push_str("<main>\n");
    for turn in &session.turns {
        match turn.role {
            Role::User => {
                out.push_str("<article class=\"user\">\n");
                out.push_str(&format!(
                    "<div class=\"plain\">{}</div>\n",
                    escape_html(&turn.content)
                ));
                out.push_str("</article>\n");
            }
            Role::Assistant => {
                out.push_str("<article class=\"assistant\">\n");
                out.push_str("<div class=\"body\">");
                out.push_str(&render_markdown(&turn.content));
                out.push_str("</div>\n</article>\n");
            }
        }
    }
    out.push_str("</main>\n");
    out.push_str(&format!(
        "<form method=\"post\" action=\"/chat/{}\">\n",
        escape_html(&session.meta.id)
    ));
    out.push_str("<textarea name=\"message\" rows=\"1\"></textarea>\n");
    out.push_str("<input type=\"submit\" value=\"发送\">\n</form>\n");
    out.push_str("<p id=\"bottom\" class=\"bottom\"></p>\n");
    out.push_str("</body>\n</html>\n");
    out
}

const STYLE: &str = r#"<style>
:root { color-scheme: light dark; }
body { max-width: 46rem; margin: 0 auto; padding: 1rem; font-family: system-ui, sans-serif; line-height: 1.6; }
header h1 { font-size: 1.3rem; margin-bottom: 0.2rem; }
.meta { color: #666; font-size: 0.9rem; margin-top: 0; }
.nav { margin: 0.4rem 0 1rem; }
article.user { margin: 1rem 0; padding: 0.2rem 0 0.2rem 0.8rem; border-left: 3px solid #888; background: rgba(127, 127, 127, 0.08); }
article.user .plain { white-space: pre-wrap; font-family: ui-monospace, monospace; }
article.assistant { margin: 1rem 0; }
article.assistant .body pre { overflow-x: auto; padding: 0.6rem; background: rgba(127, 127, 127, 0.15); }
article.assistant .body code { font-family: ui-monospace, monospace; }
.error { color: #c00; border: 1px solid #c00; padding: 0.6rem; }
ul.sessions { padding-left: 1.2rem; }
ul.sessions li { margin: 0.4rem 0; }
li.broken { color: #666; }
form { margin-top: 1.5rem; }
ul.sessions form.delete { display: inline; margin: 0; }
ul.sessions form.delete input[type="submit"] { margin: 0; padding: 0 0.4rem; }
textarea { width: 100%; box-sizing: border-box; font: inherit; padding: 0.5rem; resize: none; }
input[type="submit"] { margin-top: 0.5rem; padding: 0.4rem 1.2rem; font: inherit; }
</style>
"#;

fn error_page(app: &App, title: &str, message: &str) -> String {
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n");
    out.push_str("<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<title>folio-chat</title>\n");
    out.push_str(STYLE);
    out.push_str("</head>\n<body>\n<header>\n<h1>folio-chat</h1>\n");
    out.push_str(&format!(
        "<p class=\"meta\">{} / {}</p>\n",
        escape_html(app.settings.provider.name.as_str()),
        escape_html(&app.settings.provider.model)
    ));
    out.push_str("</header>\n<main>\n");
    out.push_str(&format!("<h2>{}</h2>\n", escape_html(title)));
    out.push_str(&format!("<p>{}</p>\n", escape_html(message)));
    out.push_str("<p><a href=\"/\">开始新会话</a></p>\n");
    out.push_str("</main>\n</body>\n</html>\n");
    out
}

fn html_page(status: u16, body: String) -> HttpResponse {
    Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(header("Content-Type", "text/html; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("Content-Security-Policy", CONTENT_SECURITY_POLICY))
}

fn redirect(location: &str) -> HttpResponse {
    Response::from_string(String::new())
        .with_status_code(StatusCode(303))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("Location", location))
}

fn not_found(message: &str) -> HttpResponse {
    let body = error_page_body("页面不存在", message);
    html_page(404, body)
}

fn method_not_allowed() -> HttpResponse {
    html_page(
        405,
        error_page_body("请求方法不支持", "该地址只接受 GET 与 POST."),
    )
    .with_header(header("Allow", "GET, POST"))
}

fn bad_request(app: &App, message: &str) -> HttpResponse {
    html_page(400, error_page(app, "请求无效", message))
}

fn payload_too_large(app: &App) -> HttpResponse {
    html_page(
        413,
        error_page(app, "内容过长", "提交的问题超过了配置的长度上限."),
    )
}

fn server_error(message: &str) -> HttpResponse {
    html_page(500, error_page_body("服务端错误", message))
}

fn error_page_body(title: &str, message: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>folio-chat</title>\n{style}</head>\n<body>\n<header>\n<h1>folio-chat</h1>\n</header>\n<main>\n<h2>{title}</h2>\n<p>{message}</p>\n<p><a href=\"/\">开始新会话</a></p>\n</main>\n</body>\n</html>\n",
        style = STYLE,
        title = escape_html(title),
        message = escape_html(message)
    )
}

fn header(name: &'static str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("static header is valid")
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn render_markdown(text: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_FOOTNOTES);
    let parser = Parser::new_ext(text, options);
    let mut events: Vec<Event<'_>> = Vec::new();
    let mut skipped_links = 0usize;
    for event in parser {
        match event {
            Event::Html(raw) | Event::InlineHtml(raw) => {
                events.push(Event::Text(raw));
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                if is_safe_link(&dest_url) {
                    events.push(Event::Start(Tag::Link {
                        link_type,
                        dest_url,
                        title,
                        id,
                    }));
                } else {
                    skipped_links += 1;
                }
            }
            Event::End(TagEnd::Link) => {
                if skipped_links > 0 {
                    skipped_links -= 1;
                } else {
                    events.push(Event::End(TagEnd::Link));
                }
            }
            other => events.push(other),
        }
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

fn is_safe_link(url: &str) -> bool {
    let lowered = url.trim().to_ascii_lowercase();
    lowered.starts_with("http://")
        || lowered.starts_with("https://")
        || lowered.starts_with("mailto:")
        || lowered.starts_with('#')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html_metacharacters() {
        assert_eq!(
            escape_html("<script>&\"'"),
            "&lt;script&gt;&amp;&quot;&#39;"
        );
    }

    #[test]
    fn escapes_raw_html_in_assistant_markdown() {
        let rendered = render_markdown("hello <script>alert(1)</script>");
        assert!(!rendered.contains("<script>"));
        assert!(rendered.contains("&lt;script&gt;"));
    }

    #[test]
    fn renders_common_markdown() {
        let rendered = render_markdown("**bold** and `code`");
        assert!(rendered.contains("<strong>bold</strong>"));
        assert!(rendered.contains("<code>code</code>"));
    }

    #[test]
    fn drops_unsafe_link_targets() {
        let rendered = render_markdown("[click](javascript:alert(1))");
        assert!(!rendered.contains("javascript:"));
        assert!(rendered.contains("click"));
    }

    #[test]
    fn keeps_safe_link_targets() {
        let rendered = render_markdown("[site](https://example.com)");
        assert!(rendered.contains("href=\"https://example.com\""));
    }

    #[test]
    fn decodes_form_fields() {
        assert_eq!(
            form_field("a=1&message=hello+world%21", "message").expect("decode"),
            "hello world!"
        );
        assert_eq!(form_field("other=1", "message").expect("decode"), "");
        assert!(form_field("message=%FF", "message").is_err());
    }

    #[test]
    fn formats_error_summary_without_credentials() {
        let summary = error_summary(&ChatError::Status(500, "boom".to_string()));
        assert!(summary.contains("500"));
        assert!(summary.contains("boom"));
    }
}
