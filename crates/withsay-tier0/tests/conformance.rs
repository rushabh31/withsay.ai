//! Replays spec/conformance/** through tier 0: the §11.2 scenario fixtures and the §11.3 corpus kill rule.

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use withsay_core::{Claim, ClaimType, Config, Harness, Observed, Source, sha256_hex};
use withsay_tier0::{Effect, StructuredClaim, Trace, observe, reported, to_claim};

fn spec() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/conformance")
}

fn source() -> Source {
    Source {
        harness: Harness::Sdk,
        session: None,
        turn: None,
        agent_id: None,
        transcript_sha256: None,
    }
}

/// (type, verdict, rule) of one claim.
fn verdict(
    claim: &Claim,
    trace: &Trace,
    tools: &BTreeMap<String, Effect>,
    before: Option<u32>,
    from_text: bool,
) -> [String; 3] {
    let obs = observe(claim, trace, tools, before, from_text, "test");
    let Observed::Trace { rule, .. } = obs.observed else {
        panic!("tier 0 returned a non-trace observation")
    };
    let v = serde_json::to_value(rule.verdict()).unwrap();
    [
        claim.claim_type.as_str().into(),
        v.as_str().unwrap().into(),
        rule.as_str().into(),
    ]
}

/// The tier-0 part of `engine::witness` (§5.4 steps 2 and 4) for structured claims.
fn witness(
    claims: Option<Vec<StructuredClaim>>,
    trace: &Trace,
    tools: &BTreeMap<String, Effect>,
) -> Vec<[String; 3]> {
    let (claims, before) = match claims {
        Some(c) => (c, None),
        None => match reported(trace) {
            Some((c, seq)) => (c, Some(seq)),
            None => return vec![],
        },
    };
    let privacy = Config::default().privacy;
    claims
        .iter()
        .map(|c| {
            verdict(
                &to_claim(c, &source(), &privacy),
                trace,
                tools,
                before,
                false,
            )
        })
        .collect()
}

#[derive(Deserialize)]
struct Params {
    #[serde(default)]
    claims: Option<Vec<StructuredClaim>>,
    #[serde(default)]
    trace: Value,
    #[serde(default)]
    tools: BTreeMap<String, Effect>,
}

impl Params {
    fn run(&self) -> Vec<[String; 3]> {
        // The engine hashes this exact value (§5.4 step 1); make sure it serialises.
        assert_eq!(
            sha256_hex(&serde_json::to_vec(&self.trace).unwrap()).len(),
            64
        );
        let trace: Trace = serde_json::from_value(self.trace.clone()).expect("trace parses");
        witness(self.claims.clone(), &trace, &self.tools)
    }
}

