#!/usr/bin/env python3
"""Deterministic seeded fixture + timing helper for `scripts/perf.sh` (PERF-1).

Stdlib only. Creates a throwaway Cortex project under a temp CORTEX_HOME, fills
it with a seeded corpus (nodes + contentless FTS rows + quantised embeddings) and
measures CLI latency. Never touches a live user database: every path lives under
the caller-provided temp directory.

Subcommands:
  build      --size N --home DIR --workspace DIR [--seed S] [--query Q]
             Creates the DB via the release binary and prints fixture params.
  self-check --home DIR --size N [--query Q]
             Verifies fixture invariants (node/fts/embedding counts, match ratio);
             exits 1 with a message when an invariant is violated.
  time       --runs N [--cwd DIR] [--env K=V]... -- CMD ARGS...
             Runs CMD N times, prints one "run <i> <millis>" line per run and a
             final "peak_rss_kb <n>" line (children RSS).
  gen-code   --files N --dir DIR
             Writes N deterministic Rust files (imports + cross-file calls) used
             by the code-index storage probe.
"""

import argparse
import json
import os
import random
import sqlite3
import struct
import subprocess
import sys
import time

EMBED_DIM = 384
TOPICS = 24
WORDS = [
    "auth", "token", "cache", "session", "index", "search", "graph", "budget",
    "stream", "skill", "roll", "usage", "code", "symbol", "embed", "fts", "node",
    "edge", "pack", "db", "wal", "sqlite", "mcp", "gui", "checkpoint", "savings",
]


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="mode", required=True)

    b = sub.add_parser("build")
    b.add_argument("--size", type=int, required=True)
    b.add_argument("--home", required=True)
    b.add_argument("--workspace", required=True)
    b.add_argument("--seed", type=int, default=20261220)
    b.add_argument("--query", default="auth token cache")
    b.add_argument("--binary", default=None)

    s = sub.add_parser("self-check")
    s.add_argument("--home", required=True)
    s.add_argument("--size", type=int, required=True)
    s.add_argument("--query", default="auth token cache")

    t = sub.add_parser("time")
    t.add_argument("--runs", type=int, default=5)
    t.add_argument("--cwd", default=None)
    t.add_argument("--env", action="append", default=[])
    t.add_argument("cmd", nargs=argparse.REMAINDER)

    g = sub.add_parser("gen-code")
    g.add_argument("--files", type=int, required=True)
    g.add_argument("--dir", required=True)
    return p


def db_path(home: str) -> str:
    return os.path.join(home, "cortex.db")


def match_expr(query: str) -> str:
    """Same OR-of-tokens shape the app uses (`store.rs` fts_candidates)."""
    toks = [t for t in query.lower().split() if t]
    if not toks:
        return ""
    return " OR ".join('"%s"' % t.replace('"', "") for t in toks)


def quantize(vec):
    max_abs = max((abs(x) for x in vec), default=0.0)
    scale = (max_abs / 127.0) if max_abs > 0 else 0.0
    out = bytearray([2])
    out += struct.pack("<f", scale)
    for x in vec:
        q = int(round(x / scale)) if scale > 0 else 0
        out.append(q & 0xFF)
    return bytes(out)


def topic_vector(topic: int, rng: random.Random):
    """One-hot-ish topic basis + noise: unrelated pairs stay far apart."""
    vec = [0.0] * EMBED_DIM
    base = topic * (EMBED_DIM // TOPICS)
    for i in range(EMBED_DIM // TOPICS):
        vec[base + i] = 1.0
    for i in range(EMBED_DIM):
        vec[i] += rng.uniform(-0.15, 0.15)
    return vec


def build(args) -> int:
    if args.binary:
        binary = args.binary
    elif os.environ.get("CORTEX_BIN"):
        binary = os.environ["CORTEX_BIN"]
    elif os.name == "nt":
        binary = "target/release/cortex.exe"
    else:
        binary = "target/release/cortex"
    if not os.path.isfile(binary):
        print("perf: cortex binary not found: %s" % binary, file=sys.stderr)
        return 2
    os.makedirs(args.home, exist_ok=True)
    os.makedirs(args.workspace, exist_ok=True)
    env = dict(os.environ, CORTEX_HOME=args.home)
    subprocess.run(
        [binary, "--project-dir", args.workspace, "init"],
        env=env, check=True, stdout=subprocess.DEVNULL,
    )
    conn = sqlite3.connect(db_path(args.home))
    (pid,) = conn.execute("SELECT id FROM projects LIMIT 1").fetchone()

    rng = random.Random(args.seed)
    nodes, fts, emb = [], [], []
    for i in range(args.size):
        nid = "n%07d" % i
        topic = rng.randrange(TOPICS)
        words = rng.sample(WORDS, 6)
        title = "%s %d" % (" ".join(words[:3]), i)
        content = ("note about %s. " % " ".join(words)) * 6
        nodes.append((nid, i + 1, pid, "note", title, content, "active", 0.5,
                      "src/file%d.rs" % i, "h%07d" % i, 1700000000000 + i))
        fts.append((i + 1, title, content, content))
        emb.append((nid, "cortex-hash-v2", EMBED_DIM, quantize(topic_vector(topic, rng)),
                    1700000000000))
    conn.executemany(
        "INSERT INTO nodes (id,seq,project_id,kind,title,content,summary,status,"
        "confidence,file_path,content_hash,tags,meta,importance,access_count,"
        "created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        [(n[0], n[1], n[2], n[3], n[4], n[5], n[5], n[6], n[7], n[8], n[9],
          "[]", "{}", 0.5, 0, n[10], n[10]) for n in nodes])
    conn.executemany(
        "INSERT INTO node_fts(rowid,title,content,summary) VALUES (?,?,?,?)", fts)
    conn.executemany(
        "INSERT INTO embeddings(node_id,model,dim,vector,created_at) VALUES (?,?,?,?,?)",
        emb)
    conn.commit()
    conn.close()

    params = fixture_params(args.home, args.size, args.query, args.seed)
    print(json.dumps(params, sort_keys=True))
    return 0


