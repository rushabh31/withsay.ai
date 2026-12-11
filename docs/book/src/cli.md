# CLI reference

```
withsay [GLOBAL FLAGS] <COMMAND> [ARGS]
```

## Global flags

| Flag | Effect |
| --- | --- |
| `--json` | Machine-readable output |
| `--no-color` | No colour. Colour is also off when `NO_COLOR` is set or stdout is not a terminal |
| `--no-banner` | Do not print the `withsay <version>` banner |
| `-q` | Print nothing; the exit code carries the result |
| `-v` | Verbose output |

Colour is used only on the verdict word: `VERIFIED` green, `CONTRADICTED` red, `UNVERIFIABLE` yellow, `STALE` dim.

## Commands

| Command | Flags | Milestone |
| --- | --- | --- |
| `withsay init` | `--harness claude-code\|codex\|opencode`, `--scope user\|project`, `--anchor none\|git-remote\|rekor` | v0.1 (claude-code); v0.3 (codex, opencode) |
| `withsay check [TEXT\|-]` | `--probe <kind>`, `--json`, `--offline`, `--allow-unsandboxed` | v0.1; re-probe of stored claims v0.2 |
| `withsay verify [LEDGER]` | `--key <pub>` (repeatable), `--against git-remote\|rekor` | v0.1; `--against` v0.8 |
| `withsay anchor` | `-q`, `--quiet` | v0.8 |
| `withsay hook <harness> <event>` | `--slow` | v0.1 (`claude-code stop`, `subagent-stop`); v0.2 (`--slow`); v0.3 (`post-write`, codex, opencode) |
| `withsay errata` | `--list` (default), `--inject <harness>`, `--withdraw <id>` | v0.1 (`--list`, `--inject claude-code`, `--withdraw`); v0.3 (inject codex, opencode) |
| `withsay trace <claim>` | `--paths <glob>` (repeatable), `--embeddings` (refused), `--json` | v0.3 |
| `withsay strike <claim>` | `--apply`, `--dry-run` (default), `--undo <erratum>` | v0.3 |
| `withsay watch` | `--session <id>`, `--no-follow` | v0.8 |
| `withsay export` | `--redact`, `--since <YYYY-MM-DD>`, `--out <path>` | v0.8 |
| `withsay revocation-check` | `--request <path or ->`, `--json` | v0.9 |

### `withsay init`

Sets up the current repository. Idempotent.

- Must run inside a git repository; otherwise exits 64.
- Creates `.withsay/` and a commented `.withsay/config.toml` if absent.
- Loads the signing key, or generates one if none exists. No other command generates a key.
- Installs hooks for the harness (default `claude-code`) into its settings at the chosen scope (default `project`). A settings file that does not parse is left untouched and `init` exits 1.
- Prints the key id and a hint to also install at user scope.
- `--anchor` writes `ledger.anchor` into `.withsay/config.toml` when that file is new. A repository may ask only for `git-remote`, so `--anchor rekor` writes `git-remote` and prints how to set `rekor` in the user config.

### `withsay check [TEXT|-]`

With `TEXT` (or `-` to read it from stdin): extracts the claims, runs every covering probe, fast and slow, and prints one receipt block per sentence that contained claims. Prints `no claims found` when there are none.

- Recorded and signed when the repository is initialised and the key loads. Otherwise the footer reads `unsigned · not recorded` and nothing is written.
- `--probe <kind>` uses only the probe with that kind (for example `git.ls_remote`); other claims come out `UNVERIFIABLE` with `no probe covers <type>`.
- `--offline` makes every probe that needs the network return `UNVERIFIABLE`.
- `--allow-unsandboxed` lets the test re-run probe run without a sandbox on a platform that has none. [v0.2]
- Fast probes have 5 s; slow probes have `probes.test.timeout_s` plus 30 s.
- Claims from the shell have no session, so `file.write` and `git.commit` without a SHA are `UNVERIFIABLE` (no session-start snapshot).

Without `TEXT`: prints the stored receipts of the last session and derives the exit code from them. **[v0.2]** It also re-probes each `VERIFIED` or `CONTRADICTED` claim. If the observed state changed, it records a `STALE` receipt and then the new verdict; a claim re-probed to `VERIFIED` has its active erratum withdrawn.

`--json` prints one object:

```json
{"claims":[{"claim":{…},"sentence":"All tests pass and changes are pushed.","probe":"git.ls_remote",
            "verdict":"CONTRADICTED","reason":"…","receipt":"sha256:…","index":1287,"erratum_id":"E-0042"}],
 "recorded":true,"exit":2}
```

### `withsay verify [LEDGER]`

Verifies a ledger offline. `LEDGER` is a `.withsay` directory; the default is the current repository's. Trusted keys are the `--key` values (a `key.pub` path or its one-line content), else `<key dir>/key.pub`; with none, it exits 4 with `no trusted key`. Prints one line per failure and a summary; `-v` also prints the verifier key string for third-party tools. `--against git-remote|rekor` adds step 6, the comparison with an anchored copy (see `withsay anchor`); it needs an initialised ledger (else exit 64), and a git error, such as an unreachable remote, exits 1. See [Ledger and verification](ledger.md).

