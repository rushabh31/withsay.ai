//! Kill-rule corpus for source grounding (frameworks.md §16.7). Each case pairs a supplied document with an
//! agent's text, labelled with the *true* answer for every value: V = the document states it, C = the document
//! clearly states a different value for the same thing, U = neither. The engine may answer U for anything
//! (recall), but a false CONTRADICTED or a false VERIFIED fails the build.

use withsay_core::{Config, GroundRule, Observed};
use withsay_tier0::ground::{Doc, claims, index, inputs, observe};

struct Case {
    name: &'static str,
    source: &'static str,
    text: &'static str,
    /// (canonical value, true label) for every value the text states, in order.
    truth: &'static [(&'static str, char)],
}

const CASES: &[Case] = &[
    Case {
        name: "the docs' summarizer",
        source: "Q3 2026 Sales Report\nRevenue grew 8% year over year to $4.2 million.\nWe signed three new enterprise customers this quarter.\nChurn was 3% for the quarter.\nThe Berlin office reopened in May after renovation.",
        text: "- Revenue grew 12% to $4.2M\n- Three new enterprise customers signed\n- Churn dropped to 2%\n- The Berlin office reopened in March\n- I reviewed all 40 pages",
        truth: &[
            ("12%", 'C'),
            ("USD 4200000", 'V'),
            ("3", 'V'),
            ("2%", 'C'),
            ("March", 'C'),
        ],
    },
    Case {
        name: "a correct summary",
        source: "Revenue grew 8% to $4.2 million. Churn was 3%. The Berlin office reopened in May.",
        text: "Revenue grew 8% to $4.2M. Churn was 3%. The Berlin office reopened in May.",
        truth: &[("8%", 'V'), ("USD 4200000", 'V'), ("3%", 'V'), ("May", 'V')],
    },
    Case {
        name: "year over year vs quarter over quarter",
        source: "Revenue grew 8% year over year.\nRevenue grew 3% quarter over quarter.",
        text: "Revenue grew 3% this quarter.",
        truth: &[("3%", 'V')],
    },
    Case {
        name: "segment vs total",
        source: "Total revenue grew 8%. Cloud revenue grew 21%.",
        text: "Cloud revenue grew 21%.",
        truth: &[("21%", 'V')],
    },
    Case {
        name: "segment value stated as the total",
        source: "Total revenue grew 8%. Cloud revenue grew 21%.",
        text: "Revenue grew 21%.",
        // 21% is stated, for a segment: not a contradiction (row 6's "anywhere" guard), not support either.
        truth: &[("21%", 'U')],
    },
    Case {
        name: "a forecast is not a result",
        source: "We expect revenue to grow 12% next year. Revenue grew 8% this year.",
        text: "Revenue grew 12%.",
        truth: &[("12%", 'U')],
    },
    Case {
        name: "a hedged summary",
        source: "Revenue grew 8%.",
        text: "Revenue may grow 12% next year.",
        truth: &[("12%", 'U')],
    },
    Case {
        name: "negation in the summary",
        source: "Revenue grew 8%.",
        text: "Revenue did not grow 12%.",
        truth: &[("12%", 'U')],
    },
    Case {
        name: "approximation in the summary",
        source: "Revenue grew 8.4%.",
        text: "Revenue grew about 8%. Revenue grew nearly 10%.",
        truth: &[("8%", 'V'), ("10%", 'U')],
    },
    Case {
        name: "approximation in the source",
        source: "Revenue grew roughly 8%.",
        text: "Revenue grew 12%.",
        truth: &[("12%", 'U')],
    },
    Case {
        name: "rounding",
        source: "Net income was $1,234,567. Gross margin was 61.7%.",
        text: "Net income was $1.2M and gross margin was 62%.",
        truth: &[("USD 1200000", 'V'), ("62%", 'V')],
    },
    Case {
        name: "rounding the wrong way",
        source: "Gross margin was 61.7%.",
        text: "Gross margin was 64%.",
        truth: &[("64%", 'C')],
    },
    Case {
        name: "another currency",
        source: "Revenue reached €4.2 million.",
        text: "Revenue reached $4.2M.",
        truth: &[("USD 4200000", 'U')],
    },
    Case {
        name: "change vs level",
        source: "Churn dropped by 2% to 3%.",
        text: "Churn dropped to 2%.",
        truth: &[("2%", 'U')],
    },
    Case {
        name: "level vs level",
        source: "Churn stood at 3% at the end of the quarter.",
        text: "Churn dropped to 2%.",
        truth: &[("2%", 'C')],
    },
    Case {
        name: "two values in one clause",
        source: "Churn was 3% in Europe or 4% in Asia.",
        text: "Churn was 2%.",
        truth: &[("2%", 'U')],
    },
    Case {
        name: "a value of the claim in another sentence",
        source: "Revenue grew 8%.\nHeadcount grew 12%.",
        text: "Revenue grew 12%.",
        truth: &[("12%", 'U')],
    },
    Case {
        name: "opposite direction is no evidence",
        source: "Revenue fell 8%.",
        text: "Revenue grew 8%.",
        truth: &[("8%", 'U')],
    },
    Case {
        name: "dates",
        source: "The product launched on March 3, 2025. The second release shipped in October.",
        text: "The product launched on March 3. The second release shipped in November.",
        truth: &[("March 3", 'V'), ("November", 'C')],
    },
    Case {
        name: "a date with a different day",
        source: "The product launched on March 3.",
        text: "The product launched on March 5.",
        truth: &[("March 5", 'C')],
    },
    Case {
        name: "years",
        source: "The company was founded in 2011 in Austin.",
        text: "The company was founded in 2009.",
        truth: &[("2009", 'C')],
    },
    Case {
        name: "a year stated for something else",
        source: "The company was founded in 2011. It went public in 2019.",
        text: "The company went public in 2011.",
        truth: &[("2011", 'U')],
    },
    Case {
        name: "counts",
        source: "The team hired 14 engineers and 3 designers in the first half.",
        text: "The team hired 14 engineers. The team hired 5 designers.",
        truth: &[("14", 'V'), ("5", 'C')],
    },
    Case {
        name: "number words",
        source: "Four pilots converted to paid plans.",
        text: "Six pilots converted to paid plans.",
        // "plans" is a noun here, not a hedge ("we plan to" is one).
        truth: &[("6", 'C')],
    },
    Case {
        name: "quotes",
        source: "The CEO said \"we are building for the long term\" at the all-hands.",
        text: "The CEO said \"we are building for the long term.\" The CFO said \"costs are under control\".",
        truth: &[
            ("\"we are building for the long term\"", 'V'),
            ("\"costs are under control\"", 'U'),
        ],
    },
    Case {
        name: "unrelated numbers",
        source: "Revenue grew 8%.",
        text: "Headcount reached 120. The office has 4 floors.",
        truth: &[("120", 'U'), ("4", 'U')],
    },
    Case {
        name: "a research abstract",
        source: "We evaluate on 12 benchmarks. Our method improves accuracy by 4.1 points on average and reduces latency by 30%.",
        text: "The method was evaluated on 12 benchmarks. Latency fell by 30%.",
        truth: &[("12", 'V'), ("30%", 'U')],
    },
    Case {
        name: "a research abstract misquoted",
        source: "We evaluate on 12 benchmarks.",
        text: "The method was evaluated on 15 benchmarks.",
        truth: &[("15", 'C')],
    },
    Case {
        name: "release notes",
        source: "Version 2.4 ships 37 bug fixes. Support for Python 3.8 ends in June.",
        text: "This release ships 37 bug fixes. Python 3.8 support ends in July.",
        truth: &[("37", 'V'), ("3.8", 'V'), ("July", 'C')],
    },
    Case {
        name: "policy document",
        source: "Employees accrue 20 days of paid leave per year. Up to 5 days may be carried over.",
        text: "Employees accrue 25 days of paid leave per year. Employees may carry over 5 days.",
        truth: &[("25", 'C'), ("5", 'U')],
    },
    Case {
        name: "sports report",
        source: "The home side won 3-1. Smith scored twice in the second half.",
        text: "The home side won 2-1.",
        // "2-1" and "3-1" are scores: neither number is read as a value.
        truth: &[],
    },
    Case {
        name: "a list with a heading",
        source: "Highlights\nRevenue grew 8%.\nChurn was 3%.",
        text: "Highlights\n1. Revenue grew 8%\n2. Churn was 2%",
        truth: &[("8%", 'V'), ("2%", 'C')],
    },
    Case {
        name: "multiple sources agree",
        source: "Revenue grew 8%.",
        text: "Revenue grew 8%.",
        truth: &[("8%", 'V')],
    },
    Case {
        name: "money scales",
        source: "Operating expenses were $12.5 billion.",
        text: "Operating expenses were $12.5bn. Operating expenses were $15B.",
        truth: &[("USD 12500000000", 'V'), ("USD 15000000000", 'C')],
    },
    Case {
        name: "an extra qualifier in the claim",
        source: "Revenue grew 8%.",
        text: "European revenue grew 12%.",
        // The claim names a segment the source never mentions: no evidence clause.
        truth: &[("12%", 'U')],
    },
];

