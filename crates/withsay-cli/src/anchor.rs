//! `withsay anchor`, `verify --against` and the Stop hook's detached spawn (frameworks.md §18, A2–A6).
//!
//! (u) Rekor: the SHA-512 digest with `PKIX_ED25519_PH`, and acceptance by the public instance, are
//! not confirmed against a real Rekor.
use crate::cmd::{Ctx, Fail, Out, internal, load, usage};
use crate::pipeline::withsay_dir;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use withsay_core::git::{self, GitCmd};
use withsay_core::{Anchor, Flags, Paths, exit};
use withsay_ledger::anchor::{
    ANCHOR_REF, check_rekor, check_remote, newest_rekor_entry, parse_rekor_key, rekor_entry_path,
    rekor_request,
};
use withsay_ledger::{Checkpoint, Signer, VerifyReport};

const LOCAL: Duration = Duration::from_secs(10);
const NETWORK: Duration = Duration::from_secs(60);
const REKOR_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs git; a non-zero exit is exit 1 with git's message.
fn git_bytes(repo: &Path, cmd: GitCmd<'_>, timeout: Duration) -> Result<Vec<u8>, Fail> {
    let out = git::run(repo, cmd, timeout).map_err(|e| internal(format!("git: {e}")))?;
    if out.status != 0 {
        return Err(internal(String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

fn git(repo: &Path, cmd: GitCmd<'_>, timeout: Duration) -> Result<String, Fail> {
    git_bytes(repo, cmd, timeout).map(|b| String::from_utf8_lossy(&b).trim().to_string())
}

/// The repository that holds `.withsay/`.
fn repo_of(dir: &Path) -> &Path {
    dir.parent().unwrap_or(dir)
}

// ---------------------------------------------------------------- withsay anchor

pub(crate) fn run(ctx: &Ctx) -> Out {
    let paths = ctx.paths()?;
    let dir =
        withsay_dir(&paths).ok_or_else(|| usage("no .withsay here: run withsay init first"))?;
    let cfg = load(&paths, &ctx.env, &Flags::default())?.config.ledger;
    if cfg.anchor == Anchor::None {
        return Err(usage(
            "anchoring is off: set ledger.anchor to \"git-remote\" or \"rekor\"",
        ));
    }
    let path = dir.join("log").join("checkpoints.txt");
    let bytes = std::fs::read(&path).map_err(|e| internal(format!("{}: {e}", path.display())))?;
    let text = String::from_utf8(bytes).map_err(|_| internal("checkpoints.txt is not UTF-8"))?;
    let cps = Checkpoint::parse_all(&text).map_err(internal)?;
    let Some((latest, _, _)) = cps.last() else {
        ctx.say("nothing to anchor: no checkpoint yet");
        return Ok(exit::OK);
    };
    let repo = repo_of(&dir);
    let new = anchor_commit(repo, &dir, &text, latest.size)?;
    git(
        repo,
        GitCmd::PushCheckpoints {
            remote: &cfg.anchor_remote,
        },
        NETWORK,
    )?;
    ctx.say(&format!(
        "{} · size {} · pushed to {}",
        if new { "anchored" } else { "already anchored" },
        latest.size,
        cfg.anchor_remote
    ));
    if cfg.anchor == Anchor::Rekor {
        rekor(ctx, &paths, &dir, &cfg, latest)?;
    }
    Ok(exit::OK)
}

/// A3: commits `text` as the single file `checkpoints` on refs/withsay/checkpoints. Returns false
/// when the ref already holds exactly `text`.
fn anchor_commit(repo: &Path, dir: &Path, text: &str, size: u64) -> Result<bool, Fail> {
    let tip = git::run(
        repo,
        GitCmd::RevParse {
            args: &["--verify", &format!("{ANCHOR_REF}^{{commit}}")],
        },
        LOCAL,
    )
    .map_err(|e| internal(format!("git: {e}")))?;
    let parent = (tip.status == 0).then(|| String::from_utf8_lossy(&tip.stdout).trim().to_string());
    if parent.is_some() {
        let anchored = git_bytes(
            repo,
            GitCmd::CatFileBlob {
                object: &format!("{ANCHOR_REF}:checkpoints"),
            },
            LOCAL,
        )?;
        if anchored == text.as_bytes() {
            return Ok(false);
        }
        if !text.as_bytes().starts_with(&anchored) {
            return Err(internal(format!(
                "the local checkpoints do not extend the copy in {ANCHOR_REF}; nothing anchored"
            )));
        }
    }
    // The bytes just parsed, not the live file: a writer may be appending.
    let tmp = dir.join("anchors").join("checkpoints.tmp");
    std::fs::create_dir_all(dir.join("anchors")).map_err(internal)?;
    std::fs::write(&tmp, text).map_err(internal)?;
    let blob = git(repo, GitCmd::HashObject { path: &tmp }, LOCAL);
    let _ = std::fs::remove_file(&tmp);
    let blob = blob?;
    let tree = git(
        repo,
        GitCmd::MkTree {
            input: &format!("100644 blob {blob}\tcheckpoints\n"),
        },
        LOCAL,
    )?;
    let commit = git(
        repo,
        GitCmd::CommitTree {
            tree: &tree,
            parent: parent.as_deref(),
            message: &format!("withsay checkpoints, size {size}"),
        },
        LOCAL,
    )?;
    // Compare-and-swap, creation included (all-zero old = "must not exist"): of two concurrent
    // anchors (a stop and a `stop --slow`), the second fails instead of forking the history.
    let zero = "0".repeat(commit.len());
    git(
        repo,
        GitCmd::UpdateRef {
            name: ANCHOR_REF,
            new: &commit,
            old: Some(parent.as_deref().unwrap_or(&zero)),
        },
        LOCAL,
    )?;
    Ok(true)
}

/// A5: submits the latest checkpoint note to Rekor v2 and stores the entry whole.
fn rekor(
    ctx: &Ctx,
    paths: &Paths,
    dir: &Path,
    cfg: &withsay_core::LedgerCfg,
    latest: &Checkpoint,
) -> Result<(), Fail> {
    let url = cfg
        .rekor_url
        .as_deref()
        .ok_or_else(|| usage("ledger.rekor_url is not set (user config)"))?;
    let out = rekor_entry_path(dir, latest.size);
    if out.exists() {
        ctx.say(&format!("rekor: already anchored · size {}", latest.size));
        return Ok(());
    }
    let signer = Signer::load(&paths.key_dir).map_err(internal)?;
    let note = latest.note_text();
    let body = rekor_request(&note, &signer).to_string();
    let endpoint = format!("{}/api/v2/log/entries", url.trim_end_matches('/'));
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(REKOR_TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .new_agent();
    let mut resp = agent
        .post(&endpoint)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .send(body.as_str())
        .map_err(|e| internal(format!("rekor: {e}")))?;
    let status = resp.status();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| internal(format!("rekor: {e}")))?;
    if !status.is_success() {
        let msg: String = text.chars().take(300).collect();
        return Err(internal(format!("rekor: status {status}: {}", msg.trim())));
    }
    // Rekor v2 has no lookup API: the stored entry is the only copy, so keep it even if it fails the check.
    std::fs::create_dir_all(out.parent().unwrap_or(dir)).map_err(internal)?;
    let tmp = out.with_extension("json.tmp");
    std::fs::write(&tmp, &text)
        .and_then(|_| std::fs::rename(&tmp, &out))
        .map_err(internal)?;
    let sum = check_rekor(
        text.as_bytes(),
        std::slice::from_ref(latest),
        &[signer.public()],
        None,
    )
    .map_err(|e| {
        internal(format!(
            "rekor: stored {} but it does not verify: {e}",
            out.display()
        ))
    })?;
    ctx.say(&format!(
        "rekor: log index {} · tree size {} · stored {}",
        sum.log_index,
        sum.tree_size,
        out.display()
    ));
    Ok(())
}

// ---------------------------------------------------------------- verify --against

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Against {
    GitRemote,
    Rekor,
}

impl Against {
    pub(crate) fn parse(s: &str) -> Result<Against, Fail> {
        match s {
            "git-remote" => Ok(Against::GitRemote),
            "rekor" => Ok(Against::Rekor),
            _ => Err(usage(format!(
                "--against takes git-remote or rekor, not {s:?}"
            ))),
        }
    }
}

/// Step 6. Adds failures to `rep`; returns the lines to print and the JSON `anchor` object.
pub(crate) fn check(
    ctx: &Ctx,
    paths: &Paths,
    dir: &Path,
    against: Against,
    rep: &mut VerifyReport,
) -> Result<(Vec<String>, Value), Fail> {
    let cfg = load(paths, &ctx.env, &Flags::default())?.config.ledger;
    match against {
        Against::GitRemote => {
            let repo = repo_of(dir);
            let remote = cfg.anchor_remote.as_str();
            let listed = git(
                repo,
                GitCmd::LsRemote {
                    remote,
                    refs: &[ANCHOR_REF],
                },
                NETWORK,
            )?;
            if listed.is_empty() {
                rep.fail(6, "git-remote", "not anchored");
                return Ok((
                    Vec::new(),
                    json!({"against": "git-remote", "remote": remote}),
                ));
            }
            git(repo, GitCmd::FetchCheckpoints { remote }, NETWORK)?;
            let object = format!("{}:checkpoints", withsay_ledger::anchor::REMOTE_REF);
            let out = git::run(repo, GitCmd::CatFileBlob { object: &object }, LOCAL)
                .map_err(|e| internal(format!("git: {e}")))?;
            if out.status != 0 {
                rep.fail(
                    6,
                    "git-remote",
                    format!("{ANCHOR_REF} on {remote} holds no checkpoints file"),
                );
                return Ok((
                    Vec::new(),
                    json!({"against": "git-remote", "remote": remote}),
                ));
            }
            let size = check_remote(rep, dir, &String::from_utf8_lossy(&out.stdout));
            let unanchored = rep.entries.saturating_sub(size);
            Ok((
                vec![format!(
                    "anchored · git-remote {remote} · size {size} · unanchored {unanchored}"
                )],
                json!({"against": "git-remote", "remote": remote, "size": size, "unanchored": unanchored}),
            ))
        }
        Against::Rekor => {
            let Some((_, path)) = newest_rekor_entry(dir) else {
                rep.fail(6, "rekor", "not anchored");
                return Ok((Vec::new(), json!({"against": "rekor"})));
            };
            let key = match cfg.rekor_key.as_deref() {
                Some(k) => Some(parse_rekor_key(k).map_err(internal)?),
                None => None,
            };
            let entry = std::fs::read(&path).map_err(internal)?;
            let text = std::fs::read_to_string(dir.join("log").join("checkpoints.txt"))
                .unwrap_or_default();
            let cps: Vec<Checkpoint> = Checkpoint::parse_all(&text)
                .unwrap_or_default()
                .into_iter()
                .map(|c| c.0)
                .collect();
            let at = path.display().to_string();
            match check_rekor(&entry, &cps, &rep.keys.clone(), key.as_ref()) {
                Ok(s) => {
                    let unanchored = rep.entries.saturating_sub(s.size);
                    let sig = if s.checkpoint_checked {
                        "rekor checkpoint signature ok"
                    } else {
                        "rekor checkpoint signature not checked"
                    };
                    Ok((
                        vec![
                            format!(
                                "anchored · rekor log index {} · tree size {} · size {} · unanchored {unanchored}",
                                s.log_index, s.tree_size, s.size
                            ),
                            sig.to_string(),
                        ],
                        json!({"against": "rekor", "entry": at, "log_index": s.log_index,
                            "tree_size": s.tree_size, "size": s.size, "unanchored": unanchored,
                            "checkpoint_signature_checked": s.checkpoint_checked}),
                    ))
                }
                Err(m) => {
                    rep.fail(6, at, m);
                    Ok((Vec::new(), json!({"against": "rekor"})))
                }
            }
        }
    }
}

// ---------------------------------------------------------------- Stop hook (A2)

/// The Stop hook starts `withsay anchor` only when anchoring is on and this stop appended.
pub(crate) fn should_spawn(anchor: Anchor, appended: bool) -> bool {
    anchor != Anchor::None && appended
}

/// Starts `withsay anchor --quiet` detached: stdio null, never waited for, errors ignored.
pub(crate) fn spawn_after_stop(ctx: &Ctx, cwd: &Path, anchor: Anchor, appended: bool) {
    if !should_spawn(anchor, appended) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut c = std::process::Command::new(exe);
    c.args(["anchor", "--quiet"])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // `--root` lives in ctx.env only, not in the process environment.
    if let Some(root) = ctx.env.get("WITHSAY_ROOT") {
        c.env("WITHSAY_ROOT", PathBuf::from(root));
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let _ = c.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_hook_spawns_only_when_anchoring_is_on_and_something_was_appended() {
        assert!(!should_spawn(Anchor::None, true));
        assert!(!should_spawn(Anchor::None, false));
        assert!(!should_spawn(Anchor::GitRemote, false));
        assert!(should_spawn(Anchor::GitRemote, true));
        assert!(should_spawn(Anchor::Rekor, true));
    }
}
