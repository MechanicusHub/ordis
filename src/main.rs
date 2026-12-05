use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use chrono::{DateTime, Local, Utc};

use ordis::args::{self, Action, Args, SessionArg};
use ordis::chat::Client;
use ordis::session::{summarize, Role, Session, Turn};
use ordis::settings::{self, ProviderOptions};
use ordis::store::{Entry, Store};

fn main() -> ExitCode {
    let parsed = match args::parse(std::env::args().skip(1)) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("ordis: {}", message);
            eprint!("{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    if parsed.help {
        print!("{}", args::USAGE);
        return ExitCode::SUCCESS;
    }
    if parsed.version {
        println!("ordis {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match run(&parsed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            eprintln!("ordis: {}", message);
            ExitCode::from(2)
        }
        Err(Failure::Runtime(message)) => {
            eprintln!("ordis: {}", message);
            ExitCode::FAILURE
        }
    }
}

enum Failure {
    Usage(String),
    Runtime(String),
}

fn run(parsed: &Args) -> Result<(), Failure> {
    let data_dir = settings::data_dir(parsed.data_dir.as_deref())
        .map_err(|error| Failure::Usage(error.to_string()))?;
    let store = Store::new(data_dir);
    store
        .ensure_dir()
        .map_err(|error| Failure::Runtime(error.to_string()))?;
    match parsed.action {
        Action::Ask => ask(parsed, &store),
        Action::List => list(parsed, &store),
        Action::Show => show(parsed, &store),
        Action::Delete => delete(parsed, &store),
    }
}

fn ask(parsed: &Args, store: &Store) -> Result<(), Failure> {
    let prompt = resolve_prompt(parsed)?;
    let resolved = settings::provider(&ProviderOptions {
        base_url: parsed.base_url.as_deref(),
        model: parsed.model.as_deref(),
        system_prompt: parsed.system_prompt.as_deref(),
        timeout: parsed.timeout.as_deref(),
    })
    .map_err(|error| Failure::Usage(error.to_string()))?;
    let client = Client::new(resolved.provider, resolved.timeout_secs);
    let system_prompt = resolved.system_prompt.as_deref();

    match &parsed.session {
        SessionArg::Absent => {
            let answer = client
                .complete(&[], &prompt, system_prompt)
                .map_err(|error| Failure::Runtime(error.to_string()))?;
            print_answer(&answer);
            Ok(())
        }
        SessionArg::New => {
            let (id, mut session) = store
                .create(&prompt)
                .map_err(|error| Failure::Runtime(error.to_string()))?;
            let answer = client
                .complete(&session.turns, &prompt, system_prompt)
                .map_err(|error| Failure::Runtime(error.to_string()))?;
            push_exchange(&mut session, &prompt, &answer);
            store
                .save(&id, &session)
                .map_err(|error| Failure::Runtime(error.to_string()))?;
            eprintln!("ordis: new session {} ({})", id, session.meta.summary);
            print_answer(&answer);
            Ok(())
        }
        SessionArg::Specified(selector) => {
            let id = store
                .resolve(selector)
                .map_err(|error| Failure::Runtime(error.to_string()))?;
            let mut session = store
                .load(&id)
                .map_err(|error| Failure::Runtime(error.to_string()))?
                .ok_or_else(|| Failure::Runtime(format!("session not found: {}", id)))?;
            let answer = client
                .complete(&session.turns, &prompt, system_prompt)
                .map_err(|error| Failure::Runtime(error.to_string()))?;
            push_exchange(&mut session, &prompt, &answer);
            if session.meta.summary.is_empty() {
                session.meta.summary = summarize(&prompt);
            }
            store
                .save(&id, &session)
                .map_err(|error| Failure::Runtime(error.to_string()))?;
            print_answer(&answer);
            Ok(())
        }
    }
}

fn resolve_prompt(parsed: &Args) -> Result<String, Failure> {
    let raw = match &parsed.prompt {
        Some(prompt) => prompt.clone(),
        None => {
            if io::stdin().is_terminal() {
                return Err(Failure::Usage(
                    "no prompt given; use --prompt or pipe text on stdin".to_string(),
                ));
            }
            let mut buffer = String::new();
            io::stdin()
                .read_to_string(&mut buffer)
                .map_err(|error| Failure::Runtime(format!("cannot read stdin: {}", error)))?;
            buffer
        }
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Failure::Usage("prompt is empty".to_string()));
    }
    Ok(trimmed.to_string())
}

