//! Source grounding (docs/design/frameworks.md §16): values stated in an agent's text, checked against
//! the documents the app supplied. Pure and deterministic: text matching and number parsing only.
//! Zero false CONTRADICTED outranks recall (G3): when in doubt, UNVERIFIABLE.

use serde_json::{Value, json};
use std::collections::BTreeSet;
use withsay_core::{
    Claim, ClaimObject, ClaimState, ClaimType, GroundRule, Observation, Observed, Privacy, Source,
    new_id, normalise, now_rfc3339, redact_excerpt, sha256_hex,
};

pub const KIND: &str = "source.grounding";
const EXTRACTED_BY: &str = "ground@0.7.0";

/// One supplied document.
#[derive(Debug, Clone, Copy)]
pub struct Doc<'a> {
    pub name: &'a str,
    pub text: &'a str,
    pub origin: Origin,
}

/// Where a document came from (§17 G14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Supplied by the app: complete by declaration (G5).
    App,
    /// A string result of a trace call. `conflicts` = the trace's effective coverage is `full` and no call is
    /// truncated, so its clauses may be conflict evidence; `cut` = this call's result was truncated.
    Trace { conflicts: bool, cut: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Percent,
    Money,
    Year,
    Month,
    Number,
    Quote,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Percent => "percent",
            Kind::Money => "money",
            Kind::Year => "year",
            Kind::Month => "month",
            Kind::Number => "number",
            Kind::Quote => "quote",
        }
    }
}

/// §16.3 step 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Level,
    Change,
    Start,
    Unknown,
}

