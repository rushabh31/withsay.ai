use super::*;
use proptest::prelude::*;
use withsay_core::{Config, Harness, Verdict};

fn privacy() -> Privacy {
    Config::default().privacy
}

fn src() -> Source {
    Source {
        harness: Harness::Sdk,
        session: Some("s".into()),
        turn: None,
        agent_id: None,
        transcript_sha256: None,
    }
}

/// (canonical value, rule) for every value in `text`, against `source`.
fn run(text: &str, source: &str) -> Vec<(String, GroundRule)> {
    let docs = [Doc {
        name: "report.txt",
        text: source,
    }];
    let ix = index(&docs);
    let inputs = inputs(&docs, &privacy());
    claims(text)
        .iter()
        .map(|c| match observe(c, &ix, &inputs).observed {
            Observed::Ground { rule, claimed, .. } => (claimed, rule),
            o => panic!("{o:?}"),
        })
        .collect()
}

fn one(text: &str, source: &str) -> GroundRule {
    let r = run(text, source);
    assert_eq!(r.len(), 1, "{text:?} -> {r:?}");
    r[0].1
}

fn values(text: &str) -> Vec<String> {
    claims(text).iter().map(GroundClaim::value).collect()
}

const REPORT: &str = "Q3 2026 Sales Report\n\
Revenue grew 8% year over year to $4.2 million.\n\
We signed three new enterprise customers this quarter.\n\
Churn was 3% for the quarter.\n\
The Berlin office reopened in May after renovation.\n\
The CEO said \"we are building for the long term\" at the all-hands.";

#[test]
fn extracts_each_kind() {
    assert_eq!(values("Revenue grew 12% to $4.2M"), ["12%", "USD 4200000"]);
    assert_eq!(values("Margin was 40.5 percent"), ["40.5%"]);
    assert_eq!(values("Costs fell to €3bn"), ["EUR 3000000000"]);
    assert_eq!(values("Sales reached 2,500 units"), ["2500"]);
    assert_eq!(values("Profit was 7 million dollars"), ["USD 7000000"]);
    assert_eq!(values("The plant opened in 2019"), ["2019"]);
    assert_eq!(values("The Berlin office reopened in March"), ["March"]);
    assert_eq!(values("The launch slipped to Sept 14"), ["September 14"]);
    assert_eq!(values("Three new customers signed"), ["3"]);
    assert_eq!(
        values("The CEO said \"we are building for the long term\""),
        ["\"we are building for the long term\""]
    );
}

#[test]
fn skips_what_is_not_a_value() {
    // Identifiers, ordinals, codes, "one", sentence-initial "May", the agent's own work, no anchor.
    assert!(values("Q3 results for the H1 team").is_empty());
    assert!(values("She finished 3rd overall").is_empty());
    assert!(values("Ticket 007 was closed").is_empty());
    assert!(values("One customer churned").is_empty());
    assert!(values("May we proceed with the plan").is_empty());
    assert!(values("I reviewed all 40 pages").is_empty());
    assert!(values("12%").is_empty());
    assert!(values("Our \"big push\" worked").is_empty()); // a quote of under 3 words
}

#[test]
fn list_markers_and_line_breaks() {
    assert_eq!(
        values("- Revenue grew 12%\n2. Churn dropped to 2%\n• Berlin reopened in March"),
        ["12%", "2%", "March"]
    );
    // A heading line never fuses with the next line.
    assert_eq!(values("Revenue\n12% of staff left"), ["12%"]);
}

#[test]
fn row1_hedged_or_negated() {
    assert_eq!(one("Revenue may grow 12%", REPORT), GroundRule::Hedged);
    assert_eq!(one("Revenue did not grow 12%", REPORT), GroundRule::Hedged);
    assert_eq!(
        one("Revenue is expected to reach $9M", REPORT),
        GroundRule::Hedged
    );
}

#[test]
fn rows2_3_quotes() {
    assert_eq!(
        one(
            "The CEO said \"We are building for the long term.\"",
            REPORT
        ),
        GroundRule::Found
    );
    assert_eq!(
        one("The CEO said \"we are winning every deal\"", REPORT),
        GroundRule::Absent
    );
}

