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
  -c, --config <PATH>      Configuration file path.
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
    pub config: Option<PathBuf>,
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
            config: None,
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
        if let Some(value) = token.strip_prefix("--config=") {
            args.config = Some(PathBuf::from(value));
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
            "-c" | "--config" => {
                let value = tokens
                    .next()
                    .ok_or_else(|| format!("{} requires a value", token))?;
                args.config = Some(PathBuf::from(value));
            }
            "-s" | "--session" => {
                args.session = take_session_value(&mut tokens);
            }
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
    fn rejects_unknown_tokens() {
        assert!(args(&["--nope"]).is_err());
        assert!(args(&["--prompt"]).is_err());
        assert!(args(&["--config"]).is_err());
        assert!(args(&["bogus"]).is_err());
    }

    #[test]
    fn rejects_arguments_after_action() {
        assert!(args(&["list", "-s", "3"]).is_err());
        assert!(args(&["list", "show"]).is_err());
    }

    #[test]
    fn parses_long_equals_forms() {
        let parsed = args(&["--prompt=hello world", "--color"]).expect("parse");
        assert_eq!(parsed.prompt.as_deref(), Some("hello world"));
        assert!(parsed.color);
    }
}