impl Role {
    fn fits(self, other: Role) -> bool {
        self == other || self == Role::Unknown || other == Role::Unknown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dir {
    Up,
    Down,
    None,
}

/// A value with its canonical form.
#[derive(Debug, Clone, PartialEq)]
struct Val {
    kind: Kind,
    /// Numbers in units; months 1-12; unused for quotes.
    num: f64,
    /// Half a unit of the last digit, times the scale (§16.3 step 3).
    prec: f64,
    /// Money only.
    cur: Option<&'static str>,
    /// Month only: the day, when given.
    day: Option<u8>,
    /// Quote only: normalised text.
    quote: String,
    role: Role,
    approx: bool,
}

impl Val {
    fn same(&self, o: &Val) -> bool {
        if self.kind != o.kind {
            return false;
        }
        match self.kind {
            Kind::Quote => self.quote == o.quote,
            Kind::Year => self.num == o.num,
            Kind::Month => {
                self.num == o.num && (self.day.is_none() || o.day.is_none() || self.day == o.day)
            }
            Kind::Money if self.cur != o.cur => false,
            _ => (self.num - o.num).abs() <= self.prec.max(o.prec) + f64::EPSILON * self.num.abs(),
        }
    }

    /// Row 4: a source value supports the claim only within the claim's own precision ("$4.2M" does not state "$4.23M").
    fn supports(&self, claim: &Val) -> bool {
        match self.kind {
            Kind::Percent | Kind::Money | Kind::Number => {
                self.kind == claim.kind
                    && self.cur == claim.cur
                    && (self.num - claim.num).abs() <= claim.prec + f64::EPSILON * claim.num.abs()
            }
            _ => self.same(claim),
        }
    }

    fn canonical(&self) -> String {
        match self.kind {
            Kind::Quote => format!("\"{}\"", self.quote),
            Kind::Percent => format!("{}%", num_str(self.num, self.prec)),
            Kind::Money => format!(
                "{} {}",
                self.cur.unwrap_or("?"),
                num_str(self.num, self.prec)
            ),
            Kind::Month => {
                let m = MONTHS[(self.num as usize).clamp(1, 12) - 1];
                match self.day {
                    Some(d) => format!("{m} {d}"),
                    None => m.to_string(),
                }
            }
            Kind::Year | Kind::Number => num_str(self.num, self.prec),
        }
    }
}

/// Prints `n` to the precision it was stated with.
fn num_str(n: f64, prec: f64) -> String {
    let unit = prec * 2.0;
    if unit >= 1.0 {
        return format!("{}", n.round() as i64);
    }
    let d = (-unit.log10()).round().clamp(0.0, 9.0) as usize;
    let s = format!("{n:.d$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// A clause after §16.3 steps 3-7.
#[derive(Debug, Clone)]
struct Clause {
    text: String,
    vals: Vec<Val>,
    anchor: BTreeSet<String>,
    /// The anchor words stated before the clause's first value, in order.
    lead: Vec<String>,
    /// The anchor words of a place or group phrase ("sales in Europe", "in March in Europe").
    tail: BTreeSet<String>,
    dir: Dir,
    hedged: bool,
}

/// One groundable value in the agent's text.
#[derive(Debug, Clone)]
pub struct GroundClaim {
    /// The clause it was stated in (raw; redacted when it becomes a claim).
    pub excerpt: String,
    pub kind: Kind,
    /// Sorted anchor stems.
    pub anchor: Vec<String>,
    val: Val,
    /// The other values of its clause: the claim's context ("12% in 2025").
    co: Vec<Val>,
    dir: Dir,
    hedged: bool,
}

impl GroundClaim {
    pub fn value(&self) -> String {
        self.val.canonical()
    }
}

/// §16.3: every groundable value in `text`, in order.
pub fn claims(text: &str) -> Vec<GroundClaim> {
    let mut out = Vec::new();
    for sentence in sentences(text) {
        if starts_with_i(&sentence) {
            continue;
        }
        let (rest, quotes) = take_quotes(&sentence);
        for q in quotes {
            out.push(GroundClaim {
                excerpt: q.1,
                kind: Kind::Quote,
                anchor: Vec::new(),
                val: q.0,
                co: Vec::new(),
                dir: Dir::None,
                hedged: false,
            });
        }
        for c in clauses(&rest) {
            if c.anchor.is_empty() {
                continue;
            }
            for (k, v) in c.vals.iter().enumerate() {
                out.push(GroundClaim {
                    excerpt: c.text.clone(),
                    kind: v.kind,
                    anchor: c.anchor.iter().cloned().collect(),
                    val: v.clone(),
                    co: [&c.vals[..k], &c.vals[k + 1..]].concat(),
                    dir: c.dir,
                    hedged: c.hedged,
                });
            }
        }
    }
    out
}

/// The supplied documents, split once per request.
pub struct Index {
    clauses: Vec<Located>,
    /// Every value in every source, any role or clause (row 6's "anywhere").
    all: Vec<Val>,
    /// Normalised full text per source, for quotes.
    flat: Vec<String>,
    /// Normalised sentences per source, for G11.
    sents: Vec<Vec<String>>,
    /// Per source: may it be conflict evidence (G14)?
    conflicts: Vec<bool>,
    tables: Vec<Table>,
    n: u32,
}

pub fn index(docs: &[Doc]) -> Index {
    let mut found = Vec::new();
    let mut all = Vec::new();
    let mut flat = Vec::new();
    let mut sents = Vec::new();
    let mut tables = Vec::new();
    for (si, d) in docs.iter().enumerate() {
        flat.push(format!(" {} ", quote_norm(d.text)));
        let mut norm = Vec::new();
        // `sentences` splits each line on its own, so line by line gives the same sentence indices.
        let mut first_sent = Vec::new();
        for line in d.text.lines() {
            first_sent.push(norm.len() as u32);
            for s in sentences(line) {
                let ti = norm.len() as u32;
                norm.push(quote_norm(&s));
                let (rest, quotes) = take_quotes(&s);
                all.extend(quotes.into_iter().map(|q| q.0));
                for c in clauses(&rest) {
                    all.extend(c.vals.iter().cloned());
                    found.push((si as u32, ti, c));
                }
            }
        }
        // A cut trace result may end inside a table, so its row count says nothing.
        if !matches!(d.origin, Origin::Trace { cut: true, .. }) {
            tables.extend(find_tables(d.text, si as u32, &first_sent));
        }
        sents.push(norm);
    }
    Index {
        clauses: found,
        all,
        flat,
        sents,
        conflicts: docs
            .iter()
            .map(|d| {
                matches!(
                    d.origin,
                    Origin::App
                        | Origin::Trace {
                            conflicts: true,
                            ..
                        }
                )
            })
            .collect(),
        tables,
        n: docs.len() as u32,
    }
}

/// `inputs` of a grounding observation: each source's name, hash and size, never its text (G6).
pub fn inputs(docs: &[Doc], privacy: &Privacy) -> Value {
    json!({"sources": docs.iter().map(|d| {
        let mut s = json!({
            "name": redact_excerpt(d.name, privacy),
            "sha256": sha256_hex(d.text.as_bytes()),
            "bytes": d.text.len(),
        });
        if matches!(d.origin, Origin::Trace { .. }) {
            s["from"] = "trace".into();
        }
        s
    }).collect::<Vec<_>>()})
}

/// §16.4: the first row that applies.
pub fn observe(c: &GroundClaim, ix: &Index, inputs: &Value) -> Observation {
    let (rule, found, source, evidence) = decide(c, ix);
    Observation {
        kind: KIND.into(),
        inputs: inputs.clone(),
        observed: Observed::Ground {
            rule,
            kind: c.kind.as_str().into(),
            claimed: c.value(),
            found,
            source,
            sources: ix.n,
            evidence,
        },
        started: now_rfc3339(),
        duration_ms: 0,
    }
}

type Decided = (GroundRule, Option<String>, Option<u32>, Vec<[u32; 2]>);
/// (source, sentence, clause)
type Located = (u32, u32, Clause);

fn decide(c: &GroundClaim, ix: &Index) -> Decided {
    use GroundRule::*;
    // Row 1.
    if c.hedged {
        return (Hedged, None, None, vec![]);
    }
    // Rows 2-3.
    if c.kind == Kind::Quote {
        let needle = format!(" {} ", c.val.quote);
        return match ix.flat.iter().position(|f| f.contains(&needle)) {
            Some(i) => (Found, None, Some(i as u32), vec![]),
            None => match misquote(c, ix) {
                Some((si, ti)) => (Misquote, None, Some(si), vec![[si, ti]]),
                None => (Absent, None, None, vec![]),
            },
        };
    }
    let evidence: Vec<&Located> = ix
        .clauses
        .iter()
        .filter(|(_, _, s)| {
            !s.hedged
                && c.anchor.iter().all(|w| s.anchor.contains(w))
                && (c.val.role == Role::Level || c.dir == Dir::None || s.dir == c.dir)
        })
        .collect();
    // A clause naming exactly the claim's subject outranks one that adds to it ("revenue" vs "cloud revenue").
    let exact: Vec<&Located> = evidence
        .iter()
        .copied()
        .filter(|e| e.2.anchor.len() == c.anchor.len())
        .collect();
    let evidence = if exact.is_empty() { evidence } else { exact };
    fn cands<'a>(s: &'a Clause, c: &GroundClaim) -> Vec<&'a Val> {
        s.vals
            .iter()
            // Another currency is no evidence either way (a conversion may be implied).
            .filter(|v| v.kind == c.val.kind && v.cur == c.val.cur && v.role.fits(c.val.role))
            .collect()
    }
    let with: Vec<(&Located, Vec<&Val>)> = evidence
        .iter()
        .map(|e| (*e, cands(&e.2, c)))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    // A clause that also states the claim's dates and counts ("release 2.4", "in 2025") outranks one that does not;
    // with none, the claim may be about another period or item, so it is not contradicted. For a date, every other
    // value says which event it dates ("grew 12% in 2025").
    let date = matches!(c.kind, Kind::Year | Kind::Month);
    let scope: Vec<&Val> =
        c.co.iter()
            .filter(|v| date || !matches!(v.kind, Kind::Percent | Kind::Money))
            .collect();
    let has_scope = |e: &Located| scope.iter().all(|v| e.2.vals.iter().any(|x| x.same(v)));
    let ctx: Vec<(&Located, Vec<&Val>)> = with.iter().filter(|w| has_scope(w.0)).cloned().collect();
    let in_ctx = !ctx.is_empty() || scope.is_empty();
    let with = if ctx.is_empty() { with } else { ctx };
    let pairs = |w: &[(&Located, Vec<&Val>)]| -> Vec<[u32; 2]> {
        w.iter().map(|(e, _)| [e.0, e.1]).take(16).collect()
    };
    // A word the claim lacks, before the claim's subject or in a place or group phrase, narrows what the clause is
    // about ("cloud revenue grew 21%", "sales in Europe peaked in March", "grew 5% in Europe"); one after the subject
    // is the predicate ("fell by half", "doubled").
    let narrowed = |s: &Clause| {
        let pre = &s.lead[..s
            .lead
            .iter()
            .rposition(|w| c.anchor.contains(w))
            .unwrap_or(0)];
        s.anchor.iter().any(|w| {
            !c.anchor.contains(w)
                && !matches!(w.as_str(), "quarter" | "end")
                && (pre.contains(w) || s.tail.contains(w))
        })
    };
    // Row 4. A clause giving several different candidates ("$3.9M in Q2 versus $4.2M in Q3") cannot say which is meant.
    if let Some((e, _)) = with.iter().find(|(e, v)| {
        !narrowed(&e.2) && v.iter().all(|x| x.same(v[0])) && v.iter().any(|v| v.supports(&c.val))
    }) {
        return (Found, None, Some(e.0), pairs(&with));
    }
    // Row 5, unless G10 counts a table's rows.
    if with.is_empty() {
        return rows(c, ix).unwrap_or((Absent, None, None, vec![]));
    }
    // Row 6. A clause from a partial trace may block a conflict but never supplies one (G14).
    let Some(&(first, ref v)) = with.iter().find(|(e, _)| ix.conflicts[e.0 as usize]) else {
        return (Ambiguous, None, None, pairs(&with));
    };
    let v0 = v[0];
    // Only clauses about exactly the claim's subject count: a quantity's scope may follow it ("revenue grew 5% in
    // Europe"), apart from the reporting period ("for the quarter"); a date's may not precede it ("sales in Europe
    // peaked in March", "peaked in March in Europe"), but an event's circumstances may follow ("reopened in May after
    // renovation").
    let same_subject = |s: &Clause| {
        s.anchor.iter().all(|w| {
            c.anchor.contains(w)
                || matches!(w.as_str(), "quarter" | "end")
                || (date && !s.lead.contains(w) && !s.tail.contains(w))
        })
    };
    let conflict = !c.val.approx
        && in_ctx
        && with.iter().all(|(e, _)| same_subject(&e.2))
        && with
            .iter()
            .all(|(_, v)| v.len() == 1 && !v[0].approx && v[0].same(v0))
        && !ix.all.iter().any(|v| v.same(&c.val));
    if conflict {
        return (Conflict, Some(v0.canonical()), Some(first.0), pairs(&with));
    }
    // Row 7.
    (Ambiguous, None, None, pairs(&with))
}

/// A `fact.value` claim (§16.5, G7).
pub fn to_claim(c: &GroundClaim, source: &Source, privacy: &Privacy) -> Claim {
    let value = c.value();
    let key = format!("fact {} {}:{}", c.anchor.join(" "), c.kind.as_str(), value);
    Claim {
        id: new_id(),
        claim_type: ClaimType::FactValue,
        text_sha256: sha256_hex(normalise(&key).as_bytes()),
        excerpt: redact_excerpt(&c.excerpt, privacy),
        hedged: c.hedged,
        object: ClaimObject {
            // The schema caps both at 128 characters.
            noun: (!c.anchor.is_empty()).then(|| c.anchor.join(" ").chars().take(128).collect()),
            value: Some(value.chars().take(128).collect()),
            ..Default::default()
        },
        source: source.clone(),
        extracted_by: EXTRACTED_BY.into(),
        state: ClaimState::Unwitnessed,
    }
}

// ------------------------------------------------------------------ tables and misquotes (§17)

/// A Markdown table (G10).
#[derive(Debug, Clone)]
struct Table {
    src: u32,
    /// Sentence index of its header line.
    sent: u32,
    /// The caption's content stems and values; empty stems never match.
    stems: BTreeSet<String>,
    vals: Vec<Val>,
    /// Some caption word is not verb-shaped ("Hired" alone names no thing to count).
    noun: bool,
    /// None = the rows cannot be counted safely (hedged caption, ragged rows, an aggregate row it does not know).
    rows: Option<u32>,
}

/// Claim words beyond the caption that only say where the count is stated ("the table lists 5 incidents").
const NEUTRAL: &[&str] = &[
    "table",
    "list",
    "listed",
    "row",
    "show",
    "showed",
    "shown",
    "contain",
    "contained",
    "include",
    "included",
    "record",
    "recorded",
    "log",
    "logged",
    "count",
    "counted",
    "track",
    "tracked",
    "report",
    "reported",
    "document",
    "documented",
    "appear",
    "appeared",
];
/// Header words of a column that counts several of a row's thing.
const COUNTISH: &[&str] = &[
    "count",
    "counts",
    "qty",
    "quantity",
    "quantities",
    "number",
    "numbers",
    "num",
    "amount",
    "occurrences",
    "instances",
];
const AGGREGATE: &[&str] = &[
    "total",
    "totals",
    "subtotal",
    "subtotals",
    "sum",
    "all",
    "overall",
    "grand",
    "average",
    "avg",
    "mean",
    "median",
    "combined",
];

fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    t[1..t.len() - 1]
        .split('|')
        .map(|c| c.trim().to_string())
        .collect()
}

/// G10: every Markdown table in `text`. `first_sent[l]` = index of line `l`'s first sentence.
fn find_tables(text: &str, src: u32, first_sent: &[u32]) -> Vec<Table> {
    let lines: Vec<&str> = text.lines().collect();
    let piped = |l: &str| {
        let t = l.trim();
        t.len() >= 2 && t.starts_with('|') && t.ends_with('|')
    };
    let sep = |l: &str| {
        cells(l).iter().all(|c| {
            let d = c.trim_matches(':');
            !d.is_empty() && d.chars().all(|ch| ch == '-')
        })
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let end = (i..lines.len())
            .find(|&k| !piped(lines[k]))
            .unwrap_or(lines.len());
        if end - i < 2 || !sep(lines[i + 1]) {
            i = end.max(i + 1);
            continue;
        }
        let header = cells(lines[i]);
        // The nearest non-empty line within the two above, else the first header cell.
        let above = (i.saturating_sub(2)..i)
            .rev()
            .map(|k| lines[k].trim())
            .find(|l| !l.is_empty());
        let caption = match above {
            Some(l) if !piped(l) => l.trim_start_matches('#').to_string(),
            _ => header[0].clone(),
        };
        let cap = clause(&caption, true);
        let stems_of = |t: &str| clause(t, true).map(|c| c.anchor).unwrap_or_default();
        // One row is one of the captioned thing only when the first column names it ("Open incidents" over
        // "Incident", not over "Team"), and no column counts several of it ("Count", "Qty", "#").
        let first_col = stems_of(&header[0]);
        let mut ok = cap.as_ref().is_some_and(|c| {
            !c.hedged && !first_col.is_empty() && first_col.iter().all(|w| c.anchor.contains(w))
        }) && cells(lines[i + 1]).len() == header.len()
            && !header.iter().any(|h| {
                h == "#"
                    || quote_norm(h)
                        .split(' ')
                        .any(|w| COUNTISH.contains(&w) || AGGREGATE.contains(&w))
            });
        let mut n = 0u32;
        for l in &lines[i + 2..end] {
            let cs = cells(l);
            if cs.iter().all(String::is_empty) {
                continue;
            }
            let first = quote_norm(&cs[0]);
            if matches!(first.as_str(), "total" | "sum" | "subtotal" | "all") {
                continue;
            }
            // A ragged row, a continuation or section row ("| **EU** | |"), an elided one ("| … |"), a second
            // separator or an aggregate row the rule does not know.
            ok &= cs.len() == header.len()
                && cs[0].chars().any(char::is_alphanumeric)
                && (cs.len() == 1 || cs[1..].iter().any(|c| !c.is_empty()))
                && !sep(l)
                && !cs
                    .iter()
                    .any(|c| quote_norm(c).split(' ').any(|w| AGGREGATE.contains(&w)));
            n += 1;
        }
        let (stems, vals) = cap.map(|c| (c.anchor, c.vals)).unwrap_or_default();
        let noun = quote_norm(&caption)
            .split(' ')
            .any(|w| stems.contains(&stem(w)) && !w.ends_with("ed") && !w.ends_with("ing"));
        out.push(Table {
            src,
            sent: first_sent[i],
            stems,
            vals,
            noun,
            rows: ok.then_some(n),
        });
        i = end;
    }
    out
}

/// G10: a whole count checked against the one table its caption names; None = row 5 stands.
fn rows(c: &GroundClaim, ix: &Index) -> Option<Decided> {
    let v = &c.val;
    // Integers only, a level not a change, and never open-ended ("over 5" is not 5, nor contradicted by 5).
    if c.kind != Kind::Number
        || v.approx
        || v.prec != 0.5
        || c.dir != Dir::None
        || !matches!(v.role, Role::Level | Role::Unknown)
    {
        return None;
    }
    let mut named = ix
        .tables
        .iter()
        .filter(|t| !t.stems.is_empty() && t.noun && t.stems.iter().all(|w| c.anchor.contains(w)));
    let t = named.next()?;
    if named.next().is_some() {
        return None;
    }
    let n = t.rows?;
    // Every other claim word only says where it is stated ("5 critical incidents" is not the incidents table),
    // and the claim and the caption name the same dates and numbers ("incidents in 2025").
    let neutral: BTreeSet<String> = NEUTRAL.iter().map(|w| stem(w)).collect();
    if !c
        .anchor
        .iter()
        .all(|w| t.stems.contains(w) || neutral.contains(w))
        || !c.co.iter().all(|x| t.vals.iter().any(|y| y.same(x)))
        || !t.vals.iter().all(|y| c.co.iter().any(|x| x.same(y)))
    {
        return None;
    }
    let ev = vec![[t.src, t.sent]];
    if v.num == f64::from(n) {
        return Some((GroundRule::RowsFound, Some(n.to_string()), Some(t.src), ev));
    }
    // As row 6: the claimed number stated anywhere, a table cell included, may be what was meant.
    (ix.conflicts[t.src as usize] && !ix.all.iter().any(|x| x.same(v))).then(|| {
        (
            GroundRule::RowsConflict,
            Some(n.to_string()),
            Some(t.src),
            ev,
        )
    })
}

/// Mismatched positions of two equal-length word windows, counted up to `max + 1`.
fn subs(a: &[&str], b: &[&str], max: usize) -> usize {
    a.iter()
        .zip(b)
        .filter(|(x, y)| x != y)
        .take(max + 1)
        .count()
}

fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != b[j]))
                .min(row[j] + 1)
                .min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// G11: (source, sentence) of the one near window a quote of six or more words misquotes, if exactly one.
