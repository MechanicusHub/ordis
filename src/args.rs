use std::iter::Peekable;
use std::path::PathBuf;

pub const USAGE: &str = "\
ordis [OPTIONS] ACTION

A minimal command-line AI chat client.

Actions:
  list                     List sessions.
  show                     Print a session transcript.
  delete                   Delete a session.
  (omitted)                Ask a question.

Options:
  -p, --prompt <TEXT>      Question text. Reads stdin when omitted and piped.
  -s, --session [ID|INDEX] Select a session. Omit the value to start a new one.
      --base-url <URL>     Provider endpoint. Falls back to ORDIS_BASE_URL.
      --model <NAME>       Model name. Falls back to ORDIS_MODEL.
      --system-prompt <TEXT>
                           System prompt. Falls back to ORDIS_SYSTEM_PROMPT.
      --timeout <SECONDS>  Request timeout. Falls back to ORDIS_TIMEOUT.
      --data-dir <PATH>    Session directory. Falls back to ORDIS_DATA_DIR.
  -y, --yes                Skip the delete confirmation.
      --color              Enable ANSI colors.
  -h, --help               Print this help text.
  -V, --version            Print the version.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Ask,
    List,
    Show,
    Delete,
}

impl Action {
    fn from_name(name: &str) -> Option<Action> {
        match name {
            "list" => Some(Action::List),
            "show" => Some(Action::Show),
            "delete" => Some(Action::Delete),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionArg {
    Absent,
    New,
    Specified(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub action: Action,
    pub prompt: Option<String>,
    pub session: SessionArg,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub system_prompt: Option<String>,
    pub timeout: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub yes: bool,
    pub color: bool,
    pub help: bool,
    pub version: bool,
}

impl Default for Args {
    fn default() -> Args {
        Args {
            action: Action::Ask,
            prompt: None,
            session: SessionArg::Absent,
            base_url: None,
            model: None,
            system_prompt: None,
            timeout: None,
            data_dir: None,
            yes: false,
            color: false,
            help: false,
            version: false,
        }
    }
}

pub fn parse<I: Iterator<Item = String>>(tokens: I) -> Result<Args, String> {
    let mut args = Args::default();
    let mut tokens = tokens.peekable();
    let mut action_seen = false;

    while let Some(token) = tokens.next() {
        if action_seen {
            return Err(format!("unexpected argument: {}", token));
        }
        if let Some(value) = token.strip_prefix("--prompt=") {
            args.prompt = Some(value.to_string());
            continue;
        }
        if let Some(value) = token.strip_prefix("--session=") {
            args.session = if value.is_empty() {
                SessionArg::New
            } else {
                SessionArg::Specified(value.to_string())
            };
            continue;
        }
        if let Some(value) = token.strip_prefix("--base-url=") {
            args.base_url = Some(value.to_string());
            continue;
        }
        if let Some(value) = token.strip_prefix("--model=") {
            args.model = Some(value.to_string());
            continue;
        }
        if let Some(value) = token.strip_prefix("--system-prompt=") {
            args.system_prompt = Some(value.to_string());
            continue;
        }
        if let Some(value) = token.strip_prefix("--timeout=") {
            args.timeout = Some(value.to_string());
            continue;
        }
        if let Some(value) = token.strip_prefix("--data-dir=") {
            args.data_dir = Some(PathBuf::from(value));
            continue;
        }
        match token.as_str() {
            "-h" | "--help" => args.help = true,
            "-V" | "--version" => args.version = true,
            "--color" => args.color = true,
            "-y" | "--yes" => args.yes = true,
            "-p" | "--prompt" => {
                let value = tokens
                    .next()
                    .ok_or_else(|| format!("{} requires a value", token))?;
                args.prompt = Some(value);
            }
            "-s" | "--session" => {
                args.session = take_session_value(&mut tokens);
            }
            "--base-url" => args.base_url = Some(take_value(&mut tokens, token)?),
            "--model" => args.model = Some(take_value(&mut tokens, token)?),
            "--system-prompt" => args.system_prompt = Some(take_value(&mut tokens, token)?),
            "--timeout" => args.timeout = Some(take_value(&mut tokens, token)?),
            "--data-dir" => args.data_dir = Some(PathBuf::from(take_value(&mut tokens, token)?)),
            _ if token.starts_with('-') && token != "-" => {
                return Err(format!("unknown option: {}", token));
            }
            _ => {
                let action = Action::from_name(&token)
                    .ok_or_else(|| format!("unknown action: {}", token))?;
                args.action = action;
                action_seen = true;
            }
        }
    }

    Ok(args)
}

fn take_value<I: Iterator<Item = String>>(
    tokens: &mut Peekable<I>,
    option: String,
) -> Result<String, String> {
    tokens
        .next()
        .ok_or_else(|| format!("{} requires a value", option))
}

fn take_session_value<I: Iterator<Item = String>>(tokens: &mut Peekable<I>) -> SessionArg {
    let is_value = match tokens.peek() {
        Some(next) => !next.starts_with('-') && Action::from_name(next).is_none(),
        None => false,
    };
    if is_value {
        SessionArg::Specified(tokens.next().expect("peeked value"))
    } else {
        SessionArg::New
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Result<Args, String> {
        parse(values.iter().map(|value| value.to_string()))
    }

    #[test]
    fn defaults_to_ask() {
        let parsed = args(&["-p", "hello"]).expect("parse");
        assert_eq!(parsed.action, Action::Ask);
        assert_eq!(parsed.prompt.as_deref(), Some("hello"));
        assert_eq!(parsed.session, SessionArg::Absent);
    }

    #[test]
    fn parses_session_variants() {
        assert_eq!(
            args(&["-p", "hi", "-s"]).expect("parse").session,
            SessionArg::New
        );
        assert_eq!(
            args(&["-p", "hi", "-s", "3"]).expect("parse").session,
            SessionArg::Specified("3".to_string())
        );
        assert_eq!(
            args(&["--session=abc"]).expect("parse").session,
            SessionArg::Specified("abc".to_string())
        );
        assert_eq!(
            args(&["--session="]).expect("parse").session,
            SessionArg::New
        );
    }

    #[test]
    fn parses_actions_with_options_first() {
        let parsed = args(&["-s", "3", "-y", "delete"]).expect("parse");
        assert_eq!(parsed.action, Action::Delete);
        assert_eq!(parsed.session, SessionArg::Specified("3".to_string()));
        assert!(parsed.yes);
    }

    #[test]
    fn treats_action_as_session_boundary() {
        let parsed = args(&["-s", "list"]).expect("parse");
        assert_eq!(parsed.action, Action::List);
        assert_eq!(parsed.session, SessionArg::New);
    }

    #[test]
    fn parses_provider_options() {
        let parsed = args(&[
            "--base-url",
            "https://example.test",
            "--model",
            "m",
            "--system-prompt",
            "be brief",
            "--timeout",
            "30",
            "--data-dir",
            "/tmp/sessions",
            "-p",
            "hi",
        ])
        .expect("parse");
        assert_eq!(parsed.base_url.as_deref(), Some("https://example.test"));
        assert_eq!(parsed.model.as_deref(), Some("m"));
        assert_eq!(parsed.system_prompt.as_deref(), Some("be brief"));
        assert_eq!(parsed.timeout.as_deref(), Some("30"));
        assert_eq!(parsed.data_dir, Some(PathBuf::from("/tmp/sessions")));
    }

    #[test]
    fn rejects_unknown_tokens() {
        assert!(args(&["--nope"]).is_err());
        assert!(args(&["--prompt"]).is_err());
        assert!(args(&["--base-url"]).is_err());
        assert!(args(&["--timeout"]).is_err());
        assert!(args(&["bogus"]).is_err());
    }

    #[test]
    fn rejects_arguments_after_action() {
        assert!(args(&["list", "-s", "3"]).is_err());
        assert!(args(&["list", "show"]).is_err());
    }

    #[test]
    fn parses_long_equals_forms() {
        let parsed = args(&[
            "--prompt=hello world",
            "--model=m",
            "--base-url=https://example.test",
            "--color",
        ])
        .expect("parse");
        assert_eq!(parsed.prompt.as_deref(), Some("hello world"));
        assert_eq!(parsed.model.as_deref(), Some("m"));
        assert_eq!(parsed.base_url.as_deref(), Some("https://example.test"));
        assert!(parsed.color);
    }
}
