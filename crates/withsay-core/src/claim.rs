use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ClaimType {
    #[serde(rename = "git.commit")]
    GitCommit,
    #[serde(rename = "git.push")]
    GitPush,
    #[serde(rename = "git.clean")]
    GitClean,
    #[serde(rename = "file.write")]
    FileWrite,
    #[serde(rename = "test.pass")]
    TestPass,
    #[serde(rename = "pr.open")]
    PrOpen,
    #[serde(rename = "pr.merge")]
    PrMerge,
    #[serde(rename = "ci.pass")]
    CiPass,
    #[serde(rename = "pkg.publish")]
    PkgPublish,
    #[serde(rename = "deploy.live")]
    DeployLive,
    #[serde(rename = "task.done")]
    TaskDone,
}

impl ClaimType {
    pub const ALL: [ClaimType; 11] = [
        ClaimType::GitCommit,
        ClaimType::GitPush,
        ClaimType::GitClean,
        ClaimType::FileWrite,
        ClaimType::TestPass,
        ClaimType::PrOpen,
        ClaimType::PrMerge,
        ClaimType::CiPass,
        ClaimType::PkgPublish,
        ClaimType::DeployLive,
        ClaimType::TaskDone,
    ];

    /// The serde name.
    pub fn as_str(&self) -> &'static str {
        match self {
            ClaimType::GitCommit => "git.commit",
            ClaimType::GitPush => "git.push",
            ClaimType::GitClean => "git.clean",
            ClaimType::FileWrite => "file.write",
            ClaimType::TestPass => "test.pass",
            ClaimType::PrOpen => "pr.open",
            ClaimType::PrMerge => "pr.merge",
            ClaimType::CiPass => "ci.pass",
            ClaimType::PkgPublish => "pkg.publish",
            ClaimType::DeployLive => "deploy.live",
            ClaimType::TaskDone => "task.done",
        }
    }
}

impl std::str::FromStr for ClaimType {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        ClaimType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| format!("unknown claim type {s:?}"))
    }
}

/// Flat and all-optional so the JSON is `{"remote":"origin","ref":"refs/heads/main"}`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ClaimObject {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Harness {
    ClaudeCode,
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    Cli,
}

impl Harness {
    pub fn as_str(&self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude-code",
            Harness::Codex => "codex",
            Harness::OpenCode => "opencode",
            Harness::Cli => "cli",
        }
    }
    pub fn display(&self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude code",
            other => other.as_str(),
        }
    }
}

impl std::str::FromStr for Harness {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        [
            Harness::ClaudeCode,
            Harness::Codex,
            Harness::OpenCode,
            Harness::Cli,
        ]
        .into_iter()
        .find(|h| h.as_str() == s)
        .ok_or_else(|| format!("unknown harness {s:?}"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub harness: Harness,
    pub session: Option<String>,
    pub turn: Option<String>,
    pub agent_id: Option<String>,
    pub transcript_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ClaimState {
    Unwitnessed,
    Pending,
    Verified,
    Contradicted,
    Unverifiable,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub id: String,
    #[serde(rename = "type")]
    pub claim_type: ClaimType,
    pub text_sha256: String,
    pub excerpt: String,
    pub hedged: bool,
    pub object: ClaimObject,
    pub source: Source,
    pub extracted_by: String,
    pub state: ClaimState,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_json_matches_tsd_record() {
        let json = r#"{"id":"01JF3M8Q2T","type":"git.push","text_sha256":"ab","excerpt":"pushed to origin/main","hedged":false,"object":{"remote":"origin","ref":"refs/heads/main"},"source":{"harness":"claude-code","session":"s","turn":"t","agent_id":null,"transcript_sha256":"cd"},"extracted_by":"rules@0.1.0","state":"UNWITNESSED"}"#;
        let claim: Claim = serde_json::from_str(json).unwrap();
        assert_eq!(claim.claim_type, ClaimType::GitPush);
        assert_eq!(claim.object.git_ref.as_deref(), Some("refs/heads/main"));
        assert_eq!(claim.source.harness, Harness::ClaudeCode);
        assert_eq!(claim.state, ClaimState::Unwitnessed);
        // Byte-exact round trip: field order and names as in the TSD.
        assert_eq!(serde_json::to_string(&claim).unwrap(), json);
    }

    #[test]
    fn names_round_trip() {
        for t in ClaimType::ALL {
            assert_eq!(t.as_str().parse::<ClaimType>().unwrap(), t);
            assert_eq!(
                serde_json::to_string(&t).unwrap(),
                format!("\"{}\"", t.as_str())
            );
        }
        assert!("git.pull".parse::<ClaimType>().is_err());
        for h in [
            Harness::ClaudeCode,
            Harness::Codex,
            Harness::OpenCode,
            Harness::Cli,
        ] {
            assert_eq!(h.as_str().parse::<Harness>().unwrap(), h);
            assert_eq!(
                serde_json::to_string(&h).unwrap(),
                format!("\"{}\"", h.as_str())
            );
        }
        assert_eq!(Harness::ClaudeCode.display(), "claude code");
    }
}