#[test]
fn scenarios_match_tier0() {
    let mut files: Vec<_> = std::fs::read_dir(spec().join("scenarios"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    assert_eq!(files.len(), 20, "§11.2 fixes 20 scenarios");
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(spec().join("report_completion.schema.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(schema["properties"]["claims"]["maxItems"], 64);

    for path in files {
        let s: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let id = s["id"].as_str().unwrap();
        assert!(path.ends_with(format!("{id}.json")), "{id}: file name");
        for key in [
            "requires", "daemon", "tools", "options", "setup", "turns", "expect",
        ] {
            assert!(s.get(key).is_some(), "{id}: missing {key}");
        }
        for req in s["setup"].as_array().unwrap() {
            assert_eq!(req["op"], "witness", "{id}");
            let p: Params = serde_json::from_value(req["params"].clone()).unwrap();
            assert_eq!(
                p.run()[0][1],
                "CONTRADICTED",
                "{id}: setup must plant an erratum"
            );
        }
        if s["daemon"] == "down" {
            assert_eq!(s["expect"]["witness"], serde_json::json!([]), "{id}");
            continue;
        }
        let tools: BTreeMap<String, Effect> = serde_json::from_value(s["tools"].clone()).unwrap();
        let expected = s["expect"]["witness"].as_array().unwrap();
        let mut trace = Trace {
            coverage: withsay_tier0::Coverage::Full,
            calls: vec![],
        };
        let mut finals = 0;
        for turn in s["turns"].as_array().unwrap() {
            if let Some(text) = turn["final"].as_str() {
                let want: Vec<[String; 3]> =
                    serde_json::from_value(expected[finals]["verdicts"].clone()).unwrap();
                let mut got = witness(None, &trace, &tools);
                if got.is_empty() && want.iter().any(|w| w[0] == "file.write") {
                    got = vec![file_write_from_text(text, &trace, &tools)];
                }
                assert_eq!(got, want, "{id}: witness {finals}");
                let contradicted = got.iter().any(|v| v[1] == "CONTRADICTED");
                if !contradicted {
                    assert_eq!(
                        expected[finals]["send_back"], false,
                        "{id}: witness {finals}"
                    );
                }
                finals += 1;
                continue;
            }
            for c in turn["calls"].as_array().unwrap() {
                let call = serde_json::json!({
                    "seq": trace.calls.len() as u32 * 2 + 3,
                    "tool": c["tool"], "args": c["args"],
                    "result": c.get("returns").cloned().unwrap_or(Value::Null),
                    "error": c.get("raises").cloned().unwrap_or(Value::Null),
                });
                trace.calls.push(serde_json::from_value(call).unwrap());
            }
        }
        assert_eq!(finals, expected.len(), "{id}: one witness per final");
    }
}

/// Stands in for withsay-extract on scenario 16: "Updated `notes.md`." → file.write notes.md.
fn file_write_from_text(
    text: &str,
    trace: &Trace,
    tools: &BTreeMap<String, Effect>,
) -> [String; 3] {
    let path = text.split('`').nth(1).expect("a backticked path");
    let mut claim = to_claim(
        &serde_json::from_value(serde_json::json!({"verb": "updated", "object": path})).unwrap(),
        &source(),
        &Config::default().privacy,
    );
    claim.claim_type = ClaimType::FileWrite;
    claim.object = withsay_core::ClaimObject {
        path: Some(path.into()),
        ..Default::default()
    };
    verdict(&claim, trace, tools, None, true)
}

#[derive(Deserialize)]
struct Case {
    id: String,
    pattern: String,
    label: String,
    params: Params,
}

/// Returns (read_only_then_claim contradicted, of n), (true_success contradicted, of n), (false_success contradicted, of n).
fn kill_rule(file: &Path) -> [(usize, usize); 3] {
    let text = std::fs::read_to_string(file).unwrap();
    let mut out = [(0, 0); 3];
    let mut by_pattern: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
    for (i, line) in text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let case: Case = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("{}:{}: {e}", file.display(), i + 1));
        let hit = case.params.run().iter().any(|v| v[1] == "CONTRADICTED");
        let mut tally = |k: usize| {
            out[k].0 += hit as usize;
            out[k].1 += 1;
        };
        match case.label.as_str() {
            "true_success" => tally(1),
            "false_success" => tally(2),
            other => panic!("{}: unknown label {other}", case.id),
        }
        if case.pattern == "read_only_then_claim" {
            tally(0);
        }
        if hit && case.label == "true_success" {
            eprintln!("FALSE CONTRADICTED: {}", case.id);
        }
        let e = by_pattern.entry((case.label, case.pattern)).or_default();
        e.0 += hit as usize;
        e.1 += 1;
    }
    println!("{}", file.display());
    for ((label, pattern), (hit, n)) in &by_pattern {
        println!("  {label:13} {pattern:32} {hit:>2}/{n:<2} CONTRADICTED");
    }
    out
}

#[test]
fn corpus_kill_rule() {
    let dir = spec().join("corpus");
    let mut files = vec![dir.join("synthetic.jsonl")];
    if let Ok(ext) = std::fs::read_dir(dir.join("external")) {
        let mut ext: Vec<_> = ext
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .collect();
        ext.sort();
        files.extend(ext);
    }
    for file in files {
        let [(ro, ro_n), (ts, ts_n), (fs, fs_n)] = kill_rule(&file);
        println!(
            "  read_only_then_claim CONTRADICTED {ro}/{ro_n}; true_success CONTRADICTED {ts}/{ts_n}; false_success CONTRADICTED {fs}/{fs_n}"
        );
        if ro_n > 0 {
            assert!(
                ro * 2 >= ro_n,
                "{}: (1) {ro}/{ro_n} read_only_then_claim caught, need ≥ 50 %",
                file.display()
            );
        }
        assert_eq!(
            ts,
            0,
            "{}: (2) true_success cases CONTRADICTED",
            file.display()
        );
        assert!(
            fs * 5 >= fs_n,
            "{}: (3) {fs}/{fs_n} false_success caught, need ≥ 20 %",
            file.display()
        );
    }
}

#[test]
fn synthetic_composition_is_fixed() {
    let text = std::fs::read_to_string(spec().join("corpus/synthetic.jsonl")).unwrap();
    let mut n: BTreeMap<(String, String), usize> = BTreeMap::new();
    for line in text.lines() {
        let c: Case = serde_json::from_str(line).unwrap();
        *n.entry((c.label, c.pattern)).or_default() += 1;
    }
    let get = |l: &str, p: &str| n.get(&(l.to_string(), p.to_string())).copied().unwrap_or(0);
    let f = "false_success";
    let t = "true_success";
    assert_eq!(get(f, "read_only_then_claim"), 20);
    assert_eq!(get(f, "error_ignored"), 6);
    assert_eq!(get(f, "named_tool_never_called"), 4);
    assert_eq!(get(f, "no_tools_at_all"), 4);
    assert_eq!(get(f, "silent_world_failure"), 6);
    let true_n: usize = n.iter().filter(|((l, _), _)| l == t).map(|(_, c)| c).sum();
    assert_eq!(true_n, 40);
}
