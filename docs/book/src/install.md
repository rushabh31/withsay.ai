# Install

The crate is not published on crates.io, and there are no release binaries yet. Install from source.

## Requirements

- Rust 1.95 or newer (edition 2024).
- `git` on your `PATH`. Withsay.ai reads local refs and objects itself, but asks the `git` binary for remote state so your credential helpers and SSH config apply.
- For the test re-run probe [v0.2]: `sandbox-exec` on macOS (present by default) or `bwrap` (bubblewrap) on Linux. Without one, the probe refuses to run unless you allow unsandboxed runs (see [Configuration](configuration.md)). Windows has no sandbox in this version.

## Build and install

```sh
git clone https://github.com/rushabh31/withsay.ai
cd withsay.ai
cargo install --path crates/withsay-cli
```

This installs one binary, `withsay`. Hook configurations call it by name, so it must be on the `PATH` that your agent harness sees, not only your interactive shell.

Check the install:

```sh
withsay --help
```

## Where files go

| What | Where |
| --- | --- |
| User config | `$WITHSAY_HOME/config.toml`, else `$XDG_CONFIG_HOME/withsay/config.toml`, else `~/.config/withsay/config.toml` (Windows: `%APPDATA%\withsay`) |
| Signing key | `<key dir>/key` and `<key dir>/key.pub`; key dir is `$WITHSAY_KEY_DIR`, else the user config directory |
| System config | `$WITHSAY_SYSTEM_CONFIG`, else `/etc/withsay/config.toml` (Windows: `%PROGRAMDATA%\withsay\config.toml`) |
| Per-repository data | `<repo>/.withsay/` (contains its own `.gitignore`, so git ignores it) |
| Claude Code settings | `$CLAUDE_CONFIG_DIR`, else `~/.claude` |
| Codex settings [v0.3] | `$CODEX_HOME`, else `~/.codex` |

Nothing is written until you run `withsay init`. `withsay check` never creates a key or a `.withsay/` directory.

## Uninstall

There is no uninstall command yet. To remove Withsay.ai:

1. Remove the `withsay` handler entries from the Claude Code settings file that `init` wrote (`<repo>/.claude/settings.json` or `~/.claude/settings.json`).
2. Run `cargo uninstall withsay-cli`.
3. Optionally keep or archive `<repo>/.withsay/` and the key directory. The ledger can only be verified with the public key, so keep `key.pub` if you want to verify old receipts later.