fn push_exchange(session: &mut Session, prompt: &str, answer: &str) {
    session.turns.push(Turn {
        role: Role::User,
        content: prompt.to_string(),
    });
    session.turns.push(Turn {
        role: Role::Assistant,
        content: answer.to_string(),
    });
}

fn print_answer(answer: &str) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(answer.as_bytes());
    if !answer.ends_with('\n') {
        let _ = out.write_all(b"\n");
    }
    let _ = out.flush();
}

fn list(parsed: &Args, store: &Store) -> Result<(), Failure> {
    let entries = store
        .list()
        .map_err(|error| Failure::Runtime(error.to_string()))?;
    let mut out = io::stdout().lock();
    for (position, entry) in entries.iter().enumerate() {
        let index = (position + 1).to_string();
        let time = format_local(entry.effective_time());
        let summary = entry_summary(entry);
        let index = colorize(&index, "36", parsed.color);
        let time = colorize(&time, "2", parsed.color);
        writeln!(out, "{}\t{}\t{}", index, time, summary)
            .map_err(|error| Failure::Runtime(error.to_string()))?;
    }
    Ok(())
}

fn show(parsed: &Args, store: &Store) -> Result<(), Failure> {
    let selector = required_session(parsed)?;
    let id = store
        .resolve(selector)
        .map_err(|error| Failure::Runtime(error.to_string()))?;
    let session = store
        .load(&id)
        .map_err(|error| Failure::Runtime(error.to_string()))?
        .ok_or_else(|| Failure::Runtime(format!("session not found: {}", id)))?;
    let mut out = io::stdout().lock();
    for turn in &session.turns {
        writeln!(out, "{}", turn.role.marker())
            .map_err(|error| Failure::Runtime(error.to_string()))?;
        out.write_all(turn.content.as_bytes())
            .map_err(|error| Failure::Runtime(error.to_string()))?;
        if !turn.content.ends_with('\n') {
            out.write_all(b"\n")
                .map_err(|error| Failure::Runtime(error.to_string()))?;
        }
    }
    Ok(())
}

fn delete(parsed: &Args, store: &Store) -> Result<(), Failure> {
    let selector = required_session(parsed)?;
    let entries = store
        .list()
        .map_err(|error| Failure::Runtime(error.to_string()))?;
    let id = store
        .resolve(selector)
        .map_err(|error| Failure::Runtime(error.to_string()))?;

    if let Some(entry) = entries.iter().find(|entry| entry.id == id) {
        let index = entries
            .iter()
            .position(|item| item.id == id)
            .map(|position| position + 1);
        let label = match index {
            Some(index) => format!("#{} {}", index, entry.id),
            None => entry.id.clone(),
        };
        eprintln!("session {}", label);
        eprintln!("  created: {}", format_local(entry.effective_time()));
        eprintln!("  summary: {}", entry_summary(entry));
    }

    if !parsed.yes {
        if !io::stdin().is_terminal() {
            return Err(Failure::Usage(
                "refusing to delete without --yes when stdin is not a terminal".to_string(),
            ));
        }
        eprint!("delete this session? [y/N] ");
        io::stderr()
            .flush()
            .map_err(|error| Failure::Runtime(error.to_string()))?;
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|error| Failure::Runtime(error.to_string()))?;
        let confirmed = matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes");
        if !confirmed {
            eprintln!("aborted");
            return Ok(());
        }
    }

    let removed = store
        .delete(&id)
        .map_err(|error| Failure::Runtime(error.to_string()))?;
    if removed {
        eprintln!("deleted {}", id);
        Ok(())
    } else {
        Err(Failure::Runtime(format!("session not found: {}", id)))
    }
}

fn required_session(parsed: &Args) -> Result<&str, Failure> {
    match &parsed.session {
        SessionArg::Specified(value) => Ok(value),
        _ => Err(Failure::Usage(
            "this action requires --session <ID|INDEX>".to_string(),
        )),
    }
}

fn entry_summary(entry: &Entry) -> String {
    if entry.broken {
        "<unreadable>".to_string()
    } else if entry.summary.is_empty() {
        "(empty)".to_string()
    } else {
        entry.summary.clone()
    }
}

fn format_local(timestamp: DateTime<Utc>) -> String {
    timestamp
        .with_timezone(&Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

fn colorize(text: &str, code: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[{}m{}\x1b[0m", code, text)
    } else {
        text.to_string()
    }
}