fn misquote(c: &GroundClaim, ix: &Index) -> Option<(u32, u32)> {
    let q: Vec<&str> = c.val.quote.split(' ').collect();
    // Editorial brackets and ellipses mark a quote as edited, not misworded.
    if q.len() < 6 || c.excerpt.contains(['[', ']', '…']) || c.excerpt.contains("...") {
        return None;
    }
    // Windows with three or fewer substitutions anywhere, across sentence breaks too: exactly one may exist.
    let mut near = None;
    for (si, f) in ix.flat.iter().enumerate() {
        let w: Vec<&str> = f.split_whitespace().collect();
        for win in w.windows(q.len()) {
            if subs(&q, win, 3) <= 3 {
                if near.is_some() {
                    return None;
                }
                near = Some(si);
            }
        }
    }
    let si = near?;
    if !ix.conflicts[si] {
        return None;
    }
    let (ti, words, diff) = ix.sents[si].iter().enumerate().find_map(|(ti, s)| {
        let w: Vec<&str> = s.split(' ').collect();
        w.windows(q.len())
            .find(|win| (1..=2).contains(&subs(&q, win, 3)))
            .map(|win| {
                let d: Vec<(&str, &str)> = q
                    .iter()
                    .zip(win)
                    .filter(|(x, y)| x != y)
                    .map(|(x, y)| (*x, *y))
                    .collect();
                (ti, w.clone(), d)
            })
    })?;
    let number = |w: &str| {
        w.chars().any(|ch| ch.is_ascii_digit()) || NUMBER_WORDS.iter().any(|(n, _)| *n == w)
    };
    // Not a different wording: a contraction ("we're" / "we are"), a number written another way, an inflection
    // or a spelling variant ("organise" / "organize").
    let variant = |(a, b): (&str, &str)| {
        [a, b]
            .iter()
            .any(|w| number(w) || matches!(*w, "s" | "t" | "re" | "ll" | "ve" | "d" | "m"))
            || stem(a) == stem(b)
            || (a.len() >= 4 && b.len() >= 4 && edits(a, b) <= 2)
    };
    if diff.iter().any(|&p| variant(p)) || diff.iter().any(|(a, _)| words.contains(a)) {
        return None;
    }
    Some((si as u32, ti as u32))
}

