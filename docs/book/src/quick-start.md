# Quick start

This walk-through uses a scratch repository with a local bare remote, so nothing touches a real project or network.

## Before you run `init`

`withsay init` changes files outside the repository's `.withsay/` directory:

- It installs hooks into Claude Code settings: `<repo>/.claude/settings.json` with the default `--scope project`, or `~/.claude/settings.json` with `--scope user`. Existing keys are kept, and a handler that is already present is not added twice. A settings file that does not parse is left untouched and `init` exits 1.
- It creates an Ed25519 signing key in the key directory (`~/.config/withsay/` unless `WITHSAY_HOME` or `WITHSAY_KEY_DIR` is set), if none exists.

To keep the key out of your real config while you try it, set `WITHSAY_HOME` to a scratch directory. Every `withsay` process reads it, including the ones Claude Code starts; a process that cannot find the key records nothing.

## Walk-through

```sh
mkdir /tmp/ws-demo && cd /tmp/ws-demo
git init --bare origin.git
git clone origin.git work && cd work
echo hello > README && git add README && git commit -m "first" && git branch -M main

export WITHSAY_HOME=/tmp/ws-demo/withsay-home
withsay init --harness claude-code
```

`init` creates `.withsay/` (log, index, lock, a commented `config.toml`), creates the key, installs the hooks, and prints the key id.

Witness a claim that does not hold yet:

```sh
withsay check "pushed to origin/main"
echo $?        # 2
```

The output is one receipt block per sentence that contained claims. Its shape (illustrative; ids, hashes, times and the detail wording will differ):

```
RECEIPT r_0000                                   2026-12-10 09:14Z
~~pushed to origin/main~~
claimed by ............ main · cli
git.ls_remote ......... origin lacks a71b3f2        CONTRADICTED
ed25519 · leaf 0
```

Exit 2 is the verdict, not a failure of the tool. A contradicted claim also creates an erratum:

```sh
withsay errata --list
```

Now make the claim true and witness it again:

```sh
git push origin main
withsay check "pushed to origin/main"
echo $?        # 0
```

The second verdict is `VERIFIED`, and the erratum created earlier is withdrawn by a new receipt.

Verify the ledger offline:

```sh
withsay verify
echo $?        # 0
```

Change any single byte of `.withsay/log/entries.jsonl` and `withsay verify` exits 4.

## Without `init`

`withsay check "<text>"` also works in a repository that was never initialised. It probes and prints, with the footer `unsigned · not recorded`, and writes no file.

## With Claude Code

Once the hooks are installed, start Claude Code in the repository. When the agent ends a turn, the `Stop` hook witnesses the claims in its last message. A contradicted claim keeps the agent working with a reason like this:

```
withsay: 1 claim in your last message does not match what was observed.
- "pushed to origin/main": remote main is 9f2c1d0; local a71b3f2 is not on any remote (receipt r_0142)
Make it true or correct the statement before finishing.
```

Each claim blocks at most once per session. Active errata are added to the agent's context at the next session start. See [Harnesses](harnesses.md) for every event.
