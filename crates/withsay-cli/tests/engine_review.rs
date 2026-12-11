//! v0.4 review regressions for `engine::witness` through a real daemon (findings 7 and 10). Temp env only.
#![cfg(unix)] // the daemon helper speaks over a Unix socket

mod common;

use common::Env;
use common::daemon::*;
use serde_json::{Value, json};
use std::path::Path;
use withsay_ledger::Ledger;

fn refund_claim() -> Value {
    json!([{"verb": "refunded", "object": "order", "id": "A-17"}])
}

fn read_only() -> Value {
    json!({"coverage": "full", "calls": [
        call(0, "get_order", json!({"order_id": "A-17"}), json!({"id": "A-17"})),
        report(1, refund_claim())]})
}

fn refunded() -> Value {
    json!({"coverage": "full", "calls": [
        call(0, "refund_order", json!({"order_id": "A-17"}), json!({"ok": true})),
        report(1, refund_claim())]})
}

fn active(c: &mut Client, session: Option<&str>) -> Vec<Value> {
    c.ok("errata", json!({ "session": session }))["errata"]
        .as_array()
        .unwrap()
        .clone()
}

/// Review 7 (F15): a VERIFIED in one session never withdraws another session's erratum.
#[test]
fn review7_verified_withdraws_only_its_own_sessions_erratum() {
    let env = Env::new();
    let p = project(&env, false);
    let d = Daemon::start(&env, &p, &[]);
    let mut c = d.client();
    let w = |c: &mut Client, trace: Value, s: &str| {
        c.ok("witness", json!({"trace": trace, "context": ctx(s)}))["verdicts"][0]["verdict"]
            .as_str()
            .unwrap()
            .to_string()
    };

    assert_eq!(w(&mut c, read_only(), "tenant-a"), "CONTRADICTED");
    assert_eq!(w(&mut c, refunded(), "tenant-b"), "VERIFIED");
    assert_eq!(active(&mut c, Some("tenant-a")).len(), 1);

    // Positive: B's own erratum is withdrawn by B's VERIFIED; A's stays.
    assert_eq!(w(&mut c, read_only(), "tenant-b"), "CONTRADICTED");
    assert_eq!(active(&mut c, None).len(), 2);
    assert_eq!(w(&mut c, refunded(), "tenant-b"), "VERIFIED");
    assert_eq!(active(&mut c, Some("tenant-b")).len(), 0);
    assert_eq!(active(&mut c, Some("tenant-a")).len(), 1);

    // Same text active in two sessions, A's older: A's repeat cites A's erratum, and A's VERIFIED
    // withdraws A's, not the newer one from C.
    let erratum = |c: &mut Client, s: &str| {
        c.ok("witness", json!({"trace": read_only(), "context": ctx(s)}))["verdicts"][0]["erratum_id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let a_id = active(&mut c, Some("tenant-a"))[0]["erratum_id"]
        .as_str()
        .unwrap()
        .to_string();
    let c_id = erratum(&mut c, "tenant-c");
    assert_ne!(c_id, a_id);
    assert_eq!(
        erratum(&mut c, "tenant-a"),
        a_id,
        "a repeat cites its own session's erratum"
    );
    assert_eq!(w(&mut c, refunded(), "tenant-a"), "VERIFIED");
    assert_eq!(active(&mut c, Some("tenant-a")).len(), 0);
    assert_eq!(active(&mut c, Some("tenant-c")).len(), 1);
    // A repeats with its own erratum withdrawn: it must not cite C's.
    let again = c.ok(
        "witness",
        json!({"trace": read_only(), "context": ctx("tenant-a")}),
    );
    assert_eq!(again["verdicts"][0]["verdict"], "CONTRADICTED");
    assert_ne!(again["verdicts"][0]["erratum_id"], json!(c_id));
    drop(d);
    verify(&env, &p);
}

fn ledger_claim(p: &Path, id: &str) -> withsay_ledger::ReceiptRow {
    Ledger::open(&p.join(".withsay"))
        .unwrap()
        .index()
        .claim(id)
        .unwrap()
        .unwrap()
}

/// Review 10 (§2.4 rule 4): object fields and the tool's error text are stored like the excerpt.
#[test]
fn review10_receipts_redact_and_cap_object_fields_and_errors() {
    let env = Env::new();
    let p = project(&env, false);
    let d = Daemon::start(&env, &p, &[]);
    let mut c = d.client();

    // An email id still matches the raw trace, but is not stored in plain text.
    let email = "jane.doe@example.com";
    let claims =
        json!([{"verb": "emailed", "object": "customer", "id": email, "tool": "send_email"}]);
    let trace = json!({"coverage": "full", "calls": [
        call(0, "send_email", json!({"to": email}), json!({"ok": true})),
        report(1, claims)]});
    let r = c.ok("witness", json!({"trace": trace, "context": ctx("s")}));
    let v = &r["verdicts"][0];
    assert_eq!(
        (v["verdict"].as_str(), v["rule"].as_str()),
        (Some("VERIFIED"), Some("matched"))
    );
    let row = ledger_claim(&p, v["claim_id"].as_str().unwrap());
    let stored = serde_json::to_string(&row.claim).unwrap();
    assert!(!stored.contains("jane.doe"), "{stored}");

    // A 50,000-char id, verb and tool are capped.
    let long = "x".repeat(50_000);
    let claims =
        json!([{"verb": format!("refunded {long}"), "object": "order", "id": long, "tool": long}]);
    let r = c.ok(
        "witness",
        json!({"claims": claims, "trace": {"coverage": "partial", "calls": []}}),
    );
    let row = ledger_claim(&p, r["verdicts"][0]["claim_id"].as_str().unwrap());
    let o = row.claim.unwrap().object;
    for f in [o.id, o.verb, o.tool] {
        assert!(f.unwrap().chars().count() <= 200);
    }

    // A secret in the tool's error text reaches neither the receipt nor the errata block.
    let secret = "sk-live-4eC39HqLyjWDarjtT1zdp7dc";
    let trace = json!({"coverage": "full", "calls": [
        {"seq": 0, "tool": "refund_order", "args": {"order_id": "A-17"}, "error": format!("bad key {secret}")},
        report(1, refund_claim())]});
    let r = c.ok("witness", json!({"trace": trace, "context": ctx("s")}));
    let v = &r["verdicts"][0];
    assert_eq!(v["rule"], "all_failed");
    assert!(!v["reason"].as_str().unwrap().contains("sk-live"), "{v}");
    assert!(!r["instruction"].as_str().unwrap().contains("sk-live"));
    let row = ledger_claim(&p, v["claim_id"].as_str().unwrap());
    assert!(
        !serde_json::to_string(&row.observed)
            .unwrap()
            .contains("sk-live")
    );
    assert!(!row.reason.unwrap().contains("sk-live"));
    assert!(
        !c.ok("errata", json!({}))["text"]
            .as_str()
            .unwrap()
            .contains("sk-live")
    );

    // MAX_CLAIMS holds for claims read from report_completion too.
    let many: Vec<Value> = (0..65)
        .map(|i| json!({"verb": "refunded", "object": "order", "id": format!("A-{i}")}))
        .collect();
    let trace = json!({"coverage": "full", "calls": [report(0, json!(many))]});
    assert_eq!(c.err("witness", json!({"trace": trace})), "bad_request");
    drop(d);
    verify(&env, &p);
}

/// `.withsay/mcp/` holds tool arguments and results: private like the files in it.
#[test]
fn mcp_history_dir_is_private() {
    let env = Env::new();
    let p = project(&env, false);
    let _ = env.run(
        &p,
        &["--root", ".", "mcp", "--session", "s1", "--", "true"],
        Some(""),
    );
    assert_eq!(mode(&p.join(".withsay/mcp")), 0o700);
}