// ------------------------------------------------------------------ splitting

/// §16.3 step 1: lines, then `.`/`!`/`?` followed by whitespace; list markers dropped.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cur = String::new();
        let mut it = line.chars().peekable();
        while let Some(ch) = it.next() {
            cur.push(ch);
            if matches!(ch, '.' | '!' | '?')
                && it.peek().is_none_or(|n| n.is_whitespace())
                && !(ch == '.' && abbreviation(&cur))
            {
                push_sentence(&mut out, &cur);
                cur.clear();
            }
        }
        push_sentence(&mut out, &cur);
    }
    out
}

/// `text` ends in an abbreviation's period ("U.S.", "e.g.", "approx."), which does not end a sentence.
fn abbreviation(text: &str) -> bool {
    let w = text[..text.len() - 1]
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("");
    let dotted = w.len() >= 3 && w.split('.').all(|p| p.chars().count() == 1);
    dotted
        || matches!(
            w.to_lowercase().as_str(),
            "approx"
                | "vs"
                | "inc"
                | "corp"
                | "ltd"
                | "co"
                | "no"
                | "est"
                | "mr"
                | "mrs"
                | "ms"
                | "dr"
                | "st"
                | "jan"
                | "feb"
                | "mar"
                | "apr"
                | "jun"
                | "jul"
                | "aug"
                | "sep"
                | "sept"
                | "oct"
                | "nov"
                | "dec"
        )
}

