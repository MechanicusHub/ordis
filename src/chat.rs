use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::Provider;
use crate::session::{Role, Turn};

const ERROR_BODY_LIMIT: usize = 800;

pub struct Client {
    provider: Provider,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(provider: Provider, timeout_secs: u64) -> Client {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(timeout_secs))
            .build();
        Client { provider, agent }
    }

    pub fn provider(&self) -> &Provider {
        &self.provider
    }

    pub fn complete(
        &self,
        history: &[Turn],
        user_message: &str,
        system_prompt: Option<&str>,
    ) -> Result<String, ChatError> {
        let url = format!(
            "{}/chat/completions",
            self.provider.base_url.trim_end_matches('/')
        );
        let messages = build_messages(history, user_message, system_prompt);
        let body = json!({
            "model": self.provider.model,
            "messages": messages,
        });
        let response = self
            .agent
            .post(&url)
            .set(
                "Authorization",
                &format!("Bearer {}", self.provider.api_key),
            )
            .send_json(body);
        match response {
            Ok(response) => match response.into_json::<ChatResponse>() {
                Ok(parsed) => {
                    let content = parsed
                        .choices
                        .first()
                        .and_then(|choice| choice.message.content.clone())
                        .unwrap_or_default();
                    if content.trim().is_empty() {
                        Err(ChatError::Empty)
                    } else {
                        Ok(content)
                    }
                }
                Err(error) => Err(ChatError::Decode(error.to_string())),
            },
            Err(ureq::Error::Status(status, response)) => {
                let body = response.into_string().unwrap_or_default();
                Err(ChatError::Status(status, truncate(&body, ERROR_BODY_LIMIT)))
            }
            Err(ureq::Error::Transport(error)) => Err(ChatError::Request(error.to_string())),
        }
    }
}

#[derive(Debug)]
pub enum ChatError {
    Request(String),
    Status(u16, String),
    Decode(String),
    Empty,
}

impl fmt::Display for ChatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChatError::Request(message) => write!(f, "request failed: {}", message),
            ChatError::Status(status, body) => {
                write!(f, "provider returned HTTP {}: {}", status, body)
            }
            ChatError::Decode(message) => write!(f, "cannot decode provider response: {}", message),
            ChatError::Empty => f.write_str("provider returned an empty answer"),
        }
    }
}

impl std::error::Error for ChatError {}

fn build_messages(
    history: &[Turn],
    user_message: &str,
    system_prompt: Option<&str>,
) -> Vec<Value> {
    let mut messages = Vec::with_capacity(history.len() + 2);
    if let Some(prompt) = system_prompt {
        messages.push(json!({ "role": "system", "content": prompt }));
    }
    for turn in history {
        let role = match turn.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        messages.push(json!({ "role": role, "content": turn.content }));
    }
    messages.push(json!({ "role": "user", "content": user_message }));
    messages
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(limit).collect();
    truncated.push_str("...");
    truncated
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: Message,
}

#[derive(Debug, Deserialize)]
struct Message {
    content: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(role: Role, content: &str) -> Turn {
        Turn {
            role,
            content: content.to_string(),
        }
    }

    #[test]
    fn builds_messages_with_system_prompt_first() {
        let history = vec![turn(Role::User, "hello"), turn(Role::Assistant, "hi")];
        let messages = build_messages(&history, "next", Some("Be brief."));
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "Be brief.");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "hello");
        assert_eq!(messages[2]["role"], "assistant");
        assert_eq!(messages[3]["content"], "next");
    }

    #[test]
    fn omits_system_message_when_prompt_is_absent() {
        let messages = build_messages(&[], "hello", None);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["role"], "user");
    }

    #[test]
    fn truncates_on_character_boundaries() {
        let text = "答案答案答案答案答案";
        let truncated = truncate(text, 3);
        assert_eq!(truncated, "答案答...");
        assert_eq!(truncate("short", 10), "short");
    }

    #[test]
    fn formats_errors_without_api_key() {
        let error = ChatError::Status(401, "unauthorized".to_string());
        let message = error.to_string();
        assert!(message.contains("401"));
        assert!(!message.contains("Bearer"));
    }
}
