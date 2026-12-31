# Decisions behind the roadmap (30 Dec 2026)

**What this is.** Before any roadmap code, 20 areas were each researched by two independent models, on the web and in similar projects. This page keeps what was decided, why, and what would change it. Claims marked ✔ were checked again at the source on 30 Dec 2026; the rest rests on the research reports. **Before code is written for an area, its sources are read again**, because versions and prices move.

Decisions that change what the owner gets are proposals until the owner confirms them; they are listed at the end.

## The computer edition

| Area | Decision | Why | What would change it |
|---|---|---|---|
| App shell | A native window with `rust-glass` 0.5.1 (`crates/app`), ordered by the owner on 30 Dec 2026. The Tauri app stays until the new one has proven itself, and the server keeps its page for the browser | Everything runs in one program without a browser inside. Known price: the kit has one maintainer and announces breaking changes, so its version is pinned; it needs Vulkan or another way to the graphics card, and without one the server opens its page instead; under Wayland it offers no dropping of files and no own icon in the task bar | The kit is given up, or a common computer cannot draw it |
| Interface kit | Hand-written CSS stays. A headless library only for a new hard widget | The look is already consistent; a styled kit would replace it without a gain for the user | Three or more hard widgets at once |
| Languages | Own dictionary with types, no library | Two languages; a missing text already fails the build | A third language |
| Brain Map | three.js on WebGL2; typed links, "why this link", a list that does the same without 3D | Orientation is its job; everything must also work without dragging | A task test with 5 to 8 people |
| Code knowledge | tree-sitter and full-text search; no language server, SCIP, embeddings or graph database | The misses come from ranking and split names, not from missing machinery | The held-out set stays below 26 of 30 after ranking work |
| Memory search | Hash embeddings stay a helper: a hit from them alone does not enter an answer | They match letters, not meaning, and bring unrelated memories | A frozen set of at least 60 questions, 15 of them without an answer |
| Text model | None inside Cortex; the user can connect one that runs on the same computer (decided by the owner, 30 Dec) | Cortex must run on every kind of computer. Similar projects either bundle a model of 100 MB and more or need a cloud key; `/v1/embeddings` is what Ollama, LM Studio and llama.cpp share | Measured on 30 Dec: a clear gain (`MEASUREMENTS.md`). None |
| Cost | Fewer turns first; the text Cortex adds must be byte-stable; no compressing proxy | The paired test showed that extra calls were the cost | A measured gain on new tasks |
| Undo | Own store, conflict-aware; say "not covered" for commands whose effect cannot be known | A wrong promise is worse than a named limit. OpenCode has its own undo, so Cortex builds none there | A labelled set of real losses |
| Checks | A result behind a pipe is "unverified", never a pass | The pipe hides the exit code | Hosts reporting the status of every part |
| Tests of Cortex itself | Main number: cost per solved task, paired, on tasks not used for tuning | Token percentages hid a cost increase before | none |

## The server edition