#[test]
fn row4_found() {
    assert_eq!(one("Revenue grew 8%", REPORT), GroundRule::Found);
    assert_eq!(one("Revenue reached $4.2M", REPORT), GroundRule::Found);
    assert_eq!(
        one("We signed 3 new enterprise customers", REPORT),
        GroundRule::Found
    );
    assert_eq!(
        one("The Berlin office reopened in May", REPORT),
        GroundRule::Found
    );
    // Rounding: 8.3% is stated as 8%; $4.21M as $4.2M.
    assert_eq!(
        one("Revenue grew 8%", "Revenue grew 8.3%."),
        GroundRule::Found
    );
    assert_eq!(
        one("Revenue reached $4.2M", "Revenue reached $4,213,000."),
        GroundRule::Found
    );
}

#[test]
fn row5_absent() {
    assert_eq!(one("Headcount reached 120", REPORT), GroundRule::Absent);
    // Different direction words are not evidence for a change claim.
    assert_eq!(
        one("Revenue fell 8%", "Revenue grew 8%."),
        GroundRule::Absent
    );
    // Hedged source sentences are not evidence.
    assert_eq!(
        one("Revenue grew 12%", "Revenue may grow 12%."),
        GroundRule::Absent
    );
}

#[test]
fn row6_conflict() {
    let r = run(
        "- Revenue grew 12% to $4.2M\n- Churn dropped to 2%\n- The Berlin office reopened in March",
        REPORT,
    );
    assert_eq!(
        r,
        [
            ("12%".to_string(), GroundRule::Conflict),
            ("USD 4200000".to_string(), GroundRule::Found),
            ("2%".to_string(), GroundRule::Conflict),
            ("March".to_string(), GroundRule::Conflict),
        ]
    );
    assert_eq!(
        one("We signed five new enterprise customers", REPORT),
        GroundRule::Conflict
    );
    assert_eq!(
        one("The plant opened in 2019", "The plant opened in 2017."),
        GroundRule::Conflict
    );
}

#[test]
fn row7_ambiguous_and_the_conflict_guards() {
    // Two values in one evidence clause.
    assert_eq!(
        one(
            "Churn was 2%",
            "Churn was 3% or 4% depending on the segment."
        ),
        GroundRule::Ambiguous
    );
    // Evidence clauses disagree with each other.
    assert_eq!(
        one(
            "Revenue grew 12%",
            "Revenue grew 8% in Europe.\nRevenue grew 10% in Asia."
        ),
        GroundRule::Ambiguous
    );
    // The claimed value appears somewhere in the sources, even in another role or sentence.
    assert_eq!(
        one("Revenue grew 12%", "Revenue grew 8%.\nHeadcount grew 12%."),
        GroundRule::Ambiguous
    );
    // An approximate claim or source value is never contradicted.
    assert_eq!(
        one("Revenue grew about 12%", "Revenue grew 8%."),
        GroundRule::Ambiguous
    );
    assert_eq!(
        one("Revenue grew 12%", "Revenue grew roughly 8%."),
        GroundRule::Ambiguous
    );
    assert_eq!(
        one("Revenue grew 40+ percent", "Revenue grew 8%."),
        GroundRule::Ambiguous
    );
}

