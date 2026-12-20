#!/usr/bin/env bash
# PERF-1 — reproducible Cortex performance harness.
#
# Builds a deterministic seeded corpus (1k/5k/25k nodes) in a throwaway
# CORTEX_HOME, then measures search/pack latency, database bytes per table,
# code-index timings and (optionally) the usage importer.
#
# Stdlib only: bash + python3 + sqlite3 CLI. No new Rust dependency, no network,
# no live user database (every path lives under a temp dir).
#
# Usage: scripts/perf.sh [--sizes 1000,5000,25000] [--runs 9] [--query "auth token cache"]
#                        [--code-files 200] [--usage-db PATH] [--binary PATH] [--keep]

set -euo pipefail

# Stable formatting/number parsing regardless of the user's locale (the
# Turkish locale uses ',' as the decimal separator, which breaks printf/awk).
export LC_ALL=C

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PY="${PYTHON:-python3}"
FIXTURE="$REPO_ROOT/scripts/perf_fixture.py"

SIZES="1000,5000,25000"
RUNS=9
QUERY="auth token cache"
CODE_FILES=200
CODE_CORPUS="1000,5000"
USAGE_DB=""
BINARY=""
KEEP=0
SELF_TEST=0

while [ $# -gt 0 ]; do
  case "$1" in
    --sizes) SIZES="$2"; shift 2 ;;
    --runs) RUNS="$2"; shift 2 ;;
    --query) QUERY="$2"; shift 2 ;;
    --code-files) CODE_FILES="$2"; shift 2 ;;
    --code-corpus) CODE_CORPUS="$2"; shift 2 ;;
    --usage-db) USAGE_DB="$2"; shift 2 ;;
    --binary) BINARY="$2"; shift 2 ;;
    --keep) KEEP=1; shift ;;
    --self-test) SELF_TEST=1; shift ;;
    -h|--help) sed -n '2,14p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "perf: unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ "$SELF_TEST" = "1" ]; then
  SIZES=50
  RUNS=3
  CODE_FILES=5
  CODE_CORPUS=20
fi

BINARY="${BINARY:-$REPO_ROOT/target/release/cortex}"
if [ ! -x "$BINARY" ]; then
  echo "perf: release binary not found: $BINARY (build it first)" >&2
  exit 2
fi

TMP_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/cortex-perf-XXXXXX")"
cleanup() { [ "$KEEP" = "1" ] || rm -rf "$TMP_ROOT"; }
trap cleanup EXIT

