# ordis

A minimal command-line AI chat client written in Rust.

`ordis` talks to an OpenAI-compatible chat endpoint and stores each conversation
as a plain-text file. There is no server, no database and no front end.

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

```bash
mkdir -p "${XDG_CONFIG_HOME:-$HOME/.config}/ordis"
cp config.example.toml "${XDG_CONFIG_HOME:-$HOME/.config}/ordis/config.toml"
```

The configuration file is resolved in this order:

1. `--config PATH`
2. `ORDIS_CONFIG` (must be an absolute path)
3. `${XDG_CONFIG_HOME:-$HOME/.config}/ordis/config.toml`

Supported keys:

| Key | Default | Description |
|---|---|---|
| `active_provider` | none | `deepseek` or `openrouter` |
| `data_dir` | `${XDG_DATA_HOME}/ordis/sessions` | Session directory, absolute path |
| `deepseek.base_url` | `https://api.deepseek.com` | DeepSeek endpoint |
| `deepseek.model` | none | Required when active |
| `deepseek.api_key` | none | Required when active |
| `openrouter.base_url` | `https://openrouter.ai/api/v1` | OpenRouter endpoint |
| `openrouter.model` | none | Required when active |
| `openrouter.api_key` | none | Required when active |
| `chat.timeout_secs` | `120` | Request timeout, 1 to 600 |
| `chat.system_prompt` | none | Sent as a system message when present |

`base_url` must use https. `http` is allowed only for `127.0.0.1`, `localhost`
and `[::1]`, which is useful for local mocks.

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
- `-y, --yes`: skip the delete confirmation.
- `--color`: enable ANSI colors. Output is plain by default.

Answers are printed to stdout as-is. Session notices and errors go to stderr.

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

Tests are offline. Unit tests cover the session format, the store and config
validation. Integration tests start a small mock provider and exercise the
built binary.
