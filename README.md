# ordis

A minimal command-line AI chat client written in Rust.

`ordis` talks to an OpenAI-compatible chat endpoint and stores each conversation
as a plain-text file. There is no server, no database, no configuration file and
no front end. Behaviour is controlled by environment variables and options.

## Build

```bash
cargo build --release
```

The binary is `target/release/ordis`.

## Install

```bash
cargo build --release
install -Dm700 target/release/ordis "$HOME/.local/bin/ordis"
```

## Configure

Configuration comes from the environment and from options. Options take
precedence over the environment, which takes precedence over defaults. Empty
values are treated as unset. Values are passed through without format checks.

| Variable | Option | Required | Default |
|---|---|---|---|
| `ORDIS_API_KEY` | none | ask only | none |
| `ORDIS_BASE_URL` | `--base-url` | ask only | none |
| `ORDIS_MODEL` | `--model` | ask only | none |
| `ORDIS_SYSTEM_PROMPT` | `--system-prompt` | no | none |
| `ORDIS_TIMEOUT` | `--timeout` | no | `120` |
| `ORDIS_DATA_DIR` | `--data-dir` | no | `${XDG_DATA_HOME}/ordis/sessions` |

`ORDIS_API_KEY` is read from the environment only. Put it in your shell
environment or a secret manager rather than on the command line, where it would
be visible in process listings and shell history.

`list`, `show` and `delete` only need the session directory. The provider
variables are required only by `ask`.

## Usage

```bash
ordis -p "hello"                  # Ask once, do not persist
ordis -p "hello" -s               # Ask once and start a new session
ordis -p "hello" -s <ID|INDEX>    # Continue an existing session
ordis list                        # List sessions
ordis -s <ID|INDEX> show          # Print a transcript
ordis -s <ID|INDEX> delete        # Delete a session
```

The command shape is `ordis [OPTIONS] ACTION`. When the action is omitted, the
command asks a question.

- `-p, --prompt <TEXT>`: question text. When omitted and stdin is piped, the
  whole stdin is used as the question.
- `-s, --session [ID|INDEX]`: session selector. Without a value it starts a new
  session; `show` and `delete` require a value.
- `--base-url`, `--model`, `--system-prompt`, `--timeout`, `--data-dir`:
  override the matching environment variable.
- `-y, --yes`: skip the delete confirmation.
- `--color`: enable ANSI colors. Output is plain by default.

Answers are printed to stdout as-is. Session notices and errors go to stderr.

A typical setup looks like this:

```bash
export ORDIS_BASE_URL="https://api.deepseek.com"
export ORDIS_MODEL="deepseek-chat"
export ORDIS_API_KEY="..."
```

## Sessions

Each session is one file in `data_dir`, and the file name is the session id.
The file starts with two header lines, then alternating turns marked by `❯`
(user) and `❮` (ordis):

```
created: 2026-12-05T10:00:00Z
summary: hello

❯
hello
❮
hi
```

`list` sorts sessions by their `created` header (oldest first) and shows a
1-based index. The index is recomputed from the current directory, so it shifts
after a deletion; use the file name when a stable reference is needed. Both
forms are accepted by `--session`.

Content lines that start with `\`, or that equal a turn marker, are written with
an extra leading `\`, so any content round-trips unchanged. Writes are atomic
(temp file, fsync, rename).

## Test

```bash
cargo test
```

Tests are offline. Unit tests cover the session format, the store and settings
resolution. Integration tests start a small mock provider and exercise the
built binary through environment variables and options.