def fixture_params(home: str, size: int, query: str, seed: int) -> dict:
    conn = sqlite3.connect("file:%s?mode=ro" % db_path(home), uri=True)
    (nodes,) = conn.execute("SELECT COUNT(*) FROM nodes").fetchone()
    (fts_rows,) = conn.execute("SELECT COUNT(*) FROM node_fts").fetchone()
    (embs,) = conn.execute("SELECT COUNT(*) FROM embeddings").fetchone()
    expr = match_expr(query)
    matched = 0
    if expr:
        (matched,) = conn.execute(
            "SELECT COUNT(*) FROM node_fts WHERE node_fts MATCH ?", (expr,)
        ).fetchone()
    conn.close()
    return {
        "seed": seed,
        "query": query,
        "nodes": nodes,
        "fts_rows": fts_rows,
        "embeddings": embs,
        "fts_match_rows": matched,
        "fts_match_ratio": round(matched / nodes, 4) if nodes else 0.0,
        "db_bytes": os.path.getsize(db_path(home)),
    }


def self_check(args) -> int:
    p = fixture_params(args.home, args.size, args.query, 0)
    problems = []
    if p["nodes"] != args.size:
        problems.append("expected %d nodes, found %d" % (args.size, p["nodes"]))
    if p["fts_rows"] != args.size:
        problems.append("expected %d fts rows, found %d" % (args.size, p["fts_rows"]))
    if p["embeddings"] != args.size:
        problems.append("expected %d embeddings, found %d" % (args.size, p["embeddings"]))
    if p["fts_match_ratio"] <= 0.0:
        problems.append("benchmark query matches 0 documents (match ratio must be > 0)")
    if problems:
        for msg in problems:
            print("perf: self-check FAILED: %s" % msg, file=sys.stderr)
        return 1
    print("perf: self-check OK %s" % json.dumps(p, sort_keys=True))
    return 0


def run_time(args) -> int:
    cmd = list(args.cmd)
    if cmd and cmd[0] == "--":
        cmd = cmd[1:]
    if not cmd:
        print("perf: no command given", file=sys.stderr)
        return 2
    env = dict(os.environ)
    for kv in args.env:
        key, _, val = kv.partition("=")
        env[key] = val
    for i in range(args.runs):
        started = time.perf_counter()
        proc = subprocess.run(cmd, cwd=args.cwd, env=env,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        elapsed = (time.perf_counter() - started) * 1000.0
        if proc.returncode != 0:
            print("perf: command failed (%d): %s" % (proc.returncode, " ".join(cmd)),
                  file=sys.stderr)
            return proc.returncode
        print("run %d %.3f" % (i + 1, elapsed))
    try:
        import resource
        rss = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
        # macOS reports bytes, Linux KiB.
        print("peak_rss_kb %d" % (rss // 1024 if sys.platform == "darwin" else rss))
    except Exception:  # pragma: no cover - platform fallback
        pass
    return 0


def gen_code(args) -> int:
    """Deterministic Rust corpus for the code-index storage probe."""
    os.makedirs(args.dir, exist_ok=True)
    template = (
        "//! synthetic module {i}\n"
        "use std::collections::HashMap;\n\n"
        "pub struct Item{i} {{ pub id: u64, pub label: String }}\n\n"
        "pub fn build{i}(seed: u64) -> HashMap<u64, String> {{\n"
        "    let mut map = HashMap::new();\n"
        "    for i in 0..8 {{\n"
        "        map.insert(seed + i, format!(\"item-{i}-{{}}\", i));\n"
        "    }}\n"
        "    map\n"
        "}}\n\n"
        "pub fn helper{i}(x: u64) -> u64 {{\n"
        "    build{i}(x).len() as u64\n"
        "}}\n"
    )
    for i in range(args.files):
        with open(os.path.join(args.dir, "f%05d.rs" % i), "w", encoding="utf-8", newline="\n") as fh:
            fh.write(template.format(i=i))
    return 0


def main() -> int:
    args = build_parser().parse_args()
    if args.mode == "build":
        return build(args)
    if args.mode == "self-check":
        return self_check(args)
    if args.mode == "time":
        return run_time(args)
    if args.mode == "gen-code":
        return gen_code(args)
    return 2


if __name__ == "__main__":
    sys.exit(main())
