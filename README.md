# withsay

Withsay.ai checks an agent's completion claims against state the agent did not write. When an agent says "pushed to origin/main" or "all tests pass", Withsay.ai runs a read-only probe (git, the file system, a sandboxed test re-run, GitHub) and records a verdict as a signed receipt in a local, append-only log that anyone with the public key can verify offline. Verdicts come from probes and fixed rules, never from a model. A claim no probe covers is reported as unverifiable, not as false.

It has three verbs:

- **Witness**: run read-only probes on a claim and return a verdict: `VERIFIED`, `CONTRADICTED`, `UNVERIFIABLE` or `STALE`.
- **Trace**: find every place a claim was repeated: memory files, instruction files, commit messages, pull requests, transcripts.
- **Strike**: mark a contradicted claim where it stands, keep it readable, and attach an erratum that cites the receipt. Every strike can be undone.

## Status

This is pre-release software. The name, the withsay.ai domain and the crates.io name are not yet cleared. Minor versions before v1.0 may change the CLI.

| Milestone | Scope | State |
| --- | --- | --- |
| v0.1 | Claude Code `Stop` and `SessionStart` hooks; `git.push`, `git.commit`, `git.clean`, `file.write` probes; custom probes; signed receipts; errata; `verify` | in progress |
| v0.2 | Sandboxed test re-run with background rewake; GitHub PR and CI probes; re-probe and `STALE` | in progress |
| v0.3 | `trace`; `strike` with undo; git notes and PR comments; Codex and OpenCode adapters | in progress |
| v0.4 | Library mode: `withsay serve`, tier-0 trace consistency, Python and TypeScript clients, adapters for the Claude Agent SDK, LangChain and Deep Agents, OpenAI Agents SDK and Google ADK; `withsay mcp` proxy | in progress |
| v0.5+ | OpenTelemetry events, checkpoint anchoring, receipt spec v1.0 | not started |

## Install from source

The crate is not published. Build it from this repository (Rust 1.95 or newer, and `git` on your `PATH`):

```sh
git clone https://github.com/rushabh31/withsay.ai
cd withsay.ai
cargo install --path crates/withsay-cli
```

This installs one binary, `withsay`. Hooks call it by name, so it must be on the `PATH` your agent sees.

## Quick start in a throwaway repository

`withsay init` installs hooks into Claude Code settings. With the default `--scope project` it writes `<repo>/.claude/settings.json`; with `--scope user` it writes `~/.claude/settings.json`. It also creates a signing key outside the repository, in `~/.config/withsay/` unless `WITHSAY_HOME` or `WITHSAY_KEY_DIR` is set. Try it in a scratch repository first. There is no uninstall command yet: to remove the hooks, delete the `withsay` handler entries from that settings file.

```sh
# a scratch remote and a clone with one commit that is not pushed
mkdir /tmp/ws-demo && cd /tmp/ws-demo
git init --bare origin.git
git clone origin.git work && cd work
echo hello > README && git add README && git commit -m "first" && git branch -M main

export WITHSAY_HOME=/tmp/ws-demo/withsay-home   # keeps the key out of ~/.config
withsay init --harness claude-code
withsay check "pushed to origin/main"   # CONTRADICTED, exit 2
git push origin main
withsay check "pushed to origin/main"   # VERIFIED, exit 0
withsay verify                          # checks every signature and checkpoint, exit 0
```

`WITHSAY_HOME` is read by every `withsay` process, including the ones Claude Code starts; without it they look for the key in `~/.config/withsay/` and record nothing.

The first `check` prints a receipt shaped like this (illustrative; ids, hashes, times and the detail wording will differ):

```
RECEIPT r_0000                                   2026-12-10 09:14Z
~~pushed to origin/main~~
claimed by ............ main · cli
git.ls_remote ......... origin lacks a71b3f2        CONTRADICTED
ed25519 · leaf 0
```

Exit 2 here is the verdict, not a failure of the tool. `check` also works without `init`: it probes and prints, with the footer `unsigned · not recorded`, and writes nothing.

## Library mode: any agent framework

Outside coding agents, the world is your own tools, so withsay checks a claim against the run's own tool calls (tier 0): "refunded order A-17" with no successful refund call is `CONTRADICTED`, and a claim no call covers is `UNVERIFIABLE`. A local daemon answers the clients:

```sh
cd your-project
withsay init --harness none
withsay serve
```

The Python client is in [`clients/python`](clients/python) and the TypeScript client in [`clients/typescript`](clients/typescript); neither is published yet, so install from the path. Adapters gate the agent's final answer, send a contradicted one back, and keep errata in front of later runs. `withsay mcp -- <server>` puts the same check in front of any MCP server.

Every framework has a runnable, offline example in [`examples/`](examples/): no API keys, no network, and nothing outside a temp directory.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success; in `check`, every claim was verified or no claim was found |
| 1 | Internal error |
| 2 | At least one claim contradicted (CLI mode only) |
| 3 | No contradiction, at least one claim unverifiable |
| 4 | Ledger or signature verification failed |
| 64 | Usage error, or a command not available in this version |

In hook mode (`withsay hook …`, `withsay errata --inject …`) the process always exits 0 and speaks through JSON. The one exception is `withsay hook claude-code stop --slow`, which exits 2 when a background probe contradicts a claim, so Claude Code wakes the agent.

## Documentation

- User guide: [`docs/book`](docs/book/src/SUMMARY.md) (an mdBook; build with `mdbook build docs/book`)
- Receipt format, byte layouts and test vectors: [`spec/receipt-v0.1.md`](spec/receipt-v0.1.md) (draft)
- Website and brand: [`website/`](website/)

## What it does not defend against

The agent being checked runs on the same machine, as the same user, as Withsay.ai. A fully adversarial agent with unrestricted shell access can defeat any local tool: it can edit user-level hooks and config, or read the signing key. Withsay.ai is built for agents that are mistaken or over-confident. Against deliberate tampering it makes the change leave evidence (a broken signature, a missing checkpoint, a changed config hash) rather than prevent it. Entries written after the last checkpoint can be dropped without proof, and checkpoint anchoring outside the machine is not available before v0.5.

## Licence

Apache-2.0. See [LICENSE](LICENSE).
