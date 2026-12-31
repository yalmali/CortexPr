# Cortex — the local-first brain for vibe coders

> **Remember once. Show only what matters. Never build on a failed step.**
>
> Cortex is a local Rust core (MCP server + CLI + skill) and an optional native window with a 3D brain map that plug into OpenCode, Claude Code, Cursor, Codex and any MCP-capable agent — so you can keep code quality, reasoning, research quality and factual accuracy high while aiming to cut wasted tokens, repeated work and cost (savings are local estimates and require A/B validation).

Cortex stores project knowledge in a local SQLite graph with offline embeddings, builds token-budgeted **context packs** for each task, enforces **truth by construction** (a `verified` claim needs evidence), snapshots the workspace with a **checkpoint** before risky edits and **auto-rolls back** failed steps, and keeps an eye on junk files and leaked secrets. No cloud account, no telemetry, no daemon to babysit.

## What is in it

| Part | For whom |
|---|---|
| `cortex`: terminal program, MCP server and a short skill | your coding agents on this computer |
| `cortex-app`: a window with overview, Brain Map, truth ledger, checkpoints, usage and settings | you, on this computer; also the window of your server |
| `cortex-server`: a server of your own (Linux) with chat, an agent that works on it, files, calendar, news, mail, health data and shared projects | who has a machine at home or a rented one |
| `cortex-desk`: a remote desktop for that server | optional |

Each can be installed alone, and each works in a terminal as well as with an interface. Cortex contains no AI model; connect one of a provider or one that runs on your own machine. It sends nothing out on its own from your computer.

**New here?** [`docs/TUTORIAL.md`](docs/TUTORIAL.md) leads from the installation to the first undone mistake in ten minutes. What changed: [`CHANGELOG.md`](CHANGELOG.md). What comes and what does not: [`docs/ROADMAP.md`](docs/ROADMAP.md).

---

## Screenshots (demo data, earlier interface)

| Overview | Brain Map |
|---|---|
| ![Overview](docs/screenshots/overview.png) | ![Brain Map](docs/screenshots/brain-map.png) |
| **Context Lab** | **Truth Ledger** |
| ![Context Lab](docs/screenshots/context-lab.png) | ![Truth Ledger](docs/screenshots/truth-ledger.png) |

| **Settings → Features** | **Settings → Skills** |
| ![Features](docs/screenshots/p3-settings-features.png) | ![Skills](docs/screenshots/p3-settings-skills.png) |
| **Settings → Code Brain** | **Settings → Extensions** |
| ![Code Brain](docs/screenshots/p3-settings-code.png) | ![Extensions](docs/screenshots/p3-ext-integrated.png) |
| **Settings → Rolling Context** | **Overview savings** |
| ![Rolling Context](docs/screenshots/p3-settings-rolling.png) | ![Savings](docs/screenshots/p3-overview-savings.png) |

*Captured from the desktop frontend's browser-development mode with the built-in demo workspace (mock bridge); the same views call the local Rust core inside Tauri. Phase 3 saves the new Settings tabs, Overview Token savings card and extension screenshots as `p3-*.png`.*

---

## Why Cortex?

AI coding agents forget what they learned yesterday, re-read the same files, confidently assert unverified things, pile fixes on top of broken attempts and leave junk behind. Existing skills often try to fix one symptom with a long prompt that costs tokens on every request. Cortex takes the opposite approach: **a small local engine + up to fourteen terse tools (disabled modules are hidden) + one lazily-loaded skill**.

