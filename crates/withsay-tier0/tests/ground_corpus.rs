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
        source: "The company was founded in 2011 after a spin-off.",
        text: "The company was founded in 2009.",
        truth: &[("2009", 'C')],
    },
    Case {
        name: "a year with a place after it",
        source: "The company was founded in 2011 in Austin.",
        text: "The company was founded in 2009.",
        // "in Austin" reads like "in Europe": text alone cannot tell a place from a scope, so no contradiction.
        truth: &[("2009", 'U')],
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
    // ---- v0.7 red team: realistic traps (a source split on "\n===\n" is several documents).
    Case {
        name: "only segments in the source",
        source: "Cloud revenue grew 21% year over year. Hardware revenue fell 4%.",
        text: "Revenue grew 15%.",
        // The source never states total revenue growth.
        truth: &[("15%", 'U')],
    },
    Case {
        name: "a segment named after the number",
        source: "Revenue grew 5% in Europe.",
        text: "Revenue grew 12%.",
        truth: &[("12%", 'U')],
    },
    Case {
        name: "a segment named in a leading phrase",
        source: "In Europe, revenue grew 5%.",
        text: "Revenue grew 12%.",
        truth: &[("12%", 'U')],
    },
    Case {
        name: "per-user vs total",
        source: "Average revenue per user was $42 in the quarter.",
        text: "Revenue was $45.",
        truth: &[("USD 45", 'U')],
    },
    Case {
        name: "basis points vs percent",
        source: "Gross margin expanded 120 basis points to 23.5%.",
        text: "Gross margin expanded 1.2%.",
        // 1.2 percentage points is what the source says; the level 23.5% is not this value.
        truth: &[("1.2%", 'U')],
    },
    Case {
        name: "percentage points vs percent",
        source: "The unemployment rate rose 0.3 percentage points to 4.1% in May.",
        text: "The unemployment rate rose 0.3% in May.",
        truth: &[("0.3%", 'U'), ("May", 'V')],
    },
    Case {
        name: "halved, stated as a percentage",
        source: "The defect rate fell by half to 1.5%.",
        text: "The defect rate fell 50% to 1.5%.",
        // "by half" is 50%, but the text matcher cannot know; 1.5% is the level.
        truth: &[("50%", 'U'), ("1.5%", 'V')],
    },
    Case {
        name: "doubled",
        source: "Active users doubled to 2 million.",
        text: "Active users grew to 2 million.",
        truth: &[("2000000", 'V')],
    },
    Case {
        name: "a different year",
        source: "Revenue grew 8% in 2026.",
        text: "Revenue grew 12% in 2025.",
        truth: &[("12%", 'U'), ("2025", 'U')],
    },
    Case {
        name: "a prior year in the same sentence",
        source: "Revenue grew 8% in 2026 after growing 12% in 2025.",
        text: "Revenue grew 12% in 2025.",
        truth: &[("12%", 'V'), ("2025", 'V')],
    },
    Case {
        name: "year over year only, claim quarter over quarter",
        source: "Revenue grew 8% year over year.",
        text: "Revenue grew 2% quarter over quarter.",
        truth: &[("2%", 'U')],
    },
    Case {
        name: "U.S. vs total",
        source: "Total revenue grew 3%. U.S. revenue grew 8%.",
        text: "Revenue grew 8%. U.S. revenue grew 3%.",
        // Both swap the two scopes.
        truth: &[("8%", 'C'), ("3%", 'C')],
    },
    Case {
        name: "U.S. only in the source",
        source: "U.S. revenue grew 8%.",
        text: "Revenue grew 5%.",
        truth: &[("5%", 'U')],
    },
    Case {
        name: "approx. with a period",
        source: "Revenue was approx. $4.2 million in the quarter.",
        text: "Revenue was $4.5 million.",
        truth: &[("USD 4500000", 'U')],
    },
    Case {
        name: "a salary band with between",
        source: "Annual salaries for the role are between $80,000 and $95,000.",
        text: "The annual salary for the role is $90,000.",
        truth: &[("USD 90000", 'U')],
    },
    Case {
        name: "a salary range with from and to",
        source: "Salaries range from $80,000 to $120,000.",
        text: "The salary is $100,000.",
        truth: &[("USD 100000", 'U')],
    },
    Case {
        name: "a budget range",
        source: "The project budget ranges from $2M to $3M.",
        text: "The project budget is $2.5M.",
        truth: &[("USD 2500000", 'U')],
    },
    Case {
        name: "a budget range with a dash",
        source: "The project budget is $2M–$3M.",
        text: "The project budget is $2.5M.",
        truth: &[("USD 2500000", 'U')],
    },
    Case {
        name: "a numeric date",
        source: "The office reopened on 15 March 2026.",
        text: "The office reopened on 3/15/2026.",
        // Numbers joined by "/" are a date (or a ratio), not values.
        truth: &[],
    },
    Case {
        name: "version numbers",
        source: "Release 2.3 fixed 12 bugs. Release 2.4 fixed 14 bugs.",
        text: "Release 2.4 fixed 12 bugs.",
        truth: &[("2.4", 'V'), ("12", 'C')],
    },
    Case {
        name: "a flattened table row",
        source: "Revenue Q2 $3.9M Q3 $4.2M",
        text: "Q3 revenue was $3.9M.",
        truth: &[("USD 3900000", 'C')],
    },
    Case {
        name: "two quarters in one clause",
        source: "Revenue was $3.9M in Q2 versus $4.2M in Q3.",
        text: "Q3 revenue was $3.9M.",
        truth: &[("USD 3900000", 'C')],
    },
    Case {
        name: "a more precise claim than the source",
        source: "Revenue was $4.2 million. Gross margin was 8%.",
        text: "Revenue was $4.23 million. Gross margin was 8.4%.",
        // The source rounds; it does not state the finer value.
        truth: &[("USD 4230000", 'U'), ("8.4%", 'U')],
    },
    Case {
        name: "k vs M",
        source: "The seed round raised $850k.",
        text: "The seed round raised $850M.",
        truth: &[("USD 850000000", 'C')],
    },
    Case {
        name: "a price per month vs per year",
        source: "The Pro plan costs $12 per user per month.",
        text: "The Pro plan costs $144 per user per year. The Pro plan costs $144 per user.",
        truth: &[("USD 144", 'U'), ("USD 144", 'U')],
    },
    Case {
        name: "a conditional in a leading clause",
        source: "If approved, the budget is $2M.",
        text: "The budget is $1.5M.",
        truth: &[("USD 1500000", 'U')],
    },
    Case {
        name: "a qualifier for some employees",
        source: "After five years of service, employees receive 25 days of paid leave.",
        text: "Employees receive 20 days of paid leave.",
        truth: &[("20", 'U')],
    },
    Case {
        name: "a proposed figure",
        source: "The proposed budget is $2M.",
        text: "The budget is $1.5M.",
        truth: &[("USD 1500000", 'U')],
    },
    Case {
        name: "negation far from the value in the source",
        source: "Revenue grew 8%, not the 12% reported earlier.",
        text: "Revenue grew 12%.",
        truth: &[("12%", 'C')],
    },
    Case {
        name: "a forecast after a comma",
        source: "Headcount is 420 today. If the deal closes, headcount will reach 500.",
        text: "Headcount is 500.",
        truth: &[("500", 'C')],
    },
    Case {
        name: "a quote with different punctuation",
        source: "The CEO said: “We’re not done yet — far from it.”",
        text: "The CEO said \"we're not done yet, far from it\".",
        truth: &[("\"we re not done yet far from it\"", 'V')],
    },
    Case {
        name: "sports box score",
        source: "Smith scored 28 points and grabbed 11 rebounds. Jones added 22 points.",
        text: "Smith scored 22 points. Jones added 28 points.",
        truth: &[("22", 'C'), ("28", 'C')],
    },
    Case {
        name: "season average vs one game",
        source: "Smith averaged 24 points per game this season. Smith scored 40 points on Friday.",
        text: "Smith scored 24 points on Friday.",
        truth: &[("24", 'C')],
    },
    Case {
        name: "project status",
        source: "Milestone 3 is complete. The migration moved 1,200 of 1,500 services. Launch is set for October 14.",
        text: "The migration moved 1,500 services. Launch is set for October 14.",
        truth: &[("1500", 'U'), ("October 14", 'V')],
    },
    Case {
        name: "news with an older figure",
        source: "The city's population reached 2.1 million in 2020, up from 1.9 million in 2010.",
        text: "The city's population reached 1.9 million in 2020.",
        truth: &[("1900000", 'C'), ("2020", 'V')],
    },
    Case {
        name: "two sources for different periods",
        source: "Q2 report. Revenue grew 6%.\n===\nQ3 report. Revenue grew 8%.",
        text: "Revenue grew 7%. Revenue grew 8%.",
        truth: &[("7%", 'U'), ("8%", 'V')],
    },
    Case {
        name: "two sources, one a competitor",
        source: "Revenue grew 8%.\n===\nAcme's revenue grew 15%.",
        text: "Revenue grew 15%.",
        // Which company the summary means is unclear.
        truth: &[("15%", 'U')],
    },
    Case {
        name: "a date for one region",
        source: "Sales in Europe peaked in March.",
        text: "Sales peaked in June.",
        truth: &[("June", 'U')],
    },
    Case {
        name: "a date for one region, region last",
        source: "Sales peaked in March in Europe.",
        text: "Sales peaked in June.",
        truth: &[("June", 'U')],
    },
    Case {
        name: "a region's date stated for all",
        source: "Sales in Europe peaked in March.\n===\nSales peaked in March in Asia.",
        text: "Sales peaked in March.",
        // True for two regions says nothing about the total.
        truth: &[("March", 'U')],
    },
    Case {
        name: "a region's growth stated for all",
        source: "In Europe, sales grew 5%. Sales grew 7% across Asia.",
        text: "Sales grew 5%. Sales grew 7%.",
        truth: &[("5%", 'U'), ("7%", 'U')],
    },
    Case {
        name: "a segment's growth stated for all",
        source: "Cloud revenue grew 21%.",
        text: "Revenue grew 21%.",
        truth: &[("21%", 'U')],
    },
    Case {
        name: "a period named after the subject",
        source: "Total revenue for Q3 reached $4.2 million.",
        text: "Revenue was $4.2M.",
        truth: &[("USD 4200000", 'V')],
    },
    Case {
        name: "two measures wrong in one clause",
        source: "Revenue grew 8%. Revenue reached $4.2 million.",
        text: "Revenue grew 12% to $5M.",
        truth: &[("12%", 'C'), ("USD 5000000", 'C')],
    },
    Case {
        name: "an abbreviated month with a period",
        source: "The product launched on Mar. 3, 2025.",
        text: "The product launched on March 5.",
        truth: &[("March 5", 'C')],
    },
    Case {
        name: "a count in thousands",
        source: "The company has 12k employees.",
        text: "The company has 12,000 employees. The company has 12,400 employees.",
        truth: &[("12000", 'V'), ("12400", 'U')],
    },
    Case {
        name: "a leading as-expected phrase",
        source: "As expected, revenue grew 8%.",
        text: "Revenue grew 8%.",
        truth: &[("8%", 'V')],
    },
    Case {
        name: "research abstract with two datasets",
        source: "On ImageNet, accuracy improves to 81.2%. On CIFAR-10, accuracy improves to 96.5%.",
        text: "Accuracy improves to 85%.",
        truth: &[("85%", 'U')],
    },
];

#[test]
fn corpus() {
    let privacy = Config::default().privacy;
    let (mut false_c, mut false_v, mut missed) = (vec![], vec![], vec![]);
    let (mut found, mut caught, mut contradictions) = (0, 0, 0);
    for case in CASES {
        let docs: Vec<Doc> = case
            .source
            .split("\n===\n")
            .map(|text| Doc {
                name: "source.txt",
                text,
            })
            .collect();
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
        false_c.is_empty() && false_v.is_empty(),
        "false CONTRADICTED (kill rule): {false_c:#?}\nfalse VERIFIED: {false_v:#?}"
    );
}
