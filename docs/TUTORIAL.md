# Ten minutes with Cortex

You need Rust 1.92 or newer, a project under git, and one coding agent (Claude Code or OpenCode here).

## 1. Install and connect

```bash
cargo install --path crates/cli --locked
cd ~/projects/my-app
cortex init
cortex integrate opencode --apply      # or: cortex integrate claude-code --apply
cortex hook install --yes              # Claude Code only: notes and undo by itself
```

`cortex doctor` says what is connected and what is missing.

## 2. Let it remember

Work with your agent as usual. It writes down decisions, facts and dead ends by itself. You can do it, too:

```bash
cortex remember --kind decision --title "Prices are stored without tax" --content "Tax is added when a bill is printed."
cortex search "tax"
```

The next session begins with what matters for its task. `cortex pack "print a bill"` shows what an agent would get.

## 3. Take back a mistake

```bash
cortex checkpoint create "before the change"
# ... the agent changes ten files and the tests fail ...
cortex checkpoint list
cortex checkpoint rollback CHECKPOINT_ID
```

With the hooks, a command such as `rm` is covered as well: `cortex undo` shows what it changed or deleted, `cortex undo --yes` brings it back.

## 4. Let checks speak for themselves

```bash
cortex checks allow test "npm test"
```

From now on an agent can start this check by its name, and what is recorded is what really came out. The command runs with your rights, also for an agent in a sandbox; leave it out if you lock agents in for safety.

## 5. Look around

```bash
cortex sessions          # what your agents did here, step by step
cortex usage             # what OpenCode used, by day and model; `--claude` for Claude Code
cortex-app               # the same and more in a window
```

In the window, the Brain Map shows memories and code together; its time slider shows how they grew. The Truth Ledger tells what is proven and what is only believed, and holds the proposals that wait for you.

## 6. A server of your own, if you want one

Make the packages with `scripts/package.sh`, install `cortex-server` (terminal only) or `cortex-server-desktop` on a Linux machine, and connect:

```bash
cortex-server pair               # on the server: shows a code
cortex server connect CODE       # on your computer
cortex server task "find last month's invoice"
```

More about it in the [README](../README.md#6-optional-the-server-program-linux).