stats() { # <times-file> -> "median=<ms> p95=<ms> min=<ms> max=<ms>"
  "$PY" - "$1" <<'EOF'
import math, sys
vals = []
for line in open(sys.argv[1]):
    parts = line.split()
    if len(parts) == 3 and parts[0] == "run":
        vals.append(float(parts[2]))
if not vals:
    print("median=NA p95=NA min=NA max=NA")
    raise SystemExit(0)
vals.sort()
median = vals[len(vals) // 2]
p95 = vals[min(len(vals) - 1, math.ceil(0.95 * len(vals)) - 1)]
print("median=%.2f p95=%.2f min=%.2f max=%.2f" % (median, p95, vals[0], vals[-1]))
EOF
}

MEASURED=0
SELF_CHECKS=0

measure() { # <label> <home> <workspace> <args...>
  local label="$1" home="$2" ws="$3"; shift 3
  local out="$TMP_ROOT/times.txt"
  "$PY" "$FIXTURE" time --runs "$RUNS" --cwd "$ws" --env "CORTEX_HOME=$home" \
    -- "$BINARY" --project-dir "$ws" "$@" >"$out"
  MEASURED=$((MEASURED + 1))
  printf '%-28s %s\n' "$label" "$(stats "$out")"
}

echo "== Cortex perf harness (PERF-1) =="
echo "binary:   $BINARY"
echo "query:    $QUERY"
echo "runs:     $RUNS per measurement"
echo "tmp root: $TMP_ROOT"
echo

for size in ${SIZES//,/ }; do
  home="$TMP_ROOT/home-$size"
  ws="$TMP_ROOT/ws-$size"
  mkdir -p "$home" "$ws"
  echo "-- fixture size=$size seed=20261220"
  params="$("$PY" "$FIXTURE" build --size "$size" --home "$home" --workspace "$ws" \
    --seed 20261220 --query "$QUERY" --binary "$BINARY")"
  echo "   params: $params"
  "$PY" "$FIXTURE" self-check --home "$home" --size "$size" --query "$QUERY" >"$TMP_ROOT/check.txt" \
    || { echo "perf: fixture self-check failed for size=$size" >&2; cat "$TMP_ROOT/check.txt" >&2; exit 1; }
  SELF_CHECKS=$((SELF_CHECKS + 1))
  sed 's/^/   /' "$TMP_ROOT/check.txt"
  measure "search (n=$size)" "$home" "$ws" search "$QUERY"
  measure "pack   (n=$size)" "$home" "$ws" pack "$QUERY"
  db="$home/cortex.db"
  echo "   db bytes: $(stat -c %s "$db")"
  if sqlite3 "$db" "SELECT 1 FROM pragma_compile_options WHERE compile_options LIKE 'ENABLE_DBSTAT_VTAB%';" | grep -q 1; then
    echo "   dbstat (bytes per table):"
    sqlite3 "$db" "SELECT name, sum(pgsize) FROM dbstat GROUP BY name ORDER BY 2 DESC LIMIT 10;" \
      | sed 's/^/     /'
  else
    echo "   dbstat: unavailable in this sqlite3 build (table bytes skipped)"
  fi
  echo
done

# code index: first pass vs unchanged re-index on a synthetic workspace
code_home="$TMP_ROOT/home-code"
code_ws="$TMP_ROOT/ws-code"
mkdir -p "$code_home" "$code_ws/src"
"$PY" - "$CODE_FILES" "$code_ws/src" <<'EOF'
import sys
count, out = int(sys.argv[1]), sys.argv[2]
for i in range(count):
    with open("%s/f%d.rs" % (out, i), "w") as fh:
        fh.write("pub fn f%d(x: i32) -> i32 { x + %d }\n" % (i, i))
EOF
CORTEX_HOME="$code_home" "$BINARY" --project-dir "$code_ws" init >/dev/null
for pass in first unchanged; do
  out="$TMP_ROOT/code-index.txt"
  "$PY" "$FIXTURE" time --runs 1 --cwd "$code_ws" --env "CORTEX_HOME=$code_home" \
    -- "$BINARY" --project-dir "$code_ws" code index >"$out"
  printf '%-28s %s ms (files=%s)\n' "code index ($pass)" \
    "$(awk '/^run 1/{print $3}' "$out")" "$CODE_FILES"
done
echo

# PERF-4-PROBE: code-index storage probe (measurement only, no schema change).
# Reports DB bytes per table so the "contentless code_fts" trigger (>=15 % win)
# can be judged with numbers instead of assumptions.
for files in ${CODE_CORPUS//,/ }; do
  probe_home="$TMP_ROOT/home-code-$files"
  probe_ws="$TMP_ROOT/ws-code-$files"
  mkdir -p "$probe_home" "$probe_ws/src"
  "$PY" "$FIXTURE" gen-code --files "$files" --dir "$probe_ws/src"
  CORTEX_HOME="$probe_home" "$BINARY" --project-dir "$probe_ws" init >/dev/null
  out="$TMP_ROOT/code-index-$files.txt"
  "$PY" "$FIXTURE" time --runs 1 --cwd "$probe_ws" --env "CORTEX_HOME=$probe_home" \
    -- "$BINARY" --project-dir "$probe_ws" code index >"$out"
  indexed=$(sqlite3 "$probe_home/cortex.db" "SELECT COUNT(*) FROM code_files;" 2>/dev/null || echo "?")
  symbols=$(sqlite3 "$probe_home/cortex.db" "SELECT COUNT(*) FROM code_symbols;" 2>/dev/null || echo "?")
  edges=$(sqlite3 "$probe_home/cortex.db" "SELECT COUNT(*) FROM code_edges;" 2>/dev/null || echo "?")
  db_bytes=$(stat -c %s "$probe_home/cortex.db")
  fts_bytes=$(sqlite3 "$probe_home/cortex.db" \
    "SELECT COALESCE(SUM(pgsize),0) FROM dbstat WHERE name LIKE 'code_fts%';" 2>/dev/null || echo 0)
  printf '%-28s %s ms | files=%s symbols=%s edges=%s db=%s B code_fts=%s B (%.1f %%)\n' \
    "code corpus ($files)" "$(awk '/^run 1/{print $3}' "$out")" "$indexed" "$symbols" "$edges" \
    "$db_bytes" "$fts_bytes" \
    "$(awk -v f="$fts_bytes" -v d="$db_bytes" 'BEGIN{ if (d>0) printf "%.1f", 100*f/d; else print "0" }')"
done
echo

if [ -n "$USAGE_DB" ]; then
  if [ -f "$USAGE_DB" ]; then
    echo "-- usage importer (read-only source: $USAGE_DB)"
    out="$TMP_ROOT/usage.txt"
    "$PY" "$FIXTURE" time --runs 1 --cwd "$TMP_ROOT" --env "CORTEX_HOME=$TMP_ROOT/home-usage" \
      -- "$BINARY" usage --opencode-db "$USAGE_DB" --json >"$out"
    awk '/^run 1/{printf "   wall: %s ms\n", $3} /peak_rss_kb/{printf "   peak child RSS: %.1f MB\n", $2/1024}' "$out"
  else
    echo "usage: skipped (no such file: $USAGE_DB)"
  fi
fi

echo "== done =="

if [ "$SELF_TEST" = "1" ]; then
  if [ "$SELF_CHECKS" -lt 1 ] || [ "$MEASURED" -lt 1 ]; then
    echo "perf: self-test FAILED (checks=$SELF_CHECKS measurements=$MEASURED)" >&2
    exit 1
  fi
  echo "perf: self-test OK (checks=$SELF_CHECKS measurements=$MEASURED)"
fi
