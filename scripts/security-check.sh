#!/usr/bin/env bash
# Cortex local security gate. Runs dependency audits, format/lint, adversarial
# security tests, frontend dangerous-sink scan, Tauri CSP/capability checks and
# a tracked-file secret scan. Read-only: uses no real user config or DB.
# Usage: security-check.sh [quick]   "quick" runs the fast repo checks (5-8)
# only — no network, no cargo — and is wired into CI as the fast gate job.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
if [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi
QUICK="${1:-}"

# A missing or failing scanner must never look like a clean result.
if ! command -v rg >/dev/null 2>&1; then
  echo "ERROR: ripgrep (rg) is required for the source scans; install it first" >&2
  exit 1
fi
# scan <error message> <rg args...>: rg exits 0 on a match, 1 on none, 2 on error.
scan() {
  local message="$1" code=0
  shift
  rg "$@" || code=$?
  case "$code" in
    0) echo "ERROR: $message" >&2; exit 1 ;;
    1) ;;
    *) echo "ERROR: scan could not run (rg exit $code): $message" >&2; exit 1 ;;
  esac
}

section() { printf '\n== %s ==\n' "$1"; }

if [ "$QUICK" != "quick" ]; then
section "1/8 fmt + clippy"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

section "2/8 cargo audit"
cargo audit

section "3/8 npm audit (production deps)"
npm --prefix apps/desktop audit --omit=dev

section "4/8 adversarial security test suite"
cargo test -p cortex-core --test security
fi

section "5/8 frontend dangerous-sink scan"
scan "dangerous frontend sink found" --hidden -n "dangerouslySetInnerHTML|innerHTML\s*=|eval\(|new Function\(|document\.write\(|window\.open\(" apps/desktop/src --glob '!mock.ts'
scan "javascript: URL usage found" --hidden -n "javascript:" apps/desktop/src --glob '!mock.ts'
echo "no dangerous frontend sinks"

section "6/8 Tauri CSP + capability allowlist"
python3 - <<'PY'
import json, pathlib, sys
conf = json.loads(pathlib.Path("crates/gui/tauri.conf.json").read_text())
csp = conf["app"]["security"]["csp"]
required = ["default-src 'self'", "script-src 'self'", "object-src 'none'", "base-uri 'self'", "frame-ancestors 'none'"]
missing = [x for x in required if x not in csp]
if missing:
    sys.exit(f"CSP missing directives: {missing}")
names = [d.split()[0] for d in csp.split(";") if d.strip()]
if len(names) != len(set(names)):
    sys.exit(f"CSP names a directive twice, browsers use the first: {csp}")
directives = {d.split()[0]: d.split()[1:] for d in csp.split(";") if d.strip()}
if directives["script-src"] != ["'self'"] or "unsafe-eval" in csp:
    sys.exit(f"CSP too permissive: {csp}")
remote = [s for d in directives.values() for s in d
          if not s.startswith("'") and s not in ("data:", "blob:", "ipc:", "tauri:", "asset:", "http://ipc.localhost", "http://tauri.localhost")]
if remote:
    sys.exit(f"CSP allows remote origins: {remote}")
caps = list(pathlib.Path("crates/gui/capabilities").glob("*.json"))
if not caps:
    sys.exit("no Tauri capability files found")
# desktop_gate contract (see crates/core/tests/desktop_gate.rs): core:default
# plus exactly one `allow-<command>` (kebab-case) per registered command in
# crates/gui/commands.txt. No other permission namespaces (no shell/fs/http...).
cmds = {c.strip().replace("_", "-")
        for c in pathlib.Path("crates/gui/commands.txt").read_text().splitlines()
        if c.strip() and not c.strip().startswith("#")}
if not cmds:
    sys.exit("crates/gui/commands.txt is empty")
for cap_path in caps:
    cap = json.loads(cap_path.read_text())
    perms = cap.get("permissions", [])
    if len(perms) != len(set(perms)):
        dupes = sorted({p for p in perms if perms.count(p) > 1})
        sys.exit(f"duplicate permissions in {cap_path}: {dupes}")
    if perms.count("core:default") != 1:
        sys.exit(f"core:default must be present exactly once in {cap_path}: {perms}")
    allow = {p[len("allow-"):] for p in perms if p.startswith("allow-")}
    others = [p for p in perms if p != "core:default" and not p.startswith("allow-")]
    if others:
        sys.exit(f"unexpected permission namespaces in {cap_path}: {others}")
    if allow != cmds:
        sys.exit(
            f"capability allow-* drift in {cap_path}: "
            f"missing={sorted(cmds - allow)} extra={sorted(allow - cmds)}"
        )
    if cap.get("windows") != ["main"]:
        sys.exit(f"unexpected Tauri windows in {cap_path}: {cap.get('windows')}")
print(f"CSP strict (style-src inline only); capabilities = core:default + exactly the "
      f"{len(cmds)} allow-* commands on the main window")
PY
# Ensure no shell/fs/http Tauri plugins are linked. (desktop_gate.rs is exempt:
# it *lists* the forbidden names as negative assertions; it has no dependencies.)
scan "unexpected Tauri plugin dependency" -n "tauri-plugin-(shell|fs|http|process)|@tauri-apps/plugin-(shell|fs|http|process)" crates apps/desktop/package.json apps/desktop/src --glob '!crates/core/tests/desktop_gate.rs'

section "7/8 tracked-file secret scan (excludes intentional redaction/test fixtures)"
scan "secret-like token found in source" -nI --hidden "(sk-[A-Za-z0-9_-]{20,}|ghp_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16}|BEGIN (RSA |EC |OPENSSH )?PRIVATE KEY|-----BEGIN [A-Z ]*PRIVATE KEY-----)" . \
  -g '!.git/**' -g '!crates/core/src/redact.rs' -g '!**/tests/**' -g '!apps/desktop/src/mock.ts' -g '!docs/**' -g '!*.md' -g '!target/**' -g '!**/node_modules/**' -g '!**/dist/**'
echo "no secret-like tokens outside intentional fixtures"

section "8/8 zizmor workflow audit (optional, never a false pass)"
ZIZMOR="$(command -v zizmor || true)"
if [ -z "$ZIZMOR" ] && [ -x "$HOME/.local/bin/zizmor" ]; then ZIZMOR="$HOME/.local/bin/zizmor"; fi
if [ -z "$ZIZMOR" ] && [ -x "$HOME/.venvs/zizmor/bin/zizmor" ]; then ZIZMOR="$HOME/.venvs/zizmor/bin/zizmor"; fi
if [ -n "$ZIZMOR" ]; then
  "$ZIZMOR" --format plain .github/workflows
  echo "zizmor audit ran: $ZIZMOR"
else
  echo "skipped (zizmor not installed — CI 'workflows' job remains the authority; install with: python3 -m venv ~/.venvs/zizmor && ~/.venvs/zizmor/bin/pip install zizmor==1.33.1)"
fi

echo
echo "security gate: PASS"