| Area | Decision | Why | What would change it |
|---|---|---|---|
| Engine | ACP over stdio. First candidate Codex through `agentclientprotocol/codex-acp` ✔, second Qwen Code. OpenCode only if it passes the test | A forged approval survived the summary in 87 to 100% of attempts in five harnesses including OpenCode, and in 0% in Codex, Gemini CLI, Qwen Code and Continue ✔ | The forged-approval test (M0) |
| First system | Linux; others when needed (decided by the owner, 30 Dec) | Most servers run it | Users on another system |
| Form | One program with an icon, also on the server itself (decided by the owner, 30 Dec). A click starts it and opens its page in the browser, signed in. Without a desktop the same program prints a one-time link. Start at boot is a switch: a service of the user, no administrator rights | Syncthing and Ollama work this way. A window of its own (Tauri) would need WebKitGTK on a server. systemd lets every user keep an own service running after logout (`set-self-linger`, checked in its policy file) | Need for a tray icon or an own window |
| First chat | With the owner's own model on the same computer, no tools, plain text | Costs nothing, needs no key, and without tools there is no approval to forge, so it does not depend on M0 | none |
| Memories in the chat | Off until a project is chosen for the chat; the existing context pack in front of the question; titles shown under the answer; no answer if they cannot be read | Open WebUI puts stored memories into every turn; its documentation shows no list of what an answer got. Here the owner sees it | Tried with one small model: useful, but it can still misread a memory |
| Core | A small HTTP/1.1 reader on tokio and `httparse`; the page asks for news three times a second instead of a stream. axum when several people or a public address need more. SQLite, jobs in SQLite, server-sent events with numbered messages | One owner, one machine; no second database to back up | More than one server |
| Sign-in | First: one-time link, then a revocable sign-in per browser. With keys and chat: passkeys over a trusted HTTPS address; pairing and revocation before chat | A browser cannot check a pinned key from a QR code, so the earlier LAN plan does not work in a browser | A native client |
| Chat | Own components, own versioned message parts; the run belongs to the server and survives a closed page | A lost connection must not lose work | none |
| Approvals | Kept outside the conversation, bound to the exact parameters, single use, short life | A summary is never permission | none |
| Models and keys | Thin adapter inside the server, fixed provider addresses, budget with hard stop, keys encrypted one by one | A gateway product adds an attack surface for one user | Many users |
| Sandbox | bubblewrap, seccomp and cgroups under a hardened unit; no network by default; refuse to run when missing | The engine executes text from the web | none |
| Security agent, CrowdSec, root helper | Not in the first release | More rights and more data leaving than one tunnelled user needs | A public address |
| Backup | Backup **and** a tested restore before the first key or chat is stored | Later is too late | none |
| File vault | Own crate and database, originals never changed, 30-day bin, rules instead of an LLM | See the open differences below | A 50-question test with the owner's own files |
| Connectors | RSS and YouTube feeds, IMAP, GitHub, read-only | No sending, so no wrong mail | Owner's need |
| Remote desktop | Not a product; one page that explains how to link an existing tool | Large risk, solved by others | none |
| Research gate | Coverage and receipts decide, not a number of sources; built with the first server research job | Fixed quotas produce padding | none |
| Several agents | One agent by default; "says done" and "checked" are different states | No evidence that more agents solve more here | Two people writing in one project |
| Two packages | `cortex-server` for the terminal, `cortex-server-desktop` also with the page. The server starts with the computer unless turned off and opens nothing; the page opens at login only if asked | Owner's decision, 30 Dec. Two builds of one program instead of an add-on, so that one click installs either | none |
| Package | `.deb` (a click installs it on Debian and Ubuntu) and `.tar.gz`, made by `scripts/package.sh` | An AppImage needs FUSE, which small servers often lack; Flatpak is made for desktops | Users of other systems |
| Release | New name first; Linux x86_64; archive with checksum, attestation and parts list; no `curl \| sh` | `cortex` is taken on crates.io ✔ and npm ✔ | none |

**Open differences between the researchers**, to be settled by a small trial when the area starts: Markdown renderer of the chat; PDF pages as pictures or PDF.js on its own address; text recognition on or off at first; vault encryption on or opt-in.

## Dropped from the roadmap

- Architecture rules: the user would have to write them.
- Database map: one very small experiment, no better accuracy.
- `cortex://memory` links: convenience only, no request.
- Remote desktop as a product, a voice mode, a kanban board, inbound chat control.
- Command undo for OpenCode: the host has its own.

## Waiting for the owner

1. A download for automatic accessibility tests (`axe-core`). The Tauri update is done.
2. A product name before anything is published.
3. The engine test (M0) costs model usage on an account.
4. The remaining server decisions above (keys, chat, sandbox, vault), before that code is written.
5. The paired test: on hold until he has looked at the work.