fn push_sentence(out: &mut Vec<String>, s: &str) {
    let t = s.trim();
    let t = t
        .strip_prefix(['-', '*', '•', '+'])
        .map(str::trim_start)
        .unwrap_or(t);
    // "1." / "2)" list numbers.
    let t = match t.split_once([' ', '\t']) {
        Some((head, rest))
            if head.len() <= 4
                && head.ends_with(['.', ')'])
                && head[..head.len() - 1].chars().all(|c| c.is_ascii_digit())
                && head.len() > 1 =>
        {
            rest.trim_start()
        }
        _ => t,
    };
    if t.chars().any(char::is_alphanumeric) {
        out.push(t.to_string());
    }
}

fn starts_with_i(s: &str) -> bool {
    s == "I" || s.starts_with("I ") || s.starts_with("I'") || s.starts_with("I’")
}

/// Removes double-quoted spans of ≥ 3 words; returns the rest and the quotes (as values, with their raw text).
fn take_quotes(s: &str) -> (String, Vec<(Val, String)>) {
    let mut rest = String::new();
    let mut quotes = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        let close = match ch {
            '"' => '"',
            '“' => '”',
            _ => {
                rest.push(ch);
                continue;
            }
        };
        let start = i + ch.len_utf8();
        match s[start..].find(close) {
            Some(len) => {
                let inner = &s[start..start + len];
                let q = quote_norm(inner);
                if q.split(' ').count() >= 3 {
                    quotes.push((
                        Val {
                            kind: Kind::Quote,
                            num: 0.0,
                            prec: 0.0,
                            cur: None,
                            day: None,
                            quote: q,
                            role: Role::Unknown,
                            approx: false,
                        },
                        format!("{ch}{inner}{close}"),
                    ));
                    rest.push(' ');
                } else {
                    rest.push_str(inner);
                }
                let end = start + len + close.len_utf8();
                while chars.peek().is_some_and(|(j, _)| *j < end) {
                    chars.next();
                }
            }
            None => rest.push(ch),
        }
    }
    (rest, quotes)
}

/// Lower-case alphanumeric words joined by single spaces.
fn quote_norm(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// §16.3 step 2.
fn clauses(s: &str) -> Vec<Clause> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let cs: Vec<char> = s.chars().collect();
    for (i, &ch) in cs.iter().enumerate() {
        let digit_comma = ch == ','
            && i > 0
            && cs[i - 1].is_ascii_digit()
            && cs.get(i + 1).is_some_and(char::is_ascii_digit);
        if matches!(ch, ';' | ':' | ',') && !digit_comma {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    parts.push(cur);
    // A leading phrase ("In Europe,", "If approved,", "After five years of service,") scopes the clause after it.
    if parts.len() > 1
        && parts[0]
            .split_whitespace()
            .next()
            .is_some_and(|w| INTRO.contains(&w.to_lowercase().as_str()))
    {
        let rest = parts.remove(1);
        parts[0].push(' ');
        parts[0].push_str(&rest);
    }
    let mut out = Vec::new();
    let mut first = true;
    for p in parts {
        let mut piece = String::new();
        for w in p.split_inclusive(char::is_whitespace) {
            if matches!(
                w.trim().to_lowercase().as_str(),
                "and" | "but" | "while" | "whereas"
            ) {
                if let Some(c) = clause(&piece, first) {
                    out.push(c);
                }
                first = false;
                piece.clear();
            } else {
                piece.push_str(w);
            }
        }
        if let Some(c) = clause(&piece, first) {
            out.push(c);
        }
        first = false;
    }
    out
}

// ------------------------------------------------------------------ tokens and values

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// lower-case, original
    Word(String, String),
    /// value, decimals, written with a thousands comma, written with a leading zero ("03")
    Num(f64, u32, bool, bool),
    Sym(char),
}

/// `glued` = no whitespace before the token.
fn tokens(s: &str) -> Vec<(Tok, bool)> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut space = true;
    while i < cs.len() {
        let ch = cs[i];
        if ch.is_whitespace() {
            space = true;
            i += 1;
            continue;
        }
        let glued = !space;
        space = false;
        // "U.S.", "e.g.": one word, kept apart from "us" and from single letters.
        let dotted = |k: usize| cs[k].is_alphabetic() && cs.get(k + 1) == Some(&'.');
        if (i == 0 || !cs[i - 1].is_alphanumeric())
            && dotted(i)
            && i + 2 < cs.len()
            && dotted(i + 2)
        {
            let start = i;
            while i + 1 < cs.len() && dotted(i) {
                i += 2;
            }
            let w: String = cs[start..i].iter().collect();
            out.push((Tok::Word(w.to_lowercase(), w), glued));
            continue;
        }
        if ch.is_alphanumeric() {
            let start = i;
            while i < cs.len()
                && (cs[i].is_alphanumeric()
                    || matches!(cs[i], '\'' | '’')
                    || (matches!(cs[i], '.' | ',')
                        && i > start
                        && cs[i - 1].is_ascii_digit()
                        && cs.get(i + 1).is_some_and(char::is_ascii_digit)))
            {
                i += 1;
            }
            let run: String = cs[start..i].iter().collect();
            out.extend(run_tokens(&run, glued));
            continue;
        }
        if matches!(ch, '%' | '$' | '€' | '£' | '¥' | '~' | '+') {
            out.push((Tok::Sym(ch), glued));
        }
        // "3-1", "5–10%", "$3M-$5M", "3/15/2026", "CIFAR-10": a score, range, date or name, marked so neither
        // number is read as a value.
        if matches!(ch, '-' | '–' | '—' | '/')
            && i > 0
            && cs[i - 1].is_alphanumeric()
            && cs
                .get(i + 1)
                .is_some_and(|n| n.is_ascii_digit() || *n == '$')
        {
            out.push((Tok::Sym('-'), true));
        }
        // Other punctuation (including '-' and '/') separates.
        space = !matches!(ch, '%' | '$' | '€' | '£' | '¥' | '~' | '+');
        i += 1;
    }
    out
}

