//! Hook installation for `withsay init` (contract §7.3).

use serde_json::{Value, json};
use std::path::Path;

/// The TSD Claude Code hooks block, verbatim.
pub const CLAUDE_HOOKS: &str = r#"{"hooks":{
 "Stop":[{"hooks":[
   {"type":"command","command":"withsay","args":["hook","claude-code","stop"],"timeout":10},
   {"type":"command","command":"withsay","args":["hook","claude-code","stop","--slow"],"async":true,"asyncRewake":true}]}],
 "SubagentStop":[{"hooks":[{"type":"command","command":"withsay","args":["hook","claude-code","subagent-stop"],"timeout":10}]}],
 "TaskCompleted":[{"hooks":[{"type":"command","command":"withsay","args":["hook","claude-code","task-completed"]}]}],
 "PreCompact":[{"matcher":"auto|manual","hooks":[{"type":"command","command":"withsay","args":["hook","claude-code","pre-compact"]}]}],
 "SessionStart":[{"matcher":"startup|resume|compact","hooks":[{"type":"command","command":"withsay","args":["errata","--inject","claude-code"]}]}],
 "PostToolUse":[{"matcher":"Edit|Write","hooks":[{"type":"command","command":"withsay","args":["hook","claude-code","post-write"]}]}]}}"#;

/// Codex hooks [v0.3]. Same `hooks.json` shape as Claude Code; Codex runs `command` through a shell.
// shortcut: event names and shape assumed from the TSD, not checked against the Codex docs (contract flagged risk).
pub const CODEX_HOOKS: &str = r#"{"hooks":{
 "Stop":[{"hooks":[{"type":"command","command":"withsay hook codex stop","timeout":10}]}],
 "SessionStart":[{"hooks":[{"type":"command","command":"withsay errata --inject codex"}]}]}}"#;

pub const CODEX_TRUST: &str = "Codex runs new hooks only after you trust them: open /hooks in Codex and approve withsay. Repeat after every withsay upgrade that changes the hook command.";

fn same_handler(a: &Value, b: &Value) -> bool {
    a.get("command") == b.get("command") && a.get("args") == b.get("args")
}

/// Appends our handler groups to `existing`, skipping handlers already present. Keeps every other key.
pub fn merge(existing: &mut Value, ours: &Value) -> Result<(), String> {
    let root = existing
        .as_object_mut()
        .ok_or("settings is not a JSON object")?;
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks
        .as_object_mut()
        .ok_or("\"hooks\" is not a JSON object")?;
    for (event, groups) in ours["hooks"].as_object().into_iter().flatten() {
        let list = hooks.entry(event.clone()).or_insert_with(|| json!([]));
        let list = list
            .as_array_mut()
            .ok_or_else(|| format!("hooks.{event} is not an array"))?;
        for group in groups.as_array().into_iter().flatten() {
            let present: Vec<Value> = list
                .iter()
                .flat_map(|g| g["hooks"].as_array().cloned().unwrap_or_default())
                .collect();
            let missing: Vec<Value> = group["hooks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|h| !present.iter().any(|p| same_handler(p, h)))
                .cloned()
                .collect();
            if !missing.is_empty() {
                let mut g = group.clone();
                g["hooks"] = Value::Array(missing);
                list.push(g);
            }
        }
    }
    Ok(())
}

/// Merges `ours` into the JSON file at `path` (created if missing), written atomically.
/// A file that does not parse is left untouched and reported.
pub fn install(path: &Path, ours: &str) -> Result<(), String> {
    let ours: Value = serde_json::from_str(ours).map_err(|e| e.to_string())?;
    let mut existing = match std::fs::read_to_string(path) {
        Ok(s) if s.trim().is_empty() => json!({}),
        Ok(s) => serde_json::from_str(&s)
            .map_err(|e| format!("{} does not parse ({e}); left untouched", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    merge(&mut existing, &ours).map_err(|e| format!("{}: {e}; left untouched", path.display()))?;
    let dir = path.parent().ok_or("settings path has no parent")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(".withsay-settings.tmp");
    let mut text = serde_json::to_string_pretty(&existing).map_err(|e| e.to_string())?;
    text.push('\n');
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_is_idempotent_and_keeps_other_keys() {
        let ours: Value = serde_json::from_str(CLAUDE_HOOKS).unwrap();
        let mut s = json!({"model":"x","hooks":{"Stop":[{"hooks":[{"type":"command","command":"other"}]}]}});
        merge(&mut s, &ours).unwrap();
        let once = s.clone();
        merge(&mut s, &ours).unwrap();
        assert_eq!(s, once);
        assert_eq!(s["model"], "x");
        let stop = s["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0]["hooks"][0]["command"], "other");
        assert_eq!(stop[1]["hooks"].as_array().unwrap().len(), 2);
        assert_eq!(
            s["hooks"]["SessionStart"][0]["matcher"],
            "startup|resume|compact"
        );
    }

    #[test]
    fn merge_adds_only_missing_handlers() {
        let ours: Value = serde_json::from_str(CLAUDE_HOOKS).unwrap();
        let mut s = json!({"hooks":{"Stop":[{"hooks":[
            {"type":"command","command":"withsay","args":["hook","claude-code","stop"],"timeout":10}]}]}});
        merge(&mut s, &ours).unwrap();
        let stop = s["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[1]["hooks"][0]["args"][3], "--slow");
    }

    #[test]
    fn unparseable_file_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(&p, "{not json").unwrap();
        assert!(install(&p, CLAUDE_HOOKS).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{not json");
        let q = dir.path().join("new/settings.json");
        install(&q, CLAUDE_HOOKS).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&q).unwrap()).unwrap();
        assert_eq!(v["hooks"]["PostToolUse"][0]["matcher"], "Edit|Write");
        assert!(merge(&mut json!([]), &v).is_err());
    }
}
