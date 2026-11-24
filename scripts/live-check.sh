#!/usr/bin/env bash
set -euo pipefail

base="${1:-http://127.0.0.1:8080}"
data_dir="${2:-${XDG_DATA_HOME:-$HOME/.local/share}/folio-chat/sessions}"

location=$(curl -sS -o /dev/null -w '%{redirect_url}' "$base/")
if [[ -z "$location" ]]; then
  echo "error: no redirect from $base/" >&2
  exit 1
fi

session_id="${location##*/}"
if [[ ! "$session_id" =~ ^[0-9a-f]{32}$ ]]; then
  echo "error: unexpected session id in $location" >&2
  exit 1
fi

question="Reply with the single word pong and nothing else."
status=$(curl -sS -o /dev/null -w '%{http_code}' -X POST \
  --data-urlencode "message=$question" "$base/chat/$session_id")
if [[ "$status" != "303" ]]; then
  echo "error: expected HTTP 303 from the form post, got $status" >&2
  exit 1
fi

page=$(curl -sS "$base/chat/$session_id")
if [[ "${page,,}" != *pong* ]]; then
  echo "error: the answer was not found on the session page" >&2
  exit 1
fi

file="$data_dir/$session_id.md"
echo "session: $session_id"
echo "page: $base/chat/$session_id"
if [[ -f "$file" ]]; then
  echo "file: $file"
else
  echo "warning: session file not found at $file" >&2
  echo "warning: pass the data directory as the second argument if it is not the default" >&2
fi
echo "live check passed"