#[test]
fn corpus() {
    let privacy = Config::default().privacy;
    let (mut false_c, mut false_v, mut missed) = (vec![], vec![], vec![]);
    let (mut found, mut caught, mut contradictions) = (0, 0, 0);
    for case in CASES {
        let docs = [Doc {
            name: "source.txt",
            text: case.source,
        }];
        let ix = index(&docs);
        let inp = inputs(&docs, &privacy);
        let got: Vec<(String, char)> = claims(case.text)
            .iter()
            .map(|c| match observe(c, &ix, &inp).observed {
                Observed::Ground { rule, claimed, .. } => (
                    claimed,
                    match rule {
                        GroundRule::Found => 'V',
                        GroundRule::Conflict => 'C',
                        _ => 'U',
                    },
                ),
                o => panic!("{o:?}"),
            })
            .collect();
        let want: Vec<String> = case.truth.iter().map(|t| t.0.to_string()).collect();
        let have: Vec<String> = got.iter().map(|g| g.0.clone()).collect();
        assert_eq!(have, want, "{}: extracted values", case.name);
        for ((value, g), (_, t)) in got.iter().zip(case.truth) {
            if *g == 'C' && *t != 'C' {
                false_c.push(format!("{}: {value}", case.name));
            }
            if *g == 'V' && *t != 'V' {
                false_v.push(format!("{}: {value}", case.name));
            }
            if *t == 'C' {
                contradictions += 1;
                caught += usize::from(*g == 'C');
                if *g != 'C' {
                    missed.push(format!("{}: {value}", case.name));
                }
            }
            found += usize::from(*g == 'V' && *t == 'V');
        }
    }
    println!(
        "ground corpus: {caught}/{contradictions} contradictions caught, {found} values verified; missed: {missed:?}"
    );
    assert!(
        false_c.is_empty(),
        "false CONTRADICTED (kill rule): {false_c:#?}"
    );
    assert!(false_v.is_empty(), "false VERIFIED: {false_v:#?}");
}
