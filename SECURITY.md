# Security Policy

## Reporting a vulnerability

Please report security issues privately through **GitHub Security Advisories → Report a vulnerability** for this repository. Do not open a public issue containing exploit details.

Include: affected version/commit, operating system, reproduction steps or a proof-of-concept, impact, and any suggested fix. We aim to acknowledge reports within 72 hours and to ship a fix or mitigation for high-severity issues before public disclosure. Please give us a reasonable window to release a fix before publishing details.

## Scope

In scope: the Rust core (`crates/core`, `crates/cli`), the Tauri backend (`crates/gui`) and desktop frontend (`apps/desktop`), the bundled skill (`skills/cortex`), and the OpenCode/Claude Code/Cursor/Codex integration commands.

Out of scope: vulnerabilities in third-party hosts or model providers, issues requiring a compromised local user account or physical access to an unlocked machine, and social-engineering scenarios that do not involve Cortex code.

## Full security documentation

Our threat model, implemented controls, known limitations and hardening roadmap live in [`docs/SECURITY.md`](docs/SECURITY.md). Independent audit reports are maintained privately by the project maintainers and summarised in the release checklist.