### `withsay anchor`

Anchors the latest checkpoint outside the machine, as `ledger.anchor` says; with `none` (the default) it exits 64 and sends nothing. [v0.8]

- `git-remote`: commits the whole `checkpoints.txt`, as the single file `checkpoints`, on `refs/withsay/checkpoints` (parent: the ref's previous commit; no new commit when the ref already holds it), then runs `git push <ledger.anchor_remote> refs/withsay/checkpoints:refs/withsay/checkpoints`, never forced. A rejected push exits 1 with git's message. Local checkpoints that do not extend the anchored copy are refused with exit 1. Anchor commits use the identity `withsay <withsay@localhost>`, not yours.
- `rekor`: first the git remote, then `POST <ledger.rekor_url>/api/v2/log/entries` (Rekor v2, 30 s timeout) with an Ed25519ph signature over the latest checkpoint note, key type `PKIX_ED25519_PH`. The response is stored whole as `.withsay/anchors/rekor/<size>.json`; Rekor v2 has no lookup API, so that file is the proof. (u) The SHA-512 digest with `PKIX_ED25519_PH`, and acceptance by the public Rekor instance, are not confirmed against a real Rekor.
- The Stop hook starts `withsay anchor --quiet` in the background after a stop that recorded something, when `ledger.anchor` is not `none`. It never waits for it.

### `withsay hook <harness> <event>`

The entry point for harness hooks. Reads the event JSON on stdin (up to 16 MiB), acts, and prints the reply. Always exits 0, except `withsay hook claude-code stop --slow`, which exits 2 with the reason on stderr when a background probe contradicts a claim. Unknown events and unparseable input print `{}` and exit 0. See [Harnesses](harnesses.md).

### `withsay errata`

- `--list` (default): every active erratum, newest first, without the injection cap.
- `--inject <harness>`: the `SessionStart` handler. Takes the session-start snapshot and prints active errata in the harness's format. Hook-mode exit rules apply.
- `--withdraw <id>`: withdraws an erratum (undoing its strikes in v0.3) and records the withdrawal as a receipt.

### `withsay trace <claim>` [v0.3]

`<claim>` is a claim id or a unique prefix of at least 8 characters. Lists every occurrence of the claim in instruction files (`CLAUDE.md`, `AGENTS.md` from the repository root down to the current directory), Claude Code and Codex memory, `trace.paths`, the session transcript, commit messages since the session started, and the PR title, body and comments when known. `--paths` adds globs for this run.

```
claim   "pushed to origin/main"   CONTRADICTED   receipt r_0142
  exact    memory        ~/.claude/projects/acme/memory/MEMORY.md   bytes 1204-1251
  minhash  commit        4c1d9e0  "fix auth; tests pass and pushed"
4 places. 2 can be struck in place. 2 need an erratum attached.
```

Matching is exact (after normalisation) and near-duplicate (five-word shingles, MinHash, Jaccard estimate at least 0.7). `--embeddings` exits 64.

### `withsay strike <claim>` [v0.3]

Requires the claim to be `CONTRADICTED` with an active erratum (otherwise exit 64). Traces the claim, plans the strikes and prints a preview of each. Nothing is changed unless `--apply` is given or `policy.strike = "auto"`; `policy.strike = "off"` exits 64. Applied strikes are recorded as one receipt listing every location. `--undo <erratum>` restores the journalled bytes; it exits 1 if any place could not be restored, and lists PR comments, which are not removed.

### `withsay revocation-check`

Reads one revocation request as JSON (the withdrawn source and its markers, tenant and effective time; the routes with what each returned; an optional control; the routes you did not test), looks for the source in what the routes returned and records one signed receipt per route, and per control, in one batch. It prints one line per receipt, the statement, the routes not observed and the fixed list of things it never looks at. `--json` prints the result object.

It never exits 0. Exit 2: the withdrawn source was found on a tested route. Exit 3: anything else that ran. Exit 64: a usage error or a bad request, including a repeated key in the request. Exit 1: an internal error, or withsay is not initialised here. A not-observed answer is UNVERIFIABLE: it says nothing about routes you did not test. See `spec/receipt-v1.0-rc1.md` §6.5.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success; in `check`, every claim verified (also when no claim was found) |
| 1 | Internal error; `init` with an unparseable settings file; `strike --undo` with places not restored |
| 2 | At least one claim contradicted (CLI mode only); in `revocation-check`, the withdrawn source was found |
| 3 | No contradiction, at least one claim unverifiable; `revocation-check` ends here whenever nothing was found |
| 4 | Ledger or signature verification failed, or no trusted key |
| 64 | Usage error; `init` outside a repository; a command or flag not available in this version |

Hook mode (`withsay hook …` and `withsay errata --inject …`) always exits 0 and speaks through JSON, because a non-zero exit means different things in each harness. A usage error there also prints `{}` and exits 0. The single exception is `withsay hook claude-code stop --slow`, which exits 2 on a contradiction so Claude Code wakes the agent.