| Problem | What Cortex does |
|---|---|
| Repeats work, forgets decisions and dead ends | Persistent local knowledge graph (`fact`, `decision`, `dead_end`, `file`, `symbol`, `source`, `claim`, `idea`, `task`, `note`) with hybrid FTS5 + offline vector search and explicit edges (`supports`, `contradicts`, `derived_from`, `supersedes`, `dead_end_for`, …). |
| Repeated text in agent calls | Packs use compact rows in every language. MCP omits the task echo and duplicate title prefixes. Structured packs keep the original metadata. Consecutive code search results from one file revision share the path and hash. |
| Sends everything to the model "just in case" | `context_pack` builds a budgeted, provenance-tagged data-only pack for the current task: facts & verified claims (URL-only evidence is labelled `sourced`; `verified` needs a trusted evidence link), decisions, active rolling decisions (superseded ones are never shown), dead ends, relevant files/symbols, hypotheses, ideas. Each item keeps its node id and source. |
| Hallucinations presented as facts | Truth by construction: `verified` / `derived` nodes require a `source_url` or `evidence_ids`; the write is rejected otherwise. Claims default to `hypothesis`; unverified items are labelled in packs; contradictions are explicit edges. |
| Failed attempts compound | `checkpoint` snapshots the workspace into zstd-compressed, content-addressed blobs under the app data dir (nothing is written into your repo). `verify` records checks and, on `fail`/`error` with a `checkpoint_id`, **auto-restores** the checkpoint and removes files created after it. Rollback itself creates a recovery snapshot first, so it is reversible. |
| Junk files & leaked secrets | `hygiene` scans for swap/temp/OS-metadata files, suspected secrets (dedicated entropy/context reporter grouped per file, test/fixture allowlist + `cortex:allow` inline suppression counted in `suppressedCount`, compact output capped), sensitive files that are not git-ignored and untracked files. MCP hygiene is scan-only; CLI `clean --yes` / GUI confirm deletes only high-confidence junk files and fails closed if `.git` is untrusted or git fails. Secrets are redacted before anything is stored. |
| Token-heavy skills and tool catalogs | Up to 14 compact MCP tools: 7 core + `task` loop + guarded `workspace` + optional `code`, `skill`, `ext`, `roll` + always-available read-only `settings`; disabled modules are hidden from `tools/list` (full 14-tool payload = 12,791 bytes JSON ≈3,198 chars/4 tokens; default, `roll` off = 13 tools / 11,191 bytes; disabling code/skills/extensions/rolling gives 10 tools = 8,448 bytes ≈2,112 tokens). In OpenCode Code Mode the marginal per-request cost is a tiny namespace row (~2–9 tokens for the 7-tool v0.1 catalog per independent R17). |
| Hundreds of skills crowding the host prefix | **Skill router & vault:** scans OpenCode / Claude Code / Agent Skills folders read-only, classifies skills into nested categories (`coding/backend`, `coding/security`, `research/web`, …), suggests compact cards inside `context_pack` by default (max 2 cards with an absolute + top1−top2 margin gate; set `skills.suggest=false` to disable), and loads bodies only when useful via the `skill` tool. Optional **Adopt to vault** moves skills out of the host prefix into `CORTEX_HOME/skills/` with reversible restore. |
| Agents reading whole files | **Code brain:** tree-sitter index for Rust, TypeScript/TSX, JavaScript, Python and Go; `code search` returns symbol cards `[id] file:range (sha …)`, `code read` loads one block, `code edit` is hash-guarded with an automatic checkpoint. `context_pack` includes budgeted code snippets for focus files/task terms. On this repo in December 2026: 166 files → 3,198 symbols / 23,198 edges. |
| Unclear token savings | **Savings ledger (P0-4):** three buckets never summed — `measured-in-process` (context packs: selected-items baseline, returned content + scaffolding overhead, same `chars/4-tr-script@v3` estimator both sides (chars/4 English/ASCII, chars/3 detected Turkish, script-aware weights for CJK/Indic/Arabic/Cyrillic)), `potential` (code search/read, roll, skill cards, hidden tools: what an agent would have read instead is a guess), `observed-billed` (only from host hooks/exports; absent = unknown). Signed net keeps negatives visible; pack row `naive_tokens_est` equals ledger baseline; no-op = 0; `cortex savings` and GUI Overview show buckets/labels + disclaimer. `context_pack(preview=true)` never logs. |
| Tool sprawl and one-off integrations | **Extension hub + Settings:** feature toggles in GUI/CLI change real core/MCP behaviour; optional **DeskDive v0.4.0** install is pinned to the official GitHub release, verifies size + SHA-256, extracts privately and probes `--version`; **Integrate in OpenCode** then merges one `mcp.servers.deskdive` entry (backup, no-clobber, no shell script). Custom MCP entries can be registered the same way. |
| Context compaction rewrites / invalidates the cache every time | **Rolling context (`roll` tool + CLI + Settings → Rolling Context):** append raw chunks to a stream; `compact` summarizes **only the uncompacted tail** into a new immutable block while earlier blocks stay byte-identical (stable prefix cache). Deterministic extractive fallback keeps recent tokens raw; `rebase` is explicit and reports `cache_invalidated=true`. No hidden LLM call in the core. Evidence and caveats: R28 (`APEC/CompactionBench`, OpenCode compaction, Better Compact, billion-context, Union-Find, context-mode). |
| Early decisions become stale after compaction | **Active Decisions register (Phase 5):** record a decision with `roll decide` or `decisions[]` on `compact`; reusing an active key or listing a `supersedes` id marks older decisions superseded (history stays in immutable blocks). `render` adds an authoritative Active Decisions register between compacted blocks and the raw tail, so stale blocks are not followed and earlier block bytes remain unchanged. |
| Running several projects at once | Every project already has its own SQLite-scoped graph, nodes, edges, checkpoints and rolling streams. The Brain Map now keeps **multiple project graph tabs** open (persisted in `localStorage`, close/add controls, independent data fetch); MCP/CLI remain project-scoped by design (`--project-dir` / cwd). |
| GUI hunting | The desktop app puts the brain map first — with persistent **multi-project graph tabs** — plus global search, click-to-explain inspector, context lab, truth ledger, one-click OpenCode connect, and Settings tabs for Features, Skills, Code Brain, Extensions and Rolling Context (gated by `rolling.enabled`). Rolling streams can be appended, compacted, expanded back to archived raw chunks, rebased or reset; a decision form records keyed/superseding decisions into the authoritative register, with clear potential-vs-real savings caveats. Three.js/BrainMap is lazy-loaded so other views start on a ~500 kB initial JS chunk. |

---

## Architecture at a glance

```
┌──────────────────────────── Core layer (Rust, local) ─────────────────────────────┐
│  cortex CLI          cortex mcp (stdio JSON-RPC)        cortex-core library        │
│  init / integrate    context_pack remember search      SQLite WAL + FTS5          │
│  status / pack       link checkpoint verify hygiene    384-d offline embeddings     │
│  checkpoint / ...    MCP resources: cortex://protocol   content-addressed blobs     │
│                              │                          truth ledger + snapshots   │
│                              ▼                                                      │
│         OpenCode / Claude Code / Cursor / Codex  ◄── MCP + skill + AGENTS.md       │
└────────────────────────────────────────────────────────────────────────────────────┘
                                     ▲
                                     │ same library + local SQLite (WAL, multi-process)
┌────────────────────────── Optional GUI layer (Tauri 2) ────────────────────────────┐
│  React + TypeScript + Three.js: Brain Map (3D neurons & synapses), Overview,       │
│  Context Lab, Truth Ledger, Checkpoints & Verifications, Workspace, Connect,      │
│  Settings — strict CSP, minimal capabilities, no shell/fs/http plugins.            │
└────────────────────────────────────────────────────────────────────────────────────┘
```

- **Core only** is a first-class install. OpenCode spawns `cortex mcp` as a local MCP server; the bundled skill teaches the agent the protocol. Works with any MCP-capable host.
- **GUI is optional.** It links the same `cortex-core` crate and opens the same local database; no server port, no cloud sync.
- **Data stays in the OS data dir** (`$CORTEX_HOME`, else `$XDG_DATA_HOME/cortex`, else `~/.local/share/cortex`). Projects are never polluted with database or attachment files.

---

## Quick start (from source)

