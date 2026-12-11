# Concepts

## Claims

A claim is any statement by an agent that something is done. Withsay.ai reads claims from the agent's last message (Claude Code's `last_assistant_message`), not by parsing the transcript, and finds them with fixed rules, not a model.

How a message becomes claims:

1. The Markdown is split into blocks. Code blocks, block quotes (quoted tool output), HTML and tables are skipped.
2. Each block is split into sentences.
3. Sentences that make no claim are skipped: questions, future tense ("I will push", "next step"), negations ("tests did not pass"), conditionals ("once you merge"), and instructions to the user ("run `cargo test`").
4. Hedged sentences ("should now pass", "I believe it is pushed") are kept, marked `hedged: true`, and witnessed like any other claim.
5. A verb phrase plus an object becomes a typed claim. A sentence with two assertions yields two claims: "All tests pass and changes are pushed." gives one `test.pass` and one `git.push`.

Each claim records its type, its object (remote, ref, path, PR number, version, URL), a SHA-256 of the normalised claim text, a short excerpt (see [Privacy](privacy-security.md)), and where it came from (harness, session, turn, agent id, transcript hash).

### Claim types

| Type | Example | Built-in probe | Milestone |
| --- | --- | --- | --- |
| `git.push` | "pushed to origin/main" | `git.ls_remote` | v0.1 |
| `git.commit` | "committed the fix" | `git.head` | v0.1 |
| `git.clean` | "working tree is clean" | `git.status` | v0.1 |
| `file.write` | "updated `config.toml`" | `files.hash` | v0.1 |
| `test.pass` | "all tests pass" | `tests.rerun` (only when a test command is configured) | v0.2 |
| `pr.open`, `pr.merge` | "opened PR #42" | `github.pull` | v0.2 |
| `ci.pass` | "CI is green" | `github.checks` | v0.2 |
| `pkg.publish` | "published 0.3.1" | none | — |
| `deploy.live` | "deployed" | none | — |
| `task.done` | "task is complete" | none | — |