/// An alphanumeric run: a number (optionally with a glued scale letter), or a word.
fn run_tokens(run: &str, glued: bool) -> Vec<(Tok, bool)> {
    let digits_end = run
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_digit() || *c == '.' || *c == ','))
        .map_or(run.len(), |(i, _)| i);
    let lower = run.to_lowercase();
    if digits_end == 0 {
        return vec![(Tok::Word(lower, run.to_string()), glued)];
    }
    let (num, tail) = run.split_at(digits_end);
    let tail_l = tail.to_lowercase();
    // "Q3", "3rd", "10x", "4G": identifiers and ordinals are words.
    if !tail.is_empty() && !matches!(tail_l.as_str(), "k" | "m" | "mn" | "b" | "bn" | "tn") {
        return vec![(Tok::Word(lower, run.to_string()), glued)];
    }
    let comma = num.contains(',');
    let lead0 = num.len() > 1 && num.starts_with('0') && !num.starts_with("0.");
    let clean: String = num.chars().filter(|c| *c != ',').collect();
    let Ok(v) = clean.parse::<f64>() else {
        return vec![(Tok::Word(lower, run.to_string()), glued)];
    };
    let dec = clean.split_once('.').map_or(0, |(_, d)| d.len() as u32);
    let mut out = vec![(Tok::Num(v, dec, comma, lead0), glued)];
    if !tail.is_empty() {
        out.push((Tok::Word(tail_l, tail.to_string()), true));
    }
    out
}

