use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use folio_chat::config;
use folio_chat::web::{self, App};
use tiny_http::Server;

const USAGE: &str = "usage: folio-chat [--config PATH] [--listen ADDR]

Options:
  --config PATH   Path to the TOML configuration file.
  --listen ADDR   Listen address, overrides the listen key in the config.
  -h, --help      Print this help text.

Configuration lookup order: --config, FOLIO_CHAT_CONFIG,
${XDG_CONFIG_HOME}/folio-chat/config.toml.
";

#[derive(Default)]
struct Cli {
    config: Option<PathBuf>,
    listen: Option<String>,
    help: bool,
}

fn main() -> ExitCode {
    let cli = match parse_args(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(message) => {
            eprintln!("folio-chat: {}", message);
            eprint!("{}", USAGE);
            return ExitCode::from(2);
        }
    };
    if cli.help {
        print!("{}", USAGE);
        return ExitCode::SUCCESS;
    }
    let settings = match config::load(cli.config.as_deref(), cli.listen.as_deref()) {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("folio-chat: {}", error);
            return ExitCode::from(2);
        }
    };
    let app = match App::new(settings) {
        Ok(app) => Arc::new(app),
        Err(error) => {
            eprintln!("folio-chat: {}", error);
            return ExitCode::FAILURE;
        }
    };
    let server = match Server::http(&app.settings.listen) {
        Ok(server) => server,
        Err(error) => {
            eprintln!(
                "folio-chat: cannot listen on {}: {}",
                app.settings.listen, error
            );
            return ExitCode::FAILURE;
        }
    };
    println!(
        "folio-chat listening on http://{} with provider {} and model {}",
        app.settings.listen,
        app.settings.provider.name.as_str(),
        app.settings.provider.model
    );
    web::serve(server, app);
    ExitCode::SUCCESS
}

fn parse_args<I: Iterator<Item = String>>(mut args: I) -> Result<Cli, String> {
    let mut cli = Cli::default();
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--config" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--config requires a path".to_string())?;
                cli.config = Some(PathBuf::from(value));
            }
            "--listen" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--listen requires an address".to_string())?;
                cli.listen = Some(value);
            }
            "-h" | "--help" => cli.help = true,
            other => return Err(format!("unknown argument: {}", other)),
        }
    }
    Ok(cli)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Result<Cli, String> {
        parse_args(values.iter().map(|value| value.to_string()))
    }

    #[test]
    fn parses_config_and_listen() {
        let cli = args(&["--config", "/tmp/x.toml", "--listen", "127.0.0.1:9"]).expect("parse");
        assert_eq!(cli.config, Some(PathBuf::from("/tmp/x.toml")));
        assert_eq!(cli.listen.as_deref(), Some("127.0.0.1:9"));
    }

    #[test]
    fn rejects_unknown_arguments() {
        assert!(args(&["--nope"]).is_err());
        assert!(args(&["--config"]).is_err());
        assert!(args(&["--listen"]).is_err());
    }

    #[test]
    fn accepts_help_flags() {
        assert!(args(&["--help"]).expect("parse").help);
        assert!(args(&["-h"]).expect("parse").help);
    }
}
