#!/usr/bin/env bash
# Prints the current numbers of docs/MEASUREMENTS.md and README.md again:
# where they were measured, how good the answers are, sizes and speed.
#
# Reads the repository and writes only to a temporary folder. No network and
# no real memory database.
#
# Usage: scripts/measure.sh [quality|sizes|speed]...    (default: all three)
#        CORTEX_BIN=PATH uses an existing release build instead of building one.

set -euo pipefail
export LC_ALL=C
cd "$(dirname "${BASH_SOURCE[0]}")/.."

case "${1:-}" in
  -h | --help) sed -n '2,9p' "scripts/measure.sh"; exit 0 ;;
esac
[ $# -gt 0 ] || set -- quality sizes speed
for part in "$@"; do
  case "$part" in
    quality | sizes | speed) ;;
    *) echo "measure: unknown part '$part' (quality, sizes, speed)" >&2; exit 2 ;;
  esac
done

target="${CARGO_TARGET_DIR:-target}"
bin="${CORTEX_BIN:-}"
if [ -z "$bin" ]; then
  cargo build --locked --release -p cortex-cli >&2
  bin="$target/release/cortex"
fi
bin="$(realpath "$bin")"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "# Measured $(date -u +%Y-%m-%dT%H:%MZ)"
echo "commit  : $(git rev-parse --short HEAD 2>/dev/null || echo unknown)$([ -z "$(git status --porcelain 2>/dev/null)" ] || echo ' + uncommitted changes')"
echo "system  : $(uname -srm)"
echo "cpu     : $(sed -n 's/^model name[^:]*: //p' /proc/cpuinfo 2>/dev/null | head -1)"
echo "rust    : $(rustc --version)"
echo "cortex  : $("$bin" --version)"

# One line per result; a failing test stops the script and shows its output.
evaluate() {
  local log="$tmp/$1.log"
  if ! cargo test --locked -p cortex-core --test "$1" -- --nocapture --test-threads=1 >"$log" 2>&1; then
    cat "$log" >&2
    exit 1
  fi
  echo
  echo "## $1"
  # The first line of a test follows its name on the same line.
  sed -E 's/^test [a-z0-9_:]+ \.\.\. //' "$log" |
    grep -vE '^(ok|running .*|test result.*|warning.*|)$|Compiling|Finished|Running|^    want |^    got ' || true
}

for part in "$@"; do
  case "$part" in
    quality)
      for name in heldout_eval retrieval_hard unrelated_questions code_search_eval; do
        evaluate "$name"
      done
      ;;
    sizes)
      echo
      echo "## sizes"
      echo "command line program: $(stat -c %s "$bin" 2>/dev/null || stat -f %z "$bin") bytes"
      mkdir "$tmp/project"
      printf '%s\n%s\n' \
        '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"measure","version":"1"}}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' |
        CORTEX_HOME="$tmp/home" "$bin" --project-dir "$tmp/project" mcp |
        python3 -c '
import json, sys
for line in sys.stdin:
    answer = json.loads(line)
    if answer.get("id") == 2:
        tools = answer["result"]["tools"]
        text = json.dumps(answer["result"], ensure_ascii=False, separators=(",", ":"))
        print(f"tool list, default settings: {len(tools)} tools, {len(text.encode())} bytes")
'
      echo "code index of this repository:"
      CORTEX_HOME="$tmp/home" "$bin" --project-dir "$PWD" code index | sed 's/^/  /'
      ;;
    speed)
      echo
      scripts/perf.sh --binary "$bin" --sizes 1000,10000 --runs 9 --code-files 200
      ;;
  esac
done
