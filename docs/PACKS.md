# Packs: add a feature to the server without changing Cortex

A pack is one folder. It can bring programs with tools, screens, jobs for the agent, feeds and skills, in any mix. It needs no Rust and no build of Cortex.

```bash
cortex-server pack new my-pack     # writes a small pack that works
cortex-server pack check my-pack   # says what is wrong, or shows what the owner will see
cortex-server pack add my-pack     # adds it; again after each change
cortex-server pack open Countdown "Days left"
cortex-server pack remove Countdown
```

From a connected computer the same words follow `cortex server pack`; a folder is then one on the server. On the page and in the window packs are under **Tools**.

## The folder

```
my-pack/
  cortex-pack.toml      what the pack brings
  countdown.py          a program, in any language
  skills/NAME/SKILL.md  what the agent should know, if anything
```

The example that `pack new` writes explains each entry of `cortex-pack.toml` in place. In short:

| Entry | Gives | Has |
|---|---|---|
| top of the file | the pack itself | `name`, `about`, `version` |
| `[[tool]]` | a program that speaks MCP over its input and output, or an address | `name`, `command` or `url`, `network`, `secrets` |
| `[[screen]]` | a page with the answer of one tool | `title`, `tool`, `call`, `input`, and `[[screen.field]]` with `name`, `label` |
| `[[job]]` | something the agent does at set times | `title`, `text`, `when` |
| `[[feed]]` | news or a calendar | `title`, `address`, `reads` |

A word that is not in this table is refused, because the owner would not see what it means. A screen shows a JSON list of objects as a table (up to 500 rows and 12 columns) and everything else as text; HTML is never run.

## What a pack may do

- The owner sees its programs, jobs, feeds, skills and files before it gets in. If something changed between looking and adding, it is not added.
- Programs run shut in: they see the folder of the pack (read only), a home folder of their own, and nothing else of the owner. The internet is closed unless `network = true`, which the owner sees.
- The agent uses the tools of a pack like those of any connected program: it asks first, until the owner decides otherwise for a tool.
- `secrets` are names only. The owner types the values afterwards; never put a key into the folder.
- If its files change after it was added, its programs do not run until the owner adds it again. A new version keeps the keys and the choices of the owner.
- Removing it takes its programs, their keys, jobs, feeds and skills along.
- The agent can neither add nor propose a pack.

## Sharing one

Put the folder into a git repository or a ZIP file. Others give its `https://` address in the place of the folder. There is no store and no automatic update: whoever uses it looks for a newer one and sees again what is in it.

## When a pack is not enough

A pack cannot change pages of Cortex, its memory or the rules for the agent. For that the code has to change; [`ARCHITECTURE.md`](ARCHITECTURE.md) says which file does what. A new page of the server is one file in `crates/server/src`, its requests in `daily.rs`, and one file each in `crates/server/web` and `crates/app/src/server`. All texts are in English and Turkish.