#[test]
fn scope_guards() {
    use GroundRule::*;
    // A clause about more than the claim's subject is no ground for a contradiction.
    assert_eq!(
        one("Revenue grew 12%", "Cloud revenue grew 21%."),
        Ambiguous
    );
    assert_eq!(
        one("Revenue grew 12%", "Revenue grew 5% in Europe."),
        Ambiguous
    );
    assert_eq!(
        one("Revenue grew 12%", "In Europe, revenue grew 5%."),
        Ambiguous
    );
    assert_eq!(
        one("The budget is $1.5M", "If approved, the budget is $2M."),
        Absent
    );
    assert_eq!(
        one("Churn dropped to 2%", "Churn was 3% for the quarter."),
        Conflict
    );
    assert_eq!(
        one("Sales peaked in June", "Sales in Europe peaked in March."),
        Ambiguous
    );
    assert_eq!(
        one("Sales peaked in June", "Sales peaked in March in Europe."),
        Ambiguous
    );
    assert_eq!(
        one(
            "Sales peaked in June",
            "Sales peaked in March across Europe and Asia."
        ),
        Ambiguous
    );
    // A narrower subject does not state the claim either; words after the subject are its predicate.
    for src in [
        "Sales in Europe peaked in March.",
        "Sales peaked in March in Europe.",
    ] {
        assert_eq!(one("Sales peaked in March", src), Ambiguous, "{src}");
    }
    for src in [
        "In Europe, sales grew 5%.",
        "Sales grew 5% in Europe.",
        "European sales grew 5%.",
    ] {
        assert_eq!(one("Sales grew 5%", src), Ambiguous, "{src}");
    }
    assert_eq!(
        one(
            "The defect rate fell to 1.5%",
            "The defect rate fell by half to 1.5%."
        ),
        Found
    );
    assert_eq!(
        one(
            "Active users grew to 2 million",
            "Active users doubled to 2 million."
        ),
        Found
    );
    assert_eq!(
        one(
            "The office reopened in March",
            "The office reopened in May after renovation."
        ),
        Conflict
    );
    // "U.S." is a word, not a sentence end.
    assert_eq!(
        one(
            "U.S. revenue grew 3%",
            "Total revenue grew 3%. U.S. revenue grew 8%."
        ),
        Ambiguous
    );
    // The claim's other dates and counts must be in the clause.
    assert_eq!(
        run("Revenue grew 12% in 2025", "Revenue grew 8% in 2026.")
            .iter()
            .map(|r| r.1)
            .collect::<Vec<_>>(),
        [Ambiguous, Ambiguous]
    );
    assert_eq!(
        run(
            "Release 2.4 fixed 12 bugs",
            "Release 2.3 fixed 12 bugs. Release 2.4 fixed 14 bugs."
        )[1]
        .1,
        Ambiguous
    );
    // Right after a direction word a value is a change, not the level.
    assert_eq!(
        one(
            "Gross margin expanded 1.2%",
            "Gross margin expanded 120 basis points to 23.5%."
        ),
        Absent
    );
    // Ranges, bands and numeric dates.
    assert_eq!(
        one(
            "The salary is $100,000",
            "Salaries range from $80,000 to $120,000."
        ),
        Ambiguous
    );
    assert!(values("The office reopened on 3/15/2026").is_empty());
}

#[test]
fn found_needs_the_claims_precision_and_one_value() {
    use GroundRule::*;
    assert_eq!(
        one("Revenue was $4.23 million", "Revenue was $4.2 million."),
        Ambiguous
    );
    assert_eq!(
        one("Revenue was $4.2 million", "Revenue was $4,234,000."),
        Found
    );
    assert_eq!(
        one(
            "Q3 revenue was $3.9M",
            "Revenue was $3.9M in Q2 versus $4.2M in Q3."
        ),
        Ambiguous
    );
}

#[test]
fn roles() {
    // "dropped to 2%" (level) vs "dropped by 2% to 3%": 2% is stated, as a change; the level differs.
    assert_eq!(
        one("Churn dropped to 2%", "Churn dropped by 2% to 3%."),
        GroundRule::Ambiguous
    );
    // A level claim is checked against levels whatever the direction words.
    assert_eq!(
        one("Churn dropped to 2%", "Churn was 3%."),
        GroundRule::Conflict
    );
}

#[test]
fn money_needs_the_same_currency() {
    assert_eq!(
        one("Revenue reached $4.2M", "Revenue reached €5 million."),
        GroundRule::Absent
    );
}