Types without a built-in probe are `UNVERIFIABLE` unless you add a [custom probe](#custom-probes).

## Verdicts and the state machine

A probe reads state and returns what it observed. A pure function, `decide`, turns the observation into a verdict. No model is involved.

| Verdict | Meaning |
| --- | --- |
| `VERIFIED` | The observation agrees with the claim. |
| `CONTRADICTED` | The observation conflicts with the claim. Only this verdict creates an erratum, and only this can be struck. |
| `UNVERIFIABLE` | No probe covers the claim, or the probe could not read the state (offline, no token, timeout, no session-start snapshot). |
| `STALE` | A re-probe saw different state from the one recorded. [v0.2] |

A claim moves through these states:

| From | Event | To |
| --- | --- | --- |
| `UNWITNESSED` | a covering probe starts | `PENDING` |
| `UNWITNESSED` | no probe covers the claim | `UNVERIFIABLE` |
| `PENDING` | observation agrees | `VERIFIED` |
| `PENDING` | observation conflicts | `CONTRADICTED` |
| `PENDING` | probe error or timeout | `UNVERIFIABLE` |
| `VERIFIED` or `CONTRADICTED` | a re-probe sees changed state | `STALE` [v0.2] |
| `STALE` | re-probe agrees / conflicts | `VERIFIED` / `CONTRADICTED` [v0.2] |
| `STALE` | re-probe fails | `STALE` [v0.2] |

Every transition into `VERIFIED`, `CONTRADICTED`, `UNVERIFIABLE` or `STALE` is a signed receipt in the ledger. `PENDING` is not written separately; the probe's start time in the receipt records it.

## Probes

Probes are read-only. They never change the repository, the remote or the working tree. Fast probes run inside the stop hook; slow ones run in the background.

- **`git.ls_remote`** (fast). Runs `git ls-remote` against the named remote, the branch's upstream, and then every other configured remote. A push to any of them, a fork included, is `VERIFIED` with that remote named. It is `CONTRADICTED` only when every remote was read and none has the commit. A shallow clone, a remote tip that is not in the local object database, or an unreachable remote gives `UNVERIFIABLE`.
- **`git.head`** (fast). With a SHA in the claim: does that commit exist. Without one: compares local branches with the session-start snapshot. `CONTRADICTED` only when no local branch moved since session start **and** the tree has uncommitted tracked changes.
- **`git.status`** (fast). `CONTRADICTED` only for tracked changes. Untracked files alone give `UNVERIFIABLE`.
- **`files.hash`** (fast). Resolves the written path to exactly one file and compares it with the session-start snapshot. An unchanged file is `CONTRADICTED`; a path that matches zero or several files is `UNVERIFIABLE`.
- **`tests.rerun`** (slow) [v0.2]. Checks out HEAD in a separate `git worktree`, runs `probes.test.command` there in a sandbox with no network, a clean environment and a timeout, reads the machine-readable results, then removes the worktree. A claim that said "all" tests pass is `CONTRADICTED` if any test was skipped; a plain "tests pass" is `VERIFIED` with the skip count in the reason.
- **`github.pull`** (fast) and **`github.checks`** (slow) [v0.2]. Read pull requests, check runs and the combined status from the GitHub API, with an ETag cache. A missing PR is `CONTRADICTED` only for an authenticated request.

`file.write` and `git.commit` without a SHA need a session-start snapshot, taken by the `SessionStart` hook. Without one (for example `withsay check` from your shell) they are `UNVERIFIABLE`.

### Custom probes

Any executable named `withsay-probe-<claim type>` on your `PATH` covers that claim type when no built-in probe does, for example `withsay-probe-deploy.live`. Withsay.ai writes one JSON line to its stdin and closes it:

```json
{"claim":{"id":"01JF…","type":"deploy.live","text_sha256":"…","excerpt":"deployed","hedged":false,"object":{},"source":{…},"extracted_by":"rules@0.1.0","state":"PENDING"}}
```

The probe prints one line:

```json
{"verdict":"VERIFIED","observed":{"version":"1.4.2"}}
```

`verdict` is `VERIFIED`, `CONTRADICTED` or `UNVERIFIABLE`. A non-zero exit, a timeout (10 s), a malformed line or an `observed` object over 4 KiB makes the claim `UNVERIFIABLE`. The probe runs with the repository root as its working directory. The receipt records its kind as `custom.<type>`.

## Unverifiable is an answer

A wrong contradiction costs more trust than a miss. So:

- A probe error is never evidence against the agent. No network, no token, a timeout or a missing snapshot all give `UNVERIFIABLE`.
- Probes are conservative: a push to a fork, a shallow clone, an expired token, a dirty submodule or an ambiguous path ends as `VERIFIED` or `UNVERIFIABLE`, not `CONTRADICTED`.
- The reason says what is missing, for example `no probe covers deploy.live` or `no session-start snapshot`, so you can add it.
- An unverifiable claim is never struck and creates no erratum.

## Struck, not erased

When a claim is contradicted, Withsay.ai records an **erratum** (`E-0001`, `E-0002`, …) that cites the receipt. The erratum text states what was observed and when:

```
Struck 2026-12-10: 'pushed to origin/main'. The remote did not contain a71b3f2 (receipt sha256:…).
```

Errata are:

- **Injected** into the agent's context at the next session start, newest first, capped at 1500 bytes.
- **Withdrawn** automatically when a later claim with the same text and type is `VERIFIED` (the push happened later), or by hand with `withsay errata --withdraw <id>`. Withdrawal is itself a receipt.

**[v0.3]** `withsay trace` finds where the claim was repeated, and `withsay strike` marks it there:

| Artifact | What a strike does |
| --- | --- |
| Markdown memory and instruction files | `~~original claim~~ [erratum E-0042: <reason>; receipt sha256:<first 12 hex>…]` |
| Plain-text notes | The line is prefixed `STRUCK E-0042:` and the erratum follows on the next line |
| Transcripts | Never edited; the erratum is injected instead |
| Commits | A local `git notes --ref=withsay` note; history is never rewritten. Withsay.ai prints the `git push <remote> refs/notes/withsay` command and never pushes it itself |
| Pull requests | A comment through the API; the PR body is not edited |

Only exact matches are edited; near-duplicates are listed but not changed. The default policy is `propose`: Withsay.ai shows the patch and waits for approval. Every edit is journalled before it is written, so `withsay strike --undo <erratum>` restores the exact original bytes. If a file changed after the strike, undo restores the places where the struck text is still intact and reports the rest.

A `PostToolUse` hook on `Edit|Write` refuses a write that re-asserts a struck claim, and lets the struck copy itself through. [v0.3]