### Prerequisites
- Rust **1.92+** (install via [rustup](https://rustup.rs): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`)
- Node.js 22+ and npm (only for the optional desktop GUI)
- Linux GUI build needs WebKitGTK 4.1 + GTK 3 dev packages (Ubuntu: `libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`; the core works without them)

### 1. Build and install the core CLI
```bash
git clone https://github.com/<you>/cortex.git && cd cortex
cargo install --path crates/cli --locked
cortex --version
```
`cargo install` puts `cortex` in `~/.cargo/bin`; make sure that is on your `PATH`.

### 2. Initialise inside your project
```bash
cd ~/projects/my-app
cortex init
```
This creates the local database under your OS data dir and registers the current directory as a project. Nothing is written into the repo.

On Windows, the default data directory is `%APPDATA%\cortex`. Keep the same
`CORTEX_HOME` when switching builds. Cortex reuses the previous project ID
when the database contains a workspace stored with a Windows long-path prefix.
Use `cortex status --json` to check the project root and database location.

### Language-aware context packs

For tasks detected as Turkish, the text returned by `context_pack` uses short
Turkish headings and skips the repeated prompt and duplicate status labels.
The structured pack retains the task, node IDs, provenance and confidence.
Detected English, Turkish, Spanish, German, French, Portuguese, Italian,
Russian and Arabic queries use language-gated stopword filtering; code search
keeps identifiers and stopword-like symbol names.
To inspect a pack without recording usage, run
`cortex pack "Kullanıcı tercihleri nasıl saklanır?" --budget 600 --preview --json`.
The final rendered text must fit the estimated budget. The estimate uses
three characters per token for detected Turkish, four for English/ASCII, and
conservative per-character weights for denser scripts (CJK, Indic, Arabic,
Cyrillic). Check the model session's usage for actual counts, including cached
input.

### 3. Connect OpenCode (one command, with backup)
```bash
cortex integrate opencode            # preview the diff
cortex integrate opencode --apply    # merge MCP server + install skill (backup first)
cortex integrate opencode --apply --plugin   # optional explicit opt-in: also install hash-pinned OpenCode plugin v0.4.0
```
- Writes **project-scoped** OpenCode config (`<repo>/.opencode/opencode.jsonc`, or merges an existing project `opencode.json(c)`) with `mcp.servers.cortex` = `{ "type": "local", "command": ["/absolute/path/to/cortex", "mcp", "--project-dir", "<canonical repo>"] }` via a comment-preserving CST edit. Two repos therefore keep separate bindings instead of fighting over one global entry. The running CLI binary is resolved to an absolute path (`CORTEX_BIN` overrides it); `CORTEX_MCP_ARGS` is no longer read.
- An invalid `CORTEX_BIN` override is refused at apply (it must be an existing, regular executable file and no symlink); a valid override prints an explicit warning.
- Installs the compact skill at `<repo>/.opencode/skills/cortex/SKILL.md` (global `~/.config/opencode/skills/cortex/SKILL.md` only when no project root is bound).
- Runs a spawn self-test (`initialize` + `tools/list`) against the configured command and reports the tool count. Binding `$HOME` or applying from a different cwd prints a warning (never refused); the MCP `initialize` instructions also warn when the host cwd differs from the bound project root.
- If the config changes, a timestamped `.bak-cortex-*` backup is written first; other settings and comments are untouched, and an existing customised `cortex` entry is left untouched.
- Restart OpenCode or open a new session. Make sure the OpenCode agent you use allows the `cortex` skill (e.g. add `{ "action": "skill", "resource": "cortex", "effect": "allow" }` to its `permissions`).

Run `cortex doctor --json` in the project directory to check the local
integration. The `opencodeConnected` field checks the server entry and skill
on disk. To confirm a live connection, ask OpenCode to run `context_pack`
with `preview=true` in a fresh session.

**Other hosts:** `cortex integrate <claude-code|cursor|codex> --apply` writes their config/skill and project `AGENTS.md`/`CLAUDE.md` reminder block (`--revoke` removes them); run `cortex integrate <host>` to preview first, or `cortex integrate list` for copy-ready commands/snippets.

### 3b. Harness helper for Claude Code: skill routing hooks

Hosts list every installed skill's description in the system prompt, and with hundreds of skills the model still forgets to load them. Cortex can name the right skill per prompt instead:

```bash
cortex skills scan                        # index ~/.claude/skills, ~/.agents/skills, OpenCode skills
cortex skills route "excel tablosundaki formülleri düzelt" --explain   # try the router
cortex hook install                       # preview the ~/.claude/settings.json change
cortex hook install --yes                 # write it (backup first; other hooks kept)
cortex hook install --scope project --yes # or only this repo (.claude/settings.local.json)
cortex hook uninstall --yes               # remove only the Cortex hooks
```
- **UserPromptSubmit** (`cortex hook user-prompt-submit`): names at most two installed skills with real evidence (BM25 over name, tags, description and body headings/"use when" lines, light stemming, a Turkish→English glossary and format aliases such as excel→xlsx). Silent when unsure, on slash commands and on chit-chat; a skill already named in the session is not repeated. When no card is certain, or runners-up are close, it adds a names-only shortlist (≤4 names in total, ~10 tokens each) and lets the model choose. Measured on 834 public skills and `evals/skill_routing.jsonl`: an expected skill among the cards for 46/50 prompts and among cards+shortlist for 49/50 with no wrong-only answers (the old `context_pack` gate: 19/50); 2 of 6 chit-chat prompts got a line; ~40 ms per hook run.
- **PreToolUse** (`cortex hook pre-tool-use`, shell commands): before a command that can lose files (`rm`, `git reset --hard`, `git clean`, overwriting redirects and similar) it saves what the command may touch. `cortex undo` previews and `cortex undo --yes` reverts that one command. It never blocks. It recognises commands by their text, so a script that deletes files on its own is not covered.
- **PostToolUse / PostToolUseFailure** after shell commands and edits: records what a test, build or lint run really printed, and adds a short note when an edit imports an unknown package, weakens a test, copies an existing function or leaves out a file that usually changes with it. An agent gets at most five notes, each once.
- **PostToolUse** also learns skill use: when the agent loads a skill, the prompt that led to it is added to that skill's learned terms (usage-driven matching, like Tool2Vec), so the router gets better at the user's own phrasing. Turkish words also match by their first five letters, so other suffixes of a learned word still count.
- **SessionStart** (`cortex hook session-start`, on startup/resume/clear/compact/fork): a ≤1.8 KB brief with git branch, changes and last commits plus recent Cortex dead ends, decisions and open tasks, so the first turns are not spent rediscovering the repo. A memory whose file changed is marked `STALE`. After a compaction the brief also repeats the goal of the session, the changed files and the last recorded check. When you resume a session of 50,000 tokens or more whose prompt cache has probably expired, one line tells you what continuing costs.
- **PreCompact** (`cortex hook pre-compact`): asks the compaction summary to keep the goal, uncommitted files, last check, dead ends and decisions.
- After an update, run `cortex hook install --yes` again: new events are only active once they are in your Claude Code settings. `cortex status` says when the installed hooks are outdated.
- **Pi coding agent:** `cortex hook install --pi --yes` writes one extension file and an MCP entry for Pi (`uninstall --pi` removes them). Everything above works there except the PreCompact text, which Pi has no place for.
- Hooks fail open (any error prints nothing) and never register a project. `cortex skills adopt --yes` can then hide the skills from the host's own listing (saving their catalog tokens every session) while the router still names them with a Cortex `skill` load hint.
- `cortex skills route-eval <file.jsonl> --verbose` scores the router on your own labelled prompts. MCP hosts without hooks can call `skill` with `action=route`.

### 4. Optional: the window

```bash
cargo build --release -p cortex-cli -p cortex-app
./target/release/cortex-app            # the window
./target/release/cortex-app install    # its entry in the application menu
```

One native window for this computer (overview, brain map, truth ledger, context lab, checkpoints, settings) and for your own server (chat, projects, calendar, news, files, machine). It needs a graphics card with Vulkan; there is no browser inside. `scripts/package.sh` makes packages of it, see below.

**The earlier interface** stays until the new one has proven itself. It shows this computer only:

```bash
# from the repo root
npm --prefix apps/desktop install
npm --prefix apps/desktop run build
cargo build --release -p cortex-gui --features tauri/custom-protocol   # binary: target/release/cortex-desktop
./target/release/cortex-desktop
```
On first launch choose **Load demo workspace** to explore a populated brain, or **Open project folder** and point it at your project (the same project you ran `cortex init` in). Use **Connect → OpenCode** in the GUI if you prefer clicking to preview/apply the config change with backup.

Set `CORTEX_HOME` before launching the GUI if you use a custom data directory, so it finds the same database as the CLI/MCP.

---

### 5. Optional: your own text model

Cortex contains no model and needs none. If a program such as Ollama, LM Studio or llama.cpp runs on your computer, search can also find what says the same in other words; see [`docs/INTEGRATIONS.md`](docs/INTEGRATIONS.md#your-own-text-model).

### 6. Optional: the server program (Linux)

```bash
scripts/package.sh   # needs cargo, a C compiler and python3; writes to target/package
```

There are three packages, each as `.deb` for Debian and Ubuntu and as `.tar.gz` for others. The two for a server take the place of each other; the data stays. The first can lie beside either. They run on Linux with glibc 2.34 or newer (Ubuntu 22.04, Debian 12, RHEL 9 and later), also when they were built on a newer system.

| Package | For | Contains |
|---|---|---|
| `cortex` | your own computer | the window and the `cortex` terminal program |
| `cortex-server` | servers without a desktop | the server and its terminal commands, no page |
| `cortex-server-desktop` | everybody else | the same, with the window, the page in the browser and an icon in the application menu |
| `cortex-desk` | who also wants a remote desktop | optional, beside either of the two for a server |

From its first start on, the server also starts with the computer, in the background; it opens nothing. `cortex-server autostart off`, or the switch under Server, ends that. A second switch, off at first, also opens the window when you log in (`cortex-server autostart-page on`).

In the terminal: `cortex-server` starts it, `cortex-server model list` and `model use NAME` choose the model, `cortex-server chat "a question"` asks it, `cortex-server status` shows the rest. To use the server from your own computer, run `cortex-server pair` there (or press "Connect a computer" on its page) and paste the line into a terminal of your computer:

```bash
cortex server connect CODE       # once; the code is valid for ten minutes and for one computer
cortex server status             # does it answer, which models does it use
cortex server open               # its page in the browser of this computer
cortex server chat "a question"  # or without a question, a conversation
cortex server files Documents    # a folder of the server; `--find NAME` searches names, `--text WORDS` contents
cortex server get Documents   # fetch a file or a whole folder (--zip: as one ZIP file)
cortex server put b.pdf photos --into Documents   # send files and folders; again after a break: only what is missing
cortex server machine            # how the machine does; also: services, log, ports, updates
cortex server chat "why is the disk full?"   # the model works on the server; --only-talk if not
cortex server task "find last month's invoice"   # a task for its agent; files come back
cortex server agent list         # what it did; also: allow, deny, undo, keep, stop
cortex server news               # news it read, with notes; `news add example.com`, `news sources`
cortex server calendar           # the next days; `calendar add "Dentist" --starts 2027-01-03T09:00`
cortex server jobs               # what its agent does by itself; `jobs add "Check the disk" --time 08:00`
cortex server mail               # what came in; also: write, drafts, send, add a mailbox
cortex server tools              # programs that give its agent more tools; `tools add "COMMAND"`
cortex server skills             # how the agent should do certain works; `skills add FOLDER`
cortex server pack               # whole features of others; `pack add FOLDER`, `pack open NAME SCREEN`
cortex server health             # what was measured; `health file export.zip` reads a file there
cortex server notices            # what happened since you last looked
cortex server project share Shop # put this git repository there; `people invite NAME --project Shop`
cortex server project get Shop   # on another computer; then `update`, and `send "what it changes"`
cortex server key                # a new key for its provider: typed unseen, encrypted on the way
```

Shared projects need `git` 2.38 or newer on both sides. The connection is encrypted, and the code makes sure that it is your server that answers. Both have to be in the same network or VPN, and a firewall on the server has to let port 47616 through. `cortex server move ADDRESS` follows a server with a new address, `cortex server forget` signs the computer out.

With the window, a click on the icon opens it. Where it cannot be drawn, for example without a graphics card, the page opens in the browser, already signed in; `cortex-server open --browser` always does that, and `cortex-server link` prints a link that signs in another browser once.

It has chat with a model of your choice, either of a provider with your own key or one that runs on the server (Ollama, LM Studio, llama.cpp), what that costs with an optional monthly limit, the list of signed-in browsers, start with the computer, and backups. For a chat you can choose a project; the memories that fit a question then go to the model with it, and the answer names them. In such a chat the model has no tools and gets no files.

**The agent.** In a chat with "Let it work on the server" (switched on for new chats; `chat --only-talk` in the terminal is the other kind) the model works on that computer: it looks at files, logs and services by itself, and it writes files, runs commands, updates and repairs. By default it asks you before each command and each change to a system file; you can have it ask always, or never. What you allow counts for that one action, for the text that you saw. Everything it did is listed, files that it wrote can be undone, and one button stops all of it.

It starts with the rights of your user. For the whole system run `sudo cortex-privd on` once on the server; `sudo cortex-privd off` takes that back. Then changes in `/etc` can be undone, too, and a change to SSH, the firewall or the network goes back by itself after five minutes unless you confirm that the server can still be reached. Other effects of a command, such as deleted files or removed packages, cannot be undone. The server then runs as a system user of its own, `cortex-server`, so that other programs of yours cannot use these rights; its data moves to `/var/lib/cortex-server`, and `off` brings it back. In the terminal its commands need `sudo` from then on (`sudo cortex-server status`), and a browser is signed in once with `sudo cortex-server link`.

**Tasks from agent to agent.** Once a server is connected, the agents on your computer (OpenCode, Claude Code and others with Cortex) can give its agent work by themselves, through `task` with the action `server`: "find the invoice on the server and give it to me". They get the answer and the files back into the project, and can send files along or go on with an old task. You see each task on the page, with the computer that it came from. If it needs your approval, the agent tells you; the computer that gave a task cannot allow it, only the page or a terminal of the server can. Files sent along stay in `Cortex/inbox` of the home folder there until you delete them.

**A desktop of the server, optional.** With the package `cortex-desk` the server shows a desktop in your browser, to use or only to look at: "Machine" in the window and on the page, `cortex server desk` in the terminal. It is a desktop of its own and not what is on the screen of the server, so it also works where no screen is connected. Selkies, which draws it, is fetched once after a question (48 MB) and checked. It listens on the server alone; a connected computer reaches it through the encrypted connection.

**News, calendar and jobs.** Under News you connect a site, a feed (RSS, Atom, JSON), a project on GitHub or a calendar (ICS). Each connection shows whether it works, when it was last read and why not. The model reads new entries and writes a short note on each: what it says, why it matters to you, what is doubtful. You see which one it read last, when, and what it thought; a daily limit (40 at first, 0 for none) keeps the cost down. The calendar shows your own events, with repetition and reminders, next to those of connected calendars, and gives yours back as an ICS file. A job is an order that the agent carries out at a time you choose; each run is kept as a chat, and it asks before changes like in any other. The agent can propose connections and jobs; they are off until you turn them on. Lists of feeds from other readers come in and go out as OPML.

**Mail.** Connect a mailbox with an app password. The server only reads there and changes nothing. The agent can write drafts, and a mail goes out only when you send it. The model reads new mail only if you turn that on. Outlook.com and Hotmail cannot be connected yet, because they need a sign-in page; attachments are named but not fetched.

**Tools and skills.** Under Tools you connect programs or addresses that offer tools over MCP, one by one or with the `mcpServers` list of another program. A program runs shut in and reaches only the folders that you give it. For each tool you choose whether the agent may use it after asking, without asking or not at all; a new or changed tool waits for you. Addresses that need a sign-in page do not work yet, only those with a key. A skill is a folder with a `SKILL.md` that says how you want a certain work done. It comes from a folder, a ZIP file or a git address, and if its files change later, the agent does not get it until you accept that.

**Packs.** A pack is a folder that adds a whole feature: programs with tools, screens, jobs, feeds and skills. You see what is in it before you add it, and its programs run shut in. `cortex-server pack new my-pack` writes one that works, to start your own from; [`docs/PACKS.md`](docs/PACKS.md) has the rest.

**Health data.** The server reads FHIR R4 (files, or an address with a token), the export of Apple Health, and reports as PDF or text. It shows each measure over time with the usual range that the laboratory gave. The agent sees this only after you open it, and what it reads then goes to the provider of your model. e-Nabız has no official connection for citizens; download the reports there and give them to the server, which keeps their text but does not take single values out of it. Backups of the server do not contain health data. Reading PDF needs `pdftotext` (package `poppler-utils`, on Arch `poppler`).

**Notices.** The bell on the page tells you when the agent waits for you, a job ended, a connection broke, an event comes near or something important was in the news. While the page is open in a tab, the browser can show them, too. For a phone, enter an address of [ntfy](https://ntfy.sh) or a similar service: it gets the sentence that there is a notice, never what it is about.

Its page also has a file manager for the whole machine (look, search by name or content, download, upload, rename, copy, move, trash) and shows processor, memory, disks, services, log, open ports and waiting updates, with a list of what needs your attention. It can do there what your user can do; files of the system stay read-only or closed. Its own keys and sign-ins are never shown.

**New versions.** Once a week Cortex asks the public repository on GitHub whether there is a newer release and says so in one line, in the window with a small mark. No account is needed. `cortex upgrade` and `cortex-server upgrade` look at once, show what is new and install it after you say yes; `upgrade back` returns to the one before, `upgrade off` stops looking. Each file is compared with its checksum, and the agent cannot install any. If a new version of the server does not work, the one before comes back by itself with its data. If you go back by hand and the new version has changed the data, restore the backup that was made before the upgrade. A copy that you built here says so instead. To publish a version, make a release on GitHub with a tag such as `v0.2.0` and attach the files that `scripts/package.sh` made.

It listens on this computer only. `cortex-server uninstall` takes everything back except your data; run it before you remove the package.

## MCP tools (up to 14, terse on purpose; optional tools hidden when disabled)

| Tool | Purpose |
|---|---|
| `context_pack` | Build a token-budgeted, source-tagged pack for a task: facts & verified claims, decisions, dead ends, relevant files/symbols, hypotheses, ideas, plus budgeted **code snippets** and **suggested skill cards** when those modules are enabled. `preview=true` skips analytics/savings. Start every task here. |
| `remember` | Save durable knowledge (`fact`, `decision`, `dead_end`, `file`, `symbol`, `source`, `claim`, `idea`, `task`, `note`). Accepts a single item or `items[]` (up to 50) for one-call batch saves. Deduplicates; redacts secrets; links evidence/contradictions; adds semantic similarity edges. `verified`/`derived` requires a `source_url` or `evidence_ids`. |
| `search` | Hybrid FTS5 BM25 + offline 384-d signed feature-hash vector search; compact hits with ids, file paths and sources. `kind=message` searches the messages of the current host session, also from before a compaction. |
| `link` | Explicit edges: `supports`, `contradicts`, `derived_from`, `supersedes`, `references`, `relates_to`, `part_of`, `blocks`, `fixes`, `dead_end_for`, `touches`, `similar_to`. |
| `checkpoint` | `create` / `list` / `rollback` workspace snapshots (respects `.gitignore`; skips symlinks, VCS/build dirs and files > 2 MiB; stores zstd blobs in the data dir). Rollback restores modified/deleted files, removes files created after the checkpoint, and first creates a recovery snapshot so it is reversible. Rollback previews by default (`policy.rollback_dry_run`) and applies only with `confirm:true` (or when the policy is off); explicit `dry_run:true`/`confirm:false` preview without changing anything. |
| `verify` | Record `pass` / `fail` / `error` for a check (`name`, optional `command`, `notes`, `checkpoint_id`). On fail/error with a checkpoint id, auto-rolls back the checkpoint. |
| `task` | `server` (only shown when a server is connected): give its agent a task and get text or files back. Composite task loop: `start` builds a briefing (git status, budgeted context pack, latest checkpoint/verification, pending review count, optional code stats); `finish` records verification (auto-rollback on fail/error), saves `items[]` (max 20; capture/pending-review aware) and runs read-only hygiene. |
| `hygiene` | `scan` for junk, suspected secrets, sensitive un-ignored files and untracked files. Scan only: deleting junk is left to `cortex hygiene clean --yes` and the GUI. |
| `code` | Unified code brain: `index`, `stats`, `search`, `read` (symbol block `id` or validated line range), `outline`, `refs` (lexical callers/importers), `plan` (what a change to a symbol touches), `edit` (batched, hash-guarded, auto-checkpoint, reindex). `edit` supports `preview:true` returning a `preview_token` (required when `policy.require_preview=true`) and respects `policy.write_globs`. Hidden when `code.enabled=false`. |
| `skill` | Hierarchical skill router: `search`, `route` (best match for a task), `tree`, `list`, `load` (body on demand), `stats`, `sync`. Adopt/restore/category/enable/disable are CLI/GUI only. Hidden when `skills.enabled=false`. |
| `settings` | Read-only flags/settings and local health: `list`, `get`, `status`, `doctor`. Changes happen in GUI/CLI. |
| `ext` | Read-only extension hub: `list`, `describe`. Install/integrate/remove happen only in GUI/CLI after explicit user confirmation. Hidden when `extensions.enabled=false`. |
| `roll` | Append-only rolling context: `append` raw chunks, `compact` only the uncompacted tail (caller summary of that tail, or deterministic extractive), `render` stable prefix + tail, `status`, `expand` (raw text behind a block), `decide` (record a decision), `rebase` (explicit cache-invalidating block merge), `list`. Hidden when `rolling.enabled=false`; reset is CLI/GUI-only. |

The full agent protocol ships as a lazily-loaded skill (`skills/cortex/SKILL.md`) and is also available as an MCP resource at `cortex://protocol`.

### How the skill tells the agent to work
1. **Context first** — call `context_pack` for the task; read only what it returns and cite node ids.
2. **Truth rules** — never present unverified/hypothesis nodes as facts; verified/derived needs evidence; record contradictions instead of overwriting.
3. **Remember once** — store facts, decisions, dead ends, file summaries, sources, claims and ideas as you learn; never retry a confirmed dead end without new evidence.
4. **Checkpoint → change → verify** — snapshot before risky edits; after checks call `verify`; on failure the checkpoint auto-rolls back, so the next attempt starts from clean state. Run `hygiene` at the end.
5. **Research & ideation** — store sources first, then claims linked to them; for ideas, check dead ends and constraints, score novelty/impact/feasibility in `meta`, and record rejected ideas.

---

## CLI cheat sheet

```bash
cortex usage                    # what your agents used, by day and model
cortex sessions [ID]            # earlier agent sessions here, step by step
cortex checks allow test "npm test"   # agents may start it by its name
cortex everywhere MEMORY_ID     # this memory holds in every project (--off)
cortex init                              # init DB + register current dir as project
cortex integrate opencode [--apply|--revoke]  # preview / apply / revoke any supported host (opencode, claude-code, cursor, codex)
cortex integrate list                    # status + per-target apply hints for all four hosts
cortex hook install [--scope project] [--yes]  # Claude Code skill-routing + session-brief hooks
cortex hook install --pi --yes           # the same helpers for the Pi coding agent
cortex undo [ID] [--list] [--yes]        # revert one destructive shell command (preview by default)
cortex lint                              # stale, unproven and duplicate memories
cortex code reasons [PATH] [--save]      # WHY/NOTE/HACK/FIXME comments; --save proposes them for review
cortex skills packages [--allow P]       # guides shipped inside installed npm packages
cortex skills self-test                  # test the router with the skills' own evaluation prompts
cortex skills route "prompt" [--explain] # which skill would the hook name?
cortex status                            # project, graph, truth, context savings, safety, DB size
cortex remember --kind fact --title "..." --content "..." --status verified --source-url https://...
cortex update n_... --content "updated text" --status verified   # explicit re-verify required for verified edits
cortex forget n_... --yes                # delete a node (irreversible)
cortex merge n_KEEP n_OTHER --yes        # two memories that say the same become one
cortex search "backup at night" --kind document  # Markdown, JSON, YAML and TOML files of the project
cortex import ~/notes                    # Markdown notes or an earlier export; shows first, --yes takes them in for review
cortex search "wal timeout" --limit 5
cortex model connect http://localhost:11434 embeddinggemma  # optional: your own model finds other words too
cortex model status                      # which model, how much is prepared; also test, build, off
cortex pack "fix WAL busy timeout in src/db.rs" --budget 800 --file src/db.rs
cortex pack "fix WAL busy timeout" --preview --json --explain
cortex check-quote n_... "exact source text" --before "optional prefix" --after "optional suffix"
cortex checkpoint create "before auth fix"
cortex checkpoint list
cortex checkpoint rollback c_...         # dry run: lists files to restore/remove
cortex checkpoint rollback c_... --yes   # apply; creates recovery checkpoint first
cortex verify "unit tests" --result fail --checkpoint c_... --command "cargo test"   # exits 2 on fail/error
cortex hygiene scan                      # exits 2 when suspected secrets are found
cortex hygiene clean --yes               # only high-confidence junk files (skips git-tracked files)
cortex mcp                               # MCP stdio server (auto-detects project from cwd)
cortex task start "fix WAL busy timeout" [--budget 1200] [--file src/db.rs] [--preview] [--json]
cortex task finish --result pass --name "cargo test" --memory '{"kind":"fact","title":"...","content":"..."}' --capture --json
cortex workspace tree | grep "<pattern>" # ignore-aware bounded workspace inspection
cortex workspace apply --op '{"action":"create","path":"notes.md","content":"..."}' --json  # preview + previewToken
cortex workspace apply --op '{"action":"create","path":"notes.md","content":"..."}' --yes --token <token>
cortex evidence <node-id> [--json]        # approved support/contradiction/pin trail (no status change)
cortex integrate claude-code|cursor|codex [--apply|--revoke]  # preview default; comment-preserving merge, backup
cortex doctor                            # sqlite integrity, writable data dir, workspace, links, hooks and health issues
cortex backup ~/cortex-backup.db         # verified, private SQLite copy; excludes blobs/ and managed skill files
cortex skill show                        # print the bundled protocol skill
cortex eval                              # deterministic v1 frozen fixtures (exact rank/pack/negative assertions + Recall@5/MRR)
cortex eval --agent-loop [--trials 3] [--bootstrap-resamples 10000] [--json]  # local agent-loop tool-call eval
cortex demo                              # create/reuse the safe demo project for the GUI
cortex diagnostics export [--out DIR]    # content-free local JSON bundle for development feedback
cortex usage --claude                    # tokens and list-price estimate from Claude Code transcripts (read-only)
cortex diagnostics show                  # all Cortex projects; host usage excluded unless --include-host-usage
cortex remember --kind fact --title "..." --content "..." --capture  # store a pending capture (hidden until reviewed)
cortex review list [--state pending|approved|rejected|all] [--kind fact] [--json]
cortex review show <id> --json           # review metadata + append-only event history
cortex review approve <id> --reason "verified" --evidence test --ref "cargo test review_queue"
cortex review reject <id> --reason "not useful"   # tombstone: kept in history, hidden from recall

# Phase 3
cortex settings list [--category code]    # inspect flags; set <key> <value>, reset <key>, get <key>
cortex settings status | doctor [--json]  # compact health status / coded diagnostic issues + hints
cortex skills scan                        # read-only index of installed SKILL.md files
cortex skills stats | tree | search "<task>" | list --category coding/backend | load <id>
cortex skills adopt --scope global --yes  # move host skills into Cortex's hidden vault (restore reverses)
cortex skills restore [ids...] | category <id> <path> | enable|disable <id>
cortex code index | stats | search "<symbol>" | read --id <id> | outline <path> | refs <symbol>
cortex code edit --id <symbol-id> --text-file fix.txt   # checkpoint + hash guard + reindex
cortex savings [--json] [--reset]         # token savings ledger with labels + disclaimer
cortex ext list | show deskdive | plan deskdive
cortex ext install deskdive --yes         # pinned GitHub asset, SHA-256 verified, no shell script
cortex ext integrate deskdive             # merge mcp.servers.deskdive into OpenCode (backup, no-clobber)
cortex ext unintegrate deskdive           # remove that entry only
cortex ext add --id my-mcp --name "My MCP" --entry '{"type":"local","command":["my-mcp","serve"]}'
cortex optimize                           # requantize legacy embeddings + VACUUM, report bytes before/after

# Phase 4 — rolling context (append-only incremental compaction)
cortex roll append main --kind tool --text "cargo test output ..."
cortex roll compact main --summary "Only the uncompacted tail: tests fail at parser.rs:44 ..."
cortex roll render main                   # stable prefix blocks + raw tail
cortex roll render main --budget 800 --json             # separate view with archive references
cortex roll expand main --block 3 --generation <generation> --limit 8
cortex roll status main | list            # counts, saved tokens, prefix hash, rebase hint
cortex roll decide main --key storage --text "Use WAL" --expected-active d1   # CAS; mismatch = structured conflict
cortex roll rebase main --summary "Merged summary"   # explicit; invalidates cached prefix once
cortex roll reset main --yes              # destructive stream reset
```
Global flags: `--data-dir <dir>` (or `CORTEX_HOME`), `--project-dir <dir>` (or `CORTEX_PROJECT_DIR`). Some commands accept `--json`.

An applied rollback exits nonzero when files could not all be restored or safely removed. With `--json`, the process still prints the outcome and recovery checkpoint before exiting. To inspect a database-only backup, copy it as `cortex.db` into a fresh profile and pass that directory as `--data-dir`. Restoring changed checkpoint files also requires the matching `blobs/` directory. Take backups beneath directories controlled by you or the system.

The budgeted rolling view leaves active decisions and the uncompacted tail intact. It keeps summaries when their archive is incomplete and reports an error if the required material does not fit. Use the `archiveGeneration` shown in JSON together with the project, stream and block number. References survive a subsequent rebase; reset invalidates that generation. For sequential pages, pass `nextAfterChunk` as `--after-chunk` with the same generation. Legacy expansions by block number alone are unpaged and cannot distinguish a reset.

`check-quote` reports whether a unique exact match exists in the source file currently associated with the memory. The optional prefix and suffix disambiguate repeated text, following the [W3C Text Quote Selector](https://www.w3.org/TR/annotation-model/#text-quote-selector) pattern. The check does not change the memory's status.

---

## Security & privacy posture (summary)

- **Local-only by design**: no network calls at runtime except the explicit, user-confirmed Extension Hub install (fixed pinned HTTPS URL, size + SHA-256 verified, no shell script) and, only if you connect one, a text model: on the same computer, or of a provider over HTTPS with your own key. The GUI has no shell/filesystem/HTTP plugins and only narrow, validated Tauri commands via `core:default` capabilities. Skills are scanned read-only until you adopt them; the AI's `settings`/`ext` tools are read-only; code edits are hash-guarded and checkpointed by default.
- **Capture ≠ belief**: agent captures can be held as pending candidates (`--capture` / MCP `capture:true` / `capture.review=true`); they are hidden from recall and evidence until a human approves with a reason and closed-set evidence. Rejections are tombstones with append-only events; the MCP tool catalog has no approve/reject tool, so agents cannot self-approve.
- **Local diagnostics (opt-in export, zero telemetry)**: aggregate counters (tools/commands/hooks outcomes, latency buckets, categorical error kinds, savings/usage totals, data-profile counts, bool/int settings) stay in SQLite with 90-day retention; no content, queries, paths, project names, error messages or hardware ids. Export is a manual local JSON file (0600) with a `privacy` declaration; nothing is uploaded automatically and there is no analytics SDK.
- **Secrets**: private keys, provider tokens (`sk-…`), GitHub/AWS/Slack/Google tokens, bearer tokens and generic credential assignments are redacted before persisting memory or printing scan previews. `.env` and other git-ignored files are not scanned/flagged by default; un-ignored sensitive files are flagged high severity.
- **Filesystem**: checkpoint/restore validates relative manifest paths, rejects `..`, absolute paths and symlink-swapped chains, skips symlinks, never follows links outside the workspace, checks blob hashes and bounds decompression. New-file removal on rollback skips files above the snapshot size limit and is disabled when a snapshot was truncated.
- **SQL**: every query is parameterized; FTS5 queries are built only from sanitized alphanumeric tokens and are project-scoped in SQL. `remember` writes the node, FTS row, embedding and all edges in one transaction. Deduplicated re-remembers can promote a hypothesis with evidence and never silently downgrade a verified node.
- **Tauri**: strict production CSP (`script-src 'self'`, `object-src 'none'`, only local IPC/custom-protocol origins in `connect-src`; `style-src` currently allows inline style attributes because React/Three use them), no `dangerouslySetInnerHTML`, external links use `rel="noopener noreferrer"`, error messages do not include file contents or secrets.
- **Config edits**: JSONC edits preserve comments with a CST parser, refuse non-object roots, validate the result, write atomically and back up existing files (mode 0600 on Unix).
- **Open source transparency**: MIT license, reproducible build instructions, `cargo audit` in CI (0 known vulnerabilities in the lockfile at audit time; remaining warnings are transitive Tauri/GTK unmaintained/unsound notices), threat model and independent audit reports linked in [`docs/SECURITY.md`](docs/SECURITY.md).

See [`docs/SECURITY.md`](docs/SECURITY.md) for the full threat model and hardening roadmap, and report vulnerabilities via GitHub Security Advisories (do not open a public issue for an exploit).

---

## Measured in this workspace (see docs/MEASUREMENTS.md)

`scripts/measure.sh` prints the current numbers again (answers, sizes, speed; about two minutes). On 31 December 2026, on an AMD Ryzen 5 4500U:

| What | Result |
|---|---|
| Retrieval, held-out questions | Recall@5 0.828, MRR 0.970 |
| Unrelated questions whose context pack still brings a memory | 1 of 50 new questions (an explicit `search`: 21 of 50) |
| Code search, right file in the top 8 | 19 of 20 (questions used while tuning), 16 of 20 (set aside); on three other projects 24 of 36 (30 December) |
| Search / context pack, 10,000 memories, median | 34.1 ms / 49.0 ms, program start included |
| Code index of this repository | 411 files, 7,653 symbols, 56,168 links in 2.0 s |

The rows below are records of earlier rounds and are not measured again.

| Metric | Result |
|---|---|
| MCP `tools/list` payload | Full 14-tool, default 13-tool (`rolling.enabled=false`) and 10-tool payloads: the gated figures in the "Token-heavy skills" row above (`docs_truth.rs`). v0.1's 7 tools were 4,170 bytes (~952 o200k). |
| Phase 2 v0.1 smoke checks | `initialize` ~3.4 ms; warm `remember` ~1 ms; `context_pack` ~1.3 ms on small DB; checkpoint create <1 ms for demo files; failed `verify` auto-rolled back and removed new files |
| Skill scan (this machine, temp DB) | 54 `SKILL.md` files, 16 categories, ~4,366 catalog tokens, ~105,705 body tokens, 14–103 ms; 0 files modified |
| Code index (this repo) | 61 files, 36,553 lines, ~336,350 full-file baseline tokens, 1,000 symbols, 6,712 edges, 242 ms |
| Context pack + savings (demo DB) | budget 1200 pack: 4,406 bytes / 4,370 chars ≈1,093 tokens vs ~2,575 naive memory baseline → ~1,482 estimated tokens saved for the call; labelled estimate |
| Storage optimizer | int8 embedding blob 389 vs 1,536 bytes (−74.7%); test with 120 legacy embeddings reclaimed >50 KB after requantize + VACUUM |
| Rolling context | Prefix bytes verified byte-identical across append + compact of the new increment; summary compaction 405 → 12 tok in CLI demo; rebase reports `cache_invalidated=true`; decision register auto-supersedes by key / explicit ids, old blocks stay byte-identical, bad refs roll back atomically |
| Demo graph | 44 nodes, 66 edges across 7 brain regions, 1 checkpoint; demo seeding remains idempotent (existing demo assertions pass) |
| Rust tests | all workspace tests pass (`cargo test --locked --workspace`; counts change per round, see CHANGELOG); `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo audit`: 0 known vulnerabilities (8 transitive warnings); `npm audit --omit=dev`: 0; `scripts/security-check.sh`: PASS |
| Desktop GUI | `npm run build` clean: initial JS **499.50 kB** (gzip 141.60 kB) + lazy BrainMap chunk 621.99 kB (gzip 154.36 kB), CSS 97.44 kB (gzip 18.34 kB); Tauri release binary **17,583,720 bytes** (CLI `cortex` 14,074,856 bytes); Playwright walkthrough of project graph tabs, Rolling decisions/supersession/error handling, 6 Settings tabs and lazy BrainMap load, 0 console errors |
| Performance pass | 400 synthetic skills: first sync 27.7 ms (reported 22 ms), incremental sync 6.9 ms (reported 4 ms), MCP start+init 5.9 ms, skill search median 2.0 ms; repo `context_pack` 3.8 ms (auto-index overhead 0.2 ms), code search 0.5 ms; 4,000-node synthetic `search` 14.3 ms / `context_pack` 19.8 ms (still O(N) scan); rolling render 0.18 ms / compact 0.36 ms; initial JS bundle 1,103 → 499.5 kB after lazy BrainMap; decision decide 0.31 ms / render 0.24 ms |

Larger-scale benchmarks are tracked in `docs/MEASUREMENTS.md` and the roadmap.

---

## Repository layout

```
cortex/
├─ crates/core/        cortex-core: SQLite graph, int8 embeddings, context packs, truth ledger,
│                      checkpoints, hygiene, integrations, MCP stdio, skills router/vault,
│                      tree-sitter code brain, savings ledger, extension hub, settings,
│                      rolling context, demo seed
├─ crates/cli/         `cortex` binary (init, integrate, mcp, remember, pack, checkpoint, verify, hygiene, doctor, settings, skills, code, savings, ext, optimize)
├─ crates/app/         `cortex-app`, the native window (rust-glass) for this computer and the server
├─ crates/gui/         Tauri 2 backend of the earlier interface (thin validated commands over cortex-core)
├─ crates/link/        client for the models you connect, on this computer or of a provider
├─ crates/server/      `cortex-server` for Linux: the server edition, with its page for the browser
├─ crates/privd/       `cortex-privd`: small helper that gives the server administrator rights, off until `on`
├─ crates/desk/        `cortex-desk`: optional remote desktop of the server
├─ apps/desktop/       React 19 + TypeScript + Three.js frontend of the earlier interface
├─ skills/cortex/      Compact agent protocol skill (installed by `cortex integrate`)
├─ docs/               Architecture, security/threat model, integrations, measurements, roadmap, screenshots
├─ scripts/            packages, releases, measurements, security checks and the test in a virtual machine
├─ CHANGELOG.md        v0.1.0 feature and security changelog
└─ .github/workflows/  CI: fmt, clippy, tests, frontend build, cargo-audit, npm audit
```

Research notes, audits and design studies are maintained separately from the application codebase.

---

## Roadmap

What comes next, what waits and what was decided against, each with its reason: [`docs/ROADMAP.md`](docs/ROADMAP.md). Earlier rounds: [`docs/HISTORY.md`](docs/HISTORY.md).

Detailed architecture and security decisions: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), [`docs/SECURITY.md`](docs/SECURITY.md), [`docs/INTEGRATIONS.md`](docs/INTEGRATIONS.md), [`docs/ROADMAP.md`](docs/ROADMAP.md).

---

## Contributing

Issues and PRs are welcome — especially adversarial tests, path-safety edge cases, retrieval quality evaluations, accessibility improvements and integrations. Please run `cargo fmt --all -- --check`, `cargo clippy -p cortex-core -p cortex-cli --all-targets -- -D warnings`, `cargo test -p cortex-core -p cortex-cli`, `npm --prefix apps/desktop run build`, and (after building the frontend) `cargo clippy -p cortex-gui -- -D warnings` before opening a PR. By contributing you agree to license your work under MIT.

## License

MIT © Cortex contributors. The shape of the 3D brain comes from another work under CC BY 4.0; see [`NOTICE`](NOTICE). Cortex is an independent open-source project; **"Cortex" is only a working name** with heavy name collision (e.g. cortex.io). A rename (and trademark check) remains an open launch decision.