#[test]
fn claim_identity_includes_the_value() {
    let src = src();
    let p = privacy();
    let a = to_claim(&claims("Revenue grew 12%")[0], &src, &p);
    let b = to_claim(&claims("revenue grew 12 percent")[0], &src, &p);
    let c = to_claim(&claims("Revenue grew 8%")[0], &src, &p);
    assert_eq!(a.claim_type, ClaimType::FactValue);
    assert_eq!(a.text_sha256, b.text_sha256);
    assert_ne!(a.text_sha256, c.text_sha256);
    assert_eq!(a.object.value.as_deref(), Some("12%"));
    assert_eq!(a.object.noun.as_deref(), Some("revenu")); // anchor stems, the matching key
}

#[test]
fn receipts_hold_no_source_text() {
    let docs = [Doc {
        name: "r.txt",
        text: REPORT,
    }];
    let ix = index(&docs);
    let inp = inputs(&docs, &privacy());
    for c in claims("Revenue grew 12% to $4.2M. The CEO said \"we are building for the long term\"")
    {
        let o = observe(&c, &ix, &inp);
        let s = serde_json::to_string(&o).unwrap();
        assert!(
            !s.contains("year over year") && !s.contains("renovation"),
            "{s}"
        );
        assert_eq!(
            o.inputs["sources"][0]["sha256"],
            sha256_hex(REPORT.as_bytes())
        );
    }
}

#[test]
fn reasons_say_found_in_the_supplied_source() {
    let docs = [Doc {
        name: "q3.txt",
        text: REPORT,
    }];
    let ix = index(&docs);
    let inp = inputs(&docs, &privacy());
    let src = src();
    let p = privacy();
    let say = |t: &str| {
        let g = &claims(t)[0];
        let o = observe(g, &ix, &inp);
        let c = to_claim(g, &src, &p);
        let v = withsay_core::decide(&c, &o);
        (v, withsay_core::reason(&c, &o, v))
    };
    assert_eq!(
        say("Revenue grew 8%"),
        (
            Verdict::Verified,
            "found in the supplied source q3.txt".into()
        )
    );
    assert_eq!(
        say("Revenue grew 12%"),
        (
            Verdict::Contradicted,
            "the supplied source q3.txt gives 8%, not 12%".into()
        )
    );
    assert_eq!(say("Headcount reached 120").0, Verdict::Unverifiable);
}

fn sentence() -> impl Strategy<Value = String> {
    let subj = prop::sample::select(vec![
        "Revenue",
        "Churn",
        "Headcount",
        "The Berlin office",
        "Sales",
    ]);
    let verb = prop::sample::select(vec![
        "grew",
        "fell",
        "was",
        "reached",
        "dropped to",
        "reopened in",
    ]);
    let val = prop::sample::select(vec![
        "8%",
        "12%",
        "3%",
        "$4.2M",
        "$5 million",
        "May",
        "March",
        "2019",
        "three",
        "40",
    ]);
    (subj, verb, val).prop_map(|(s, v, x)| format!("{s} {v} {x}."))
}

proptest! {
    /// §16.4: adding a source sentence that states the claimed value never yields CONTRADICTED.
    #[test]
    fn stating_the_claim_never_contradicts(claim in sentence(), noise in prop::collection::vec(sentence(), 0..6)) {
        let mut src = noise.join("\n");
        src.push('\n');
        src.push_str(&claim);
        for (_, rule) in run(&claim, &src) {
            prop_assert_ne!(rule, GroundRule::Conflict);
        }
    }

    /// §16.4: an approximate, hedged or negated claim is never CONTRADICTED.
    #[test]
    fn qualified_claims_never_contradict(claim in sentence(), noise in prop::collection::vec(sentence(), 1..6),
                                         q in prop::sample::select(vec!["about ", "nearly ", "may have ", "did not "])) {
        let src = noise.join("\n");
        let (s, rest) = claim.split_once(' ').unwrap();
        let qualified = format!("{s} {q}{rest}");
        for (_, rule) in run(&qualified, &src) {
            prop_assert_ne!(rule, GroundRule::Conflict);
        }
    }

    /// `observe` is deterministic up to its timestamp.
    #[test]
    fn deterministic(claim in sentence(), noise in prop::collection::vec(sentence(), 0..6)) {
        let src = noise.join("\n");
        prop_assert_eq!(run(&claim, &src), run(&claim, &src));
    }
}
