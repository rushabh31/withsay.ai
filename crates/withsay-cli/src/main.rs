//! The `withsay` binary (contract §10).

mod cmd;
mod install;
mod pipeline;
mod render;

use clap::{Parser, Subcommand, ValueEnum};
use std::io::Write;
use std::path::PathBuf;
use withsay_core::exit;

#[derive(Parser)]
#[command(
    name = "withsay",
    version,
    about = "Checks an agent's completion claims against state the agent did not write."
)]
pub struct Cli {
    #[command(flatten)]
    pub g: Global,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(clap::Args, Clone, Default)]
pub struct Global {
    /// Machine-readable output.
    #[arg(long, global = true)]
    pub json: bool,
    #[arg(long, global = true)]
    pub no_color: bool,
    #[arg(long, global = true)]
    pub no_banner: bool,
    /// Print nothing; the exit code carries the result.
    #[arg(short, global = true)]
    pub quiet: bool,
    #[arg(short, global = true)]
    pub verbose: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Scope {
    User,
    Project,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AnchorArg {
    None,
    GitRemote,
    Rekor,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// Generate the key, create .withsay/, install hooks.
    Init {
        #[arg(long, value_delimiter = ',', default_value = "claude-code")]
        harness: Vec<String>,
        #[arg(long, value_enum, default_value = "project")]
        scope: Scope,
        /// Stored in config; no effect before v0.5.
        #[arg(long, value_enum)]
        anchor: Option<AnchorArg>,
    },
    /// Witness the claims in TEXT (`-` = stdin), or show the last recorded session.
    Check {
        text: Option<String>,
        #[arg(long)]
        probe: Option<String>,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        allow_unsandboxed: bool,
    },
    /// Verify the ledger offline.
    Verify {
        ledger: Option<PathBuf>,
        #[arg(long)]
        key: Vec<String>,
        #[arg(long)]
        against: Option<String>,
    },
    /// Internal entry point for harness hooks.
    Hook {
        harness: String,
        event: String,
        #[arg(long)]
        slow: bool,
    },
    /// List, inject or withdraw errata.
    Errata {
        #[arg(long)]
        list: bool,
        #[arg(long, conflicts_with_all = ["withdraw", "list"])]
        inject: Option<String>,
        #[arg(long, conflicts_with = "list")]
        withdraw: Option<String>,
    },
    /// List every occurrence of a claim.
    Trace {
        claim: String,
        #[arg(long)]
        paths: Vec<String>,
        #[arg(long)]
        embeddings: bool,
    },
    /// Plan, show and apply strikes.
    Strike {
        #[arg(required_unless_present = "undo")]
        claim: Option<String>,
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, conflicts_with_all = ["apply", "dry_run"])]
        undo: Option<String>,
    },
    /// Not available in this version.
    Watch {
        #[arg(long)]
        session: Option<String>,
    },
    /// Not available in this version.
    Export {
        #[arg(long)]
        redact: bool,
        #[arg(long)]
        since: Option<String>,
    },
}

/// What a hook invocation prints when anything goes wrong (D11, §10.3), or None outside hook mode.
fn hook_allow_form(args: &[String]) -> Option<&'static str> {
    let pos: Vec<&str> = args
        .iter()
        .skip(1)
        .map(String::as_str)
        .filter(|a| !a.starts_with('-'))
        .collect();
    match pos.first() {
        Some(&"hook") if pos.get(2) == Some(&"pre-compact") => Some(""),
        Some(&"hook") => Some("{}"),
        Some(&"errata") => {
            let i = args
                .iter()
                .position(|a| a == "--inject" || a.starts_with("--inject="))?;
            let harness = match args[i].strip_prefix("--inject=") {
                Some(h) => h,
                None => args.get(i + 1).map(String::as_str).unwrap_or(""),
            };
            // OpenCode takes plain text; empty means "nothing to add".
            Some(if harness == "opencode" { "" } else { "{}" })
        }
        _ => None,
    }
}

fn main() {
    pipeline::start();
    let args: Vec<String> = std::env::args().collect();
    let hook = hook_allow_form(&args);
    let cli = match Cli::try_parse_from(&args) {
        Ok(c) => c,
        Err(e) => {
            if let Some(allow) = hook {
                eprintln!("withsay: {}", e.kind());
                print_allow(allow);
                std::process::exit(exit::OK);
            }
            let _ = e.print();
            std::process::exit(if e.use_stderr() {
                exit::USAGE
            } else {
                exit::OK
            });
        }
    };
    // A panic (e.g. `print!` into a closed pipe) is exit 0 with the Allow form in hook mode
    // (D10) and exit 1 otherwise, never Rust's 101.
    let code = match (std::panic::catch_unwind(|| cmd::run(cli)), hook) {
        (Ok(c), _) => c,
        (Err(_), Some(allow)) => {
            print_allow(allow);
            exit::OK
        }
        (Err(_), None) => exit::INTERNAL,
    };
    std::process::exit(code);
}

/// Unlike `print!`, never panics: a closed stdout (EPIPE) is ignored.
fn print_allow(allow: &str) {
    let _ = write!(std::io::stdout().lock(), "{allow}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    #[test]
    fn hook_mode_detection() {
        assert_eq!(
            hook_allow_form(&argv("withsay hook claude-code stop")),
            Some("{}")
        );
        assert_eq!(
            hook_allow_form(&argv("withsay hook claude-code pre-compact")),
            Some("")
        );
        assert_eq!(hook_allow_form(&argv("withsay --bad hook x")), Some("{}"));
        assert_eq!(
            hook_allow_form(&argv("withsay errata --inject claude-code")),
            Some("{}")
        );
        assert_eq!(
            hook_allow_form(&argv("withsay errata --inject=opencode")),
            Some("")
        );
        assert_eq!(hook_allow_form(&argv("withsay errata --list")), None);
        assert_eq!(hook_allow_form(&argv("withsay check --nope")), None);
    }

    #[test]
    fn clap_definitions_are_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        assert!(Cli::try_parse_from(argv("withsay strike --undo E-0001")).is_ok());
        assert!(Cli::try_parse_from(argv("withsay strike")).is_err());
        assert!(Cli::try_parse_from(argv("withsay errata --inject x --withdraw y")).is_err());
        assert!(Cli::try_parse_from(argv("withsay check --json hi")).is_ok());
    }
}