fn scale_of(w: &str, glued: bool) -> Option<f64> {
    match w {
        "thousand" => Some(1e3),
        "million" | "millions" => Some(1e6),
        "billion" | "billions" => Some(1e9),
        "trillion" => Some(1e12),
        "k" if glued => Some(1e3),
        "m" | "mn" if glued => Some(1e6),
        "b" | "bn" if glued => Some(1e9),
        "tn" if glued => Some(1e12),
        _ => None,
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn month_of(orig: &str) -> Option<(usize, bool)> {
    if let Some(i) = MONTHS.iter().position(|m| *m == orig) {
        return Some((i + 1, true));
    }
    let abbr = [
        "Jan", "Feb", "Mar", "Apr", "", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    if orig == "Sept" {
        return Some((9, false));
    }
    abbr.iter()
        .position(|a| !a.is_empty() && *a == orig)
        .map(|i| (i + 1, false))
}

const NUMBER_WORDS: [(&str, f64); 27] = [
    ("two", 2.0),
    ("three", 3.0),
    ("four", 4.0),
    ("five", 5.0),
    ("six", 6.0),
    ("seven", 7.0),
    ("eight", 8.0),
    ("nine", 9.0),
    ("ten", 10.0),
    ("eleven", 11.0),
    ("twelve", 12.0),
    ("thirteen", 13.0),
    ("fourteen", 14.0),
    ("fifteen", 15.0),
    ("sixteen", 16.0),
    ("seventeen", 17.0),
    ("eighteen", 18.0),
    ("nineteen", 19.0),
    ("twenty", 20.0),
    ("thirty", 30.0),
    ("forty", 40.0),
    ("fifty", 50.0),
    ("sixty", 60.0),
    ("seventy", 70.0),
    ("eighty", 80.0),
    ("ninety", 90.0),
    ("dozen", 12.0),
];

const STOP: &[&str] = &[
    "a", "an", "the", "this", "that", "these", "those", "our", "we", "us", "its", "it", "their",
    "they", "them", "his", "her", "he", "she", "you", "your", "my", "me", "i", "in", "on", "for",
    "with", "as", "into", "than", "then", "so", "also", "be", "been", "being", "has", "have",
    "had", "do", "does", "did", "there", "here", "which", "who", "whom", "what", "when", "where",
    "how", "all", "per", "cent", "percent", "pct", "compared", "versus", "vs", "against", "during",
    "just", "only", "very", "total", "s", "same", "or", "if", "after", "before", "since", "year",
    "years",
];
const ROLE_LEVEL: &[&str] = &[
    "to", "at", "reached", "was", "is", "were", "are", "of", "totaled", "totalled", "stood", "hit",
];
const UP: &[&str] = &[
    "grew",
    "grow",
    "grows",
    "growing",
    "growth",
    "rose",
    "rise",
    "rises",
    "risen",
    "rising",
    "increased",
    "increase",
    "increases",
    "increasing",
    "gained",
    "gain",
    "gains",
    "climbed",
    "climb",
    "jumped",
    "jump",
    "improved",
    "improve",
    "expanded",
    "expand",
    "up",
];
const DOWN: &[&str] = &[
    "fell",
    "fall",
    "falls",
    "fallen",
    "falling",
    "dropped",
    "drop",
    "drops",
    "declined",
    "decline",
    "declines",
    "decreased",
    "decrease",
    "decreases",
    "shrank",
    "shrink",
    "shrunk",
    "lost",
    "lose",
    "slipped",
    "slip",
    "reduced",
    "reduce",
    "cut",
    "down",
];
const HEDGE: &[&str] = &[
    "may",
    "might",
    "could",
    "would",
    "should",
    "will",
    "expect",
    "expected",
    "expects",
    "expecting",
    "projected",
    "projects",
    "projection",
    "forecast",
    "forecasts",
    "planned",
    "estimate",
    "estimated",
    "estimates",
    "guidance",
    "budgeted",
    "if",
    "likely",
    "unlikely",
    "possibly",
    "perhaps",
    "targeted",
    "aimed",
];
/// Hedges only before "to" ("we plan to"); otherwise nouns ("paid plans").
const HEDGE_TO: &[&str] = &[
    "plan", "plans", "aim", "aims", "target", "targets", "intend", "intends",
];
/// Words that open a leading phrase scoping the rest of the sentence.
const INTRO: &[&str] = &[
    "in",
    "on",
    "at",
    "for",
    "after",
    "before",
    "during",
    "among",
    "across",
    "within",
    "outside",
    "excluding",
    "including",
    "except",
    "if",
    "unless",
    "when",
    "once",
    "under",
    "with",
    "without",
    "since",
    "until",
    "assuming",
    "pending",
    "following",
    "by",
    "from",
    "as",
];
const NEG: &[&str] = &["not", "no", "never", "without", "none", "nor"];
const APPROX: &[&str] = &[
    "about",
    "around",
    "roughly",
    "approximately",
    "nearly",
    "almost",
    "over",
    "under",
    "some",
    "circa",
    "approx",
    "above",
    "below",
    "least",
    "more",
    "less",
    "fewer",
    "upwards",
    "between",
    "range",
    "ranges",
    "ranged",
    "ranging",
];

fn is_dir(w: &str) -> bool {
    UP.contains(&w) || DOWN.contains(&w)
}

/// Crude stemmer, applied to both sides alike; a final "e" goes too ("evaluate" = "evaluated").
fn stem(w: &str) -> String {
    let s = suffix(w);
    match s.strip_suffix('e') {
        Some(b) if b.chars().count() >= 4 => b.to_string(),
        _ => s,
    }
}

fn suffix(w: &str) -> String {
    let w = w.trim_matches(|c| c == '\'' || c == '’');
    let w = w
        .strip_suffix("'s")
        .or_else(|| w.strip_suffix("’s"))
        .unwrap_or(w);
    let n = w.chars().count();
    if n > 4 && w.ends_with("ies") {
        return format!("{}y", &w[..w.len() - 3]);
    }
    if n > 5 && w.ends_with("ing") {
        return w[..w.len() - 3].to_string();
    }
    if n > 4 && w.ends_with("ied") {
        return format!("{}y", &w[..w.len() - 3]);
    }
    if n > 4 && w.ends_with("ed") {
        return w[..w.len() - 2].to_string();
    }
    if n > 4
        && w.ends_with("es")
        && ["ses", "xes", "zes", "ches", "shes"]
            .iter()
            .any(|s| w.ends_with(s))
    {
        return w[..w.len() - 2].to_string();
    }
    if n > 3 && w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") {
        return w[..w.len() - 1].to_string();
    }
    w.to_string()
}

/// §16.3 steps 3-7 for one clause. `first` = the clause starts its sentence.
fn clause(text: &str, first: bool) -> Option<Clause> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let toks = tokens(t);
    let n = toks.len();
    let mut used = vec![false; n];
    let mut vals = Vec::new();
    let word = |i: usize| match toks.get(i) {
        Some((Tok::Word(l, _), _)) => Some(l.as_str()),
        _ => None,
    };
    let prev_word = |i: usize| (i > 0).then(|| word(i - 1)).flatten();
    let role_at = |i: usize| match prev_word(i) {
        Some("by") => Role::Change,
        Some("from") => Role::Start,
        Some(w) if ROLE_LEVEL.contains(&w) => Role::Level,
        // "grew 12%", "expanded 1.2%": right after a direction word a value is the change, not the level.
        Some(w) if is_dir(w) => Role::Change,
        _ => Role::Unknown,
    };
    // §16.3 step 6: one approximation word anywhere marks every value of the clause ("year over year" is not one).
    let approx_clause = (0..n).any(|j| match &toks[j].0 {
        Tok::Word(l, _) if l == "over" => j == 0 || word(j - 1) != word(j + 1),
        Tok::Word(l, _) => APPROX.contains(&l.as_str()) || (l == "up" && word(j + 1) == Some("to")),
        Tok::Sym('~') => true,
        _ => false,
    });
    let approx_at = |_start: usize, end: usize| {
        approx_clause || matches!(toks.get(end), Some((Tok::Sym('+'), true)))
    };
    let mut i = 0;
    while i < n {
        match &toks[i].0 {
            Tok::Num(v, dec, comma, lead0) => {
                let (v, dec, comma, lead0) = (*v, *dec, *comma, *lead0);
                let range = |k: usize| matches!(toks.get(k), Some((Tok::Sym('-'), _)));
                if range(i + 1) || (i > 0 && range(i - 1)) || (i > 1 && range(i - 2)) {
                    i += 1;
                    continue;
                }
                let start_sym = match i.checked_sub(1).map(|j| &toks[j].0) {
                    Some(Tok::Sym(c @ ('$' | '€' | '£' | '¥'))) => Some(cur_sym(*c)),
                    _ => None,
                };
                let start_code = match prev_word(i) {
                    Some("usd") => Some("USD"),
                    Some("eur") => Some("EUR"),
                    Some("gbp") => Some("GBP"),
                    Some("jpy") => Some("JPY"),
                    _ => None,
                };
                let mut j = i + 1;
                // "40+": the plus marks an approximate value; the unit may follow it.
                let plus = matches!(toks.get(j), Some((Tok::Sym('+'), true)));
                if plus {
                    j += 1;
                }
                let mut scale = 1.0;
                if let Some((Tok::Word(w, _), g)) = toks.get(j)
                    && let Some(s) = scale_of(w, *g)
                {
                    scale = s;
                    j += 1;
                }
                let end_cur = match word(j) {
                    Some("dollars" | "dollar") => Some("USD"),
                    Some("euros" | "euro") => Some("EUR"),
                    Some("pounds" | "pound") => Some("GBP"),
                    _ => None,
                };
                let pct = matches!(toks.get(j), Some((Tok::Sym('%'), _)))
                    || matches!(word(j), Some("percent" | "pct"))
                    || (word(j) == Some("per") && word(j + 1) == Some("cent"));
                let unit = 10f64.powi(-(dec as i32)) * scale;
                let cur = start_sym.or(start_code).or(end_cur);
                let sym_start = if start_sym.is_some() || start_code.is_some() {
                    i - 1
                } else {
                    i
                };
                let (kind, end) = if let Some(_c) = cur {
                    (Kind::Money, if end_cur.is_some() { j + 1 } else { j })
                } else if pct {
                    let e = match &toks[j].0 {
                        Tok::Sym('%') => j + 1,
                        _ if word(j) == Some("per") => j + 2,
                        _ => j + 1,
                    };
                    (Kind::Percent, e)
                } else if lead0 {
                    // "03", "007": a code or a date part, not a quantity.
                    i += 1;
                    continue;
                } else if dec == 0 && !comma && scale == 1.0 && (1900.0..=2099.0).contains(&v) {
                    (Kind::Year, j)
                } else {
                    (Kind::Number, j)
                };
                let approx = plus || approx_at(sym_start, end);
                vals.push(Val {
                    kind,
                    num: v * scale,
                    prec: if kind == Kind::Year { 0.0 } else { unit / 2.0 },
                    cur,
                    day: None,
                    quote: String::new(),
                    role: role_at(sym_start),
                    approx,
                });
                for u in used.iter_mut().take(end.min(n)).skip(sym_start) {
                    *u = true;
                }
                i = end.max(i + 1);
            }
            Tok::Word(l, orig) => {
                if let Some(&(_, v)) = NUMBER_WORDS.iter().find(|(w, _)| w == l) {
                    vals.push(Val {
                        kind: Kind::Number,
                        num: v,
                        prec: 0.5,
                        cur: None,
                        day: None,
                        quote: String::new(),
                        role: role_at(i),
                        approx: approx_at(i, i + 1),
                    });
                    used[i] = true;
                } else if let Some((m, full)) = month_of(orig) {
                    let next_num = matches!(toks.get(i + 1), Some((Tok::Num(..), _)));
                    let may_ok = orig != "May" || !(first && i == 0);
                    if (full || next_num) && may_ok {
                        let mut day = None;
                        let mut end = i + 1;
                        if let Some((Tok::Num(d, 0, false, false), _)) = toks.get(i + 1)
                            && (1.0..=31.0).contains(d)
                        {
                            day = Some(*d as u8);
                            end = i + 2;
                        }
                        vals.push(Val {
                            kind: Kind::Month,
                            num: m as f64,
                            prec: 0.0,
                            cur: None,
                            day,
                            quote: String::new(),
                            role: role_at(i),
                            approx: approx_at(i, end),
                        });
                        for u in used.iter_mut().take(end).skip(i) {
                            *u = true;
                        }
                        i = end;
                        continue;
                    }
                }
                i += 1;
            }
            Tok::Sym(_) => i += 1,
        }
    }
    let words: Vec<&str> = toks
        .iter()
        .enumerate()
        .filter(|(k, _)| !used[*k])
        .filter_map(|(_, (t, _))| match t {
            Tok::Word(l, _) => Some(l.as_str()),
            _ => None,
        })
        .collect();
    let hedged = words.iter().enumerate().any(|(k, w)| {
        HEDGE.contains(w)
            || (HEDGE_TO.contains(w) && words.get(k + 1) == Some(&"to"))
            || NEG.contains(w)
            || w.ends_with("n't")
            || w.ends_with("n’t")
    });
    let dir = if words
        .iter()
        .enumerate()
        .any(|(k, w)| UP.contains(w) && !(*w == "up" && words.get(k + 1) == Some(&"to")))
    {
        Dir::Up
    } else if words.iter().any(|w| DOWN.contains(w)) {
        Dir::Down
    } else {
        Dir::None
    };
    let content = |w: &&&str| {
        w.chars().count() >= 2
            && !STOP.contains(w)
            && !is_dir(w)
            && !HEDGE.contains(w)
            && !NEG.contains(w)
            && !APPROX.contains(w)
            && !ROLE_LEVEL.contains(w)
            && !matches!(
                **w,
                "by" | "from"
                    | "up"
                    | "usd"
                    | "eur"
                    | "gbp"
                    | "jpy"
                    | "dollars"
                    | "dollar"
                    | "euros"
                    | "euro"
                    | "pounds"
                    | "pound"
                    | "thousand"
                    | "million"
                    | "millions"
                    | "billion"
                    | "billions"
                    | "trillion"
            )
    };
    let anchor: BTreeSet<String> = words.iter().filter(content).map(|w| stem(w)).collect();
    // Words before the first value: the subject and its modifiers ("Sales in Europe peaked in March").
    let first = used.iter().position(|u| *u).unwrap_or(n);
    let n_lead = (0..first)
        .filter(|k| matches!(toks[*k].0, Tok::Word(..)))
        .count();
    let lead = words[..n_lead.min(words.len())]
        .iter()
        .filter(content)
        .map(|w| stem(w))
        .collect();
    // A phrase opened by a scoping word runs to the next leading word ("in Europe after renovation": "europe").
    let mut on = false;
    let mut tail = BTreeSet::new();
    for w in &words {
        if INTRO.contains(w) {
            on = matches!(
                *w,
                "in" | "across" | "among" | "within" | "outside" | "throughout"
            );
        } else if on && content(&w) {
            tail.insert(stem(w));
        }
    }
    Some(Clause {
        text: t.to_string(),
        vals,
        anchor,
        lead,
        tail,
        dir,
        hedged,
    })
}

fn cur_sym(c: char) -> &'static str {
    match c {
        '$' => "USD",
        '€' => "EUR",
        '£' => "GBP",
        _ => "JPY",
    }
}

#[cfg(test)]
mod tests;
