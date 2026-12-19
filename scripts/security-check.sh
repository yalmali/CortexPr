#!/usr/bin/env bash
# Cortex local security gate. Runs dependency audits, format/lint, adversarial
# security tests, frontend dangerous-sink scan, Tauri CSP/capability checks and
# a tracked-file secret scan. Read-only: uses no real user config or DB.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
if [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi

section() { printf '\n== %s ==\n' "$1"; }

section "1/7 fmt + clippy"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

section "2/7 cargo audit"
cargo audit

section "3/7 npm audit (production deps)"
npm --prefix apps/desktop audit --omit=dev

section "4/7 adversarial security test suite"
cargo test -p cortex-core --test security

section "5/7 frontend dangerous-sink scan"
if rg -n "dangerouslySetInnerHTML|innerHTML\s*=|eval\(|new Function\(|document\.write\(|window\.open\(" apps/desktop/src --glob '!mock.ts'; then
  echo "ERROR: dangerous frontend sink found" >&2
  exit 1
fi
if rg -n "javascript:" apps/desktop/src --glob '!mock.ts'; then
  echo "ERROR: javascript: URL usage found" >&2
  exit 1
fi
echo "no dangerous frontend sinks"

section "6/7 Tauri CSP + capability allowlist"
python3 - <<'PY'
import json, pathlib, sys
conf = json.loads(pathlib.Path("crates/gui/tauri.conf.json").read_text())
csp = conf["app"]["security"]["csp"]
required = ["default-src 'self'", "script-src 'self'", "object-src 'none'", "base-uri 'self'", "frame-ancestors 'none'"]
missing = [x for x in required if x not in csp]
bad = [x for x in ["unsafe-eval", "unsafe-inline'"] if x in csp and not (x == "unsafe-inline'" and "style-src" in csp)]
if missing:
    sys.exit(f"CSP missing directives: {missing}")
if "script-src 'self' 'unsafe-inline'" in csp or "unsafe-eval" in csp:
    sys.exit(f"CSP too permissive: {csp}")
caps = list(pathlib.Path("crates/gui/capabilities").glob("*.json"))
if not caps:
    sys.exit("no Tauri capability files found")
for cap_path in caps:
    cap = json.loads(cap_path.read_text())
    perms = cap.get("permissions", [])
    if perms != ["core:default"]:
        sys.exit(f"unexpected Tauri permissions in {cap_path}: {perms}")
    if cap.get("windows") != ["main"]:
        sys.exit(f"unexpected Tauri windows in {cap_path}: {cap.get('windows')}")
print("CSP strict (style-src inline only) and capability is core:default on main window")
PY
# Ensure no shell/fs/http Tauri plugins are linked.
if rg -n "tauri-plugin-(shell|fs|http|process)|@tauri-apps/plugin-(shell|fs|http|process)" crates apps/desktop/package.json apps/desktop/src; then
  echo "ERROR: unexpected Tauri plugin dependency" >&2
  exit 1
fi

section "7/7 tracked-file secret scan (excludes intentional redaction/test fixtures)"
if rg -nI "(sk-[A-Za-z0-9_-]{20,}|ghp_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16}|BEGIN (RSA |EC |OPENSSH )?PRIVATE KEY|-----BEGIN [A-Z ]*PRIVATE KEY-----)" . \
  -g '!crates/core/src/redact.rs' -g '!**/tests/**' -g '!apps/desktop/src/mock.ts' -g '!docs/**' -g '!*.md' -g '!target/**' -g '!**/node_modules/**' -g '!**/dist/**'; then
  echo "ERROR: secret-like token found in source" >&2
  exit 1
fi
echo "no secret-like tokens outside intentional fixtures"

echo
echo "security gate: PASS"
