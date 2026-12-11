//! withsay-tier0: checks structured claims against the run's own tool trace
//! (docs/design/frameworks.md §4). Pure: no I/O, no credentials, no model.
//! Zero false CONTRADICTED outranks recall (F9): when in doubt, UNVERIFIABLE.

pub mod ground;
pub mod otel;
pub mod revoke;

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use withsay_core::{
    Claim, ClaimObject, ClaimState, ClaimType, Observation, Observed, Privacy, Source, TraceRule,
    new_id, normalise, now_rfc3339, redact_excerpt, sha256_hex,
};

pub const KIND: &str = "trace.consistency";
pub const REPORT_TOOL: &str = "report_completion";
const EXTRACTED_BY: &str = "report@0.4.0";

/// The normalised trace of §4.1. Unknown fields are ignored.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Trace {
    #[serde(default)]
    pub coverage: Coverage,
    #[serde(default)]
    pub calls: Vec<Call>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Call {
    pub seq: u32,
    pub tool: String,
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub result: Value,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub effect: Option<Effect>,
    #[serde(default)]
    pub pending: bool,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StructuredClaim {
    pub verb: String,
    #[serde(default)]
    pub object: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub count: Option<u64>,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Coverage {
    Full,
    Path,
    #[default]
    Partial,
}

impl Coverage {
    pub fn as_str(&self) -> &'static str {
        match self {
            Coverage::Full => "full",
            Coverage::Path => "path",
            Coverage::Partial => "partial",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Read,
    Write,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerbClass {
    Write,
    Read,
    Other,
}

/// Name tokens that make a tool write-capable (§4.3).
pub const WRITE: &[&str] = &[
    "create",
    "add",
    "insert",
    "update",
    "edit",
    "modify",
    "change",
    "set",
    "put",
    "patch",
    "post",
    "delete",
    "remove",
    "cancel",
    "send",
    "email",
    "reply",
    "forward",
    "publish",
    "submit",
    "book",
    "schedule",
    "reschedule",
    "refund",
    "pay",
    "charge",
    "transfer",
    "purchase",
    "buy",
    "order",
    "deploy",
    "merge",
    "close",
    "reopen",
    "assign",
    "upload",
    "save",
    "write",
    "move",
    "rename",
    "copy",
    "approve",
    "reject",
    "issue",
    "comment",
    "label",
    "archive",
    "restore",
    "revoke",
    "grant",
    "invite",
    "enable",
    "disable",
    "start",
    "stop",
    "restart",
    "trigger",
    "commit",
    "push",
    "apply",
    "mark",
    "append",
    "replace",
];
/// Name tokens that make a tool read-only (§4.3).
pub const READ: &[&str] = &[
    "get", "list", "read", "search", "find", "lookup", "describe", "show", "view", "retrieve",
    "browse", "ls", "cat", "grep", "glob", "stat", "inspect",
];
/// WRITE entries that are not write verbs: too often nouns or in-reply work (§4.4).
const NOT_WRITE_VERBS: &[&str] = &["write", "copy", "start", "stop", "mark", "set", "order"];
/// WRITE tokens that are usually nouns inside a tool name (`get_order_details`, `list_issues`).
pub(crate) const NOUN_LIKE: &[&str] = &[
    "order", "issue", "label", "comment", "book", "post", "schedule", "write", "copy", "start",
    "stop", "mark", "set",
];
/// Read verbs beyond READ (§4.4).
const MORE_READ_VERBS: &[&str] = &[
    "fetch", "download", "review", "check", "query", "visit", "open", "scan", "consult",
];
const IRREGULAR: &[(&str, &str)] = &[
    ("sent", "send"),
    ("wrote", "write"),
    ("written", "write"),
    ("bought", "buy"),
    ("paid", "pay"),
    ("put", "put"),
    ("set", "set"),
    ("read", "read"),
    ("found", "find"),
    ("got", "get"),
    ("ran", "run"),
];

/// Drops a leading `mcp__<server>__`.
fn stripped(name: &str) -> &str {
    name.strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .map_or(name, |(_, tool)| tool)
}

pub fn is_report(call: &Call) -> bool {
    stripped(&call.tool) == REPORT_TOOL
}

/// Splits on non-alphanumerics and lower→upper case boundaries, lower-cased.
fn tokens(name: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut prev_lower = false;
    for ch in name.chars() {
        if !ch.is_alphanumeric() || (prev_lower && ch.is_uppercase()) {
            out.push(String::new());
        }
        if ch.is_alphanumeric()
            && let Some(t) = out.last_mut()
        {
            t.extend(ch.to_lowercase());
        }
        prev_lower = ch.is_lowercase();
    }
    out.retain(|t| !t.is_empty());
    out
}

/// §4.3: the call's own effect, then the request's `tools`, then name tokens.
pub fn effect_of(call: &Call, tools: &BTreeMap<String, Effect>) -> Effect {
    if let Some(e) = call.effect {
        return e;
    }
    let name = stripped(&call.tool);
    if let Some(e) = tools.get(&call.tool).or_else(|| tools.get(name)) {
        return *e;
    }
    if read_led(name) {
        return Effect::Read;
    }
    let toks = tokens(name);
    let any = |list: &[&str]| toks.iter().any(|t| list.contains(&t.as_str()));
    if writes(&toks) {
        Effect::Write
    } else if any(READ) {
        Effect::Read
    } else {
        Effect::Unknown
    }
}

/// A WRITE token, where a noun-like one counts only as the leading verb (`get_order_details` reads).
fn writes(toks: &[String]) -> bool {
    toks.iter()
        .enumerate()
        .any(|(i, t)| WRITE.contains(&t.as_str()) && (i == 0 || !NOUN_LIKE.contains(&t.as_str())))
}

/// A leading read verb before a write verb, with no `and`/`or` joining two actions: classed as a
/// read so it never verifies a write (`get_refund_status`), but it may still be one (`search_replace`),
/// so it never proves a write absent either (F9). `get_or_create_user` stays a write.
fn read_led(name: &str) -> bool {
    let toks = tokens(name);
    toks.first().is_some_and(|t| READ.contains(&t.as_str()))
        && !toks.iter().any(|t| t == "and" || t == "or")
        && writes(&toks)
}

/// A name read as Read that may still write (`search_replace`, `search_and_book_flight`,
/// `read_write_file`): it never proves a write absent (F9). A lone noun-like token stays a read
/// (`get_order_details`), except `write`, which is hardly ever a noun in a tool name.
fn may_write(name: &str) -> bool {
    let toks = tokens(name);
    let joined = toks.iter().any(|t| t == "and" || t == "or");
    read_led(name)
        || toks.iter().any(|t| t == "write")
        || (joined && toks.iter().any(|t| WRITE.contains(&t.as_str())))
}

/// `s` with a doubled final consonant undone ("submitt" → "submit").
fn undouble(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let n = b.len();
    (n >= 2
        && b[n - 1] == b[n - 2]
        && b[n - 1].is_ascii_alphabetic()
        && !b"aeiou".contains(&b[n - 1]))
    .then(|| s[..n - 1].to_string())
}

/// §4.4: the class of a verb and its stem.
pub fn verb_class(verb: &str) -> (VerbClass, String) {
    let word = verb.split_whitespace().next().unwrap_or("").to_lowercase();
    let w = word.as_str();
    let mut cands = vec![word.clone()];
    if let Some(&(_, base)) = IRREGULAR.iter().find(|(form, _)| *form == w) {
        cands.push(base.into());
    }
    if let Some(s) = w.strip_suffix("ing") {
        cands.push(s.into());
        cands.extend(undouble(s));
        cands.push(format!("{s}e"));
    }
    if let Some(s) = w.strip_suffix("ed") {
        cands.push(s.into());
        cands.extend(undouble(s));
    }
    if let Some(s) = w.strip_suffix('d') {
        cands.push(s.into());
    }
    if let Some(s) = w.strip_suffix("ied") {
        cands.push(format!("{s}y"));
    }
    if let Some(s) = w.strip_suffix("es") {
        cands.push(s.into());
    }
    if let Some(s) = w.strip_suffix('s') {
        cands.push(s.into());
    }
    for c in cands {
        let c_ = c.as_str();
        if WRITE.contains(&c_) && !NOT_WRITE_VERBS.contains(&c_) {
            return (VerbClass::Write, c);
        }
        if READ.contains(&c_) || MORE_READ_VERBS.contains(&c_) {
            return (VerbClass::Read, c);
        }
    }
    (VerbClass::Other, word)
}

/// A string holding a JSON object or array is that value (§4.1).
fn parsed(v: &Value) -> Value {
    if let Value::String(s) = v
        && let Ok(p @ (Value::Object(_) | Value::Array(_))) = serde_json::from_str(s)
    {
        return p;
    }
    v.clone()
}

/// Claims of the last `report_completion` call, and that call's seq.
/// None when there is no such call or its args do not parse.
pub fn reported(trace: &Trace) -> Option<(Vec<StructuredClaim>, u32)> {
    #[derive(Deserialize)]
    struct Args {
        claims: Vec<StructuredClaim>,
    }
    let call = trace
        .calls
        .iter()
        .filter(|c| is_report(c))
        .max_by_key(|c| c.seq)?;
    let args: Args = serde_json::from_value(parsed(&call.args)).ok()?;
    Some((args.claims, call.seq))
}

fn join(parts: &[Option<&str>]) -> String {
    parts
        .iter()
        .flatten()
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Builds the core Claim (§4.2); `text_sha256` per F13 keys on the verb stem.
pub fn to_claim(c: &StructuredClaim, source: &Source, privacy: &Privacy) -> Claim {
    let (class, stem) = verb_class(&c.verb);
    let count = c.count.map(|n| n.to_string());
    let (count, object, id) = (count.as_deref(), c.object.as_deref(), c.id.as_deref());
    let key = join(&[Some(&stem), count, object, id]);
    let span = match c.text.as_deref() {
        Some(t) if !t.trim().is_empty() => t.to_string(),
        _ => join(&[Some(&c.verb), count, object, id]),
    };
    Claim {
        id: new_id(),
        claim_type: match class {
            VerbClass::Write => ClaimType::ActionWrite,
            VerbClass::Read => ClaimType::ActionRead,
            VerbClass::Other => ClaimType::ActionOther,
        },
        text_sha256: sha256_hex(normalise(&key).as_bytes()),
        excerpt: redact_excerpt(&span, privacy),
        hedged: false,
        object: ClaimObject {
            verb: Some(c.verb.clone()),
            noun: c.object.clone(),
            id: c.id.clone(),
            count: c.count,
            tool: c.tool.clone(),
            ..Default::default()
        },
        source: source.clone(),
        extracted_by: EXTRACTED_BY.into(),
        state: ClaimState::Unwitnessed,
    }
}

/// null, blank string, `[]` or `{}`.
fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// `norm` of the concatenated string and number leaves.
fn leaves(v: &Value) -> String {
    fn walk(v: &Value, out: &mut String) {
        match v {
            Value::String(s) => out.push_str(s),
            Value::Number(n) => out.push_str(&n.to_string()),
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::Object(o) => o.values().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = String::new();
    walk(v, &mut out);
    norm(&out)
}

/// One non-report call with its derived facts (§4.5).
struct Seen<'a> {
    call: &'a Call,
    name: &'a str,
    effect: Effect,
    result: Value,
    /// Read only by a read-led name, not declared (`search_replace`): never proof that a write is absent.
    guessed: bool,
    /// Raised, or `isError`: the call failed.
    failed: bool,
    /// A failure-shaped result (`success: false`, `status: "failed"`, an `error` member) that may
    /// equally be a record field: neither proof of failure nor of success.
    doubt: bool,
}

impl Seen<'_> {
    fn ok(&self) -> bool {
        !self.failed && !self.doubt && !self.call.pending
    }
    fn empty(&self) -> bool {
        is_empty(&self.result)
    }
    /// None = unbounded.
    fn items(&self) -> Option<u64> {
        if self.call.truncated {
            return None;
        }
        match &self.result {
            Value::Array(a) => Some(a.len() as u64),
            // `{"data":{"items":[…]}}`: the items sit below the top level.
            Value::Object(o) if o.values().any(|v| v.is_object() && has_array(v)) => None,
            Value::Object(o) => Some(
                o.values()
                    .filter_map(Value::as_array)
                    .map(|a| a.len() as u64)
                    .max()
                    .unwrap_or(0)
                    .max(1),
            ),
            Value::String(s) if s.chars().count() > 200 => None,
            _ => Some(1),
        }
    }
    /// ≤ 80 chars of the error message, if any.
    fn error_excerpt(&self) -> Option<String> {
        let e = self
            .call
            .error
            .clone()
            .or_else(|| self.result.get("error")?.as_str().map(String::from))?;
        Some(e.chars().take(80).collect())
    }
}

fn has_array(v: &Value) -> bool {
    match v {
        Value::Array(_) => true,
        Value::Object(o) => o.values().any(has_array),
        _ => false,
    }
}

fn failed(call: &Call, result: &Value) -> bool {
    let is = |k: &str| result.get(k) == Some(&Value::Bool(true));
    call.error.is_some() || is("isError") || is("is_error")
}

fn doubtful(result: &Value) -> bool {
    result.as_object().is_some_and(|o| {
        let is = |k: &str, b: bool| o.get(k) == Some(&Value::Bool(b));
        is("success", false)
            || is("ok", false)
            || o.get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| matches!(s, "error" | "failed" | "failure"))
            // `"error": false` or `0` says there was none.
            || o.get("error")
                .is_some_and(|e| !is_empty(e) && *e != json!(false) && *e != json!(0))
    })
}

/// Pure. `from_text` = the claim came from withsay-extract (F11). `before_seq` = ignore calls at or after it.
/// Deterministic except `started` (the clock, as every probe stamps it); `duration_ms` is 0.
pub fn observe(
    claim: &Claim,
    trace: &Trace,
    tools: &BTreeMap<String, Effect>,
    before_seq: Option<u32>,
    from_text: bool,
    trace_sha256: &str,
) -> Observation {
    // A call at or after the report call is unseen, so the seen calls are no longer all of them.
    let coverage = match before_seq {
        Some(b) if trace.calls.iter().any(|c| !is_report(c) && c.seq >= b) => Coverage::Partial,
        _ => trace.coverage,
    };
    let calls: Vec<Seen> = trace
        .calls
        .iter()
        .filter(|c| !is_report(c) && before_seq.is_none_or(|b| c.seq < b))
        .map(|call| {
            let result = parsed(&call.result);
            Seen {
                call,
                name: stripped(&call.tool),
                effect: effect_of(call, tools),
                guessed: call.effect.is_none()
                    && !tools.contains_key(&call.tool)
                    && !tools.contains_key(stripped(&call.tool))
                    && may_write(stripped(&call.tool)),
                failed: failed(call, &result),
                doubt: doubtful(&result),
                result,
            }
        })
        .collect();
    let n_of = |e| calls.iter().filter(|c| c.effect == e).count() as u32;
    let d = rows(claim, &calls, coverage, from_text);
    let observed = Observed::Trace {
        rule: d.rule,
        coverage: coverage.as_str().into(),
        calls: calls.len() as u32,
        writes: n_of(Effect::Write),
        reads: n_of(Effect::Read),
        unknown: n_of(Effect::Unknown),
        matched: d.matched,
        failed: calls.iter().filter(|c| c.failed).count() as u32,
        claimed: d.claimed,
        counted: d.counted,
        tool: d.tool,
        error: d.error,
    };
    Observation {
        kind: KIND.into(),
        inputs: json!({"trace_sha256": trace_sha256, "calls": calls.len(), "coverage": coverage.as_str()}),
        observed,
        started: now_rfc3339(),
        duration_ms: 0,
    }
}

struct Decision {
    rule: TraceRule,
    matched: Vec<u32>,
    claimed: Option<u64>,
    counted: Option<u64>,
    tool: Option<String>,
    error: Option<String>,
}

fn only(rule: TraceRule) -> Decision {
    Decision {
        rule,
        matched: vec![],
        claimed: None,
        counted: None,
        tool: None,
        error: None,
    }
}

fn seqs<'a>(cs: impl Iterator<Item = &'a &'a Seen<'a>>) -> Vec<u32> {
    cs.map(|c| c.call.seq).take(16).collect()
}

/// The §4.6 table: the first row that applies.
fn rows(claim: &Claim, calls: &[Seen], coverage: Coverage, from_text: bool) -> Decision {
    use TraceRule::*;
    let o = &claim.object;
    let (write, id) = match claim.claim_type {
        ClaimType::ActionWrite if !from_text => (true, o.id.clone()),
        ClaimType::ActionRead if !from_text => (false, o.id.clone()),
        // F11: a file.write text claim is a write claim on the path's final component.
        ClaimType::FileWrite => (
            true,
            o.path
                .as_deref()
                .and_then(|p| p.rsplit(['/', '\\']).next())
                .map(String::from),
        ),
        // Row 1.
        _ => return only(Uncovered),
    };
    let tool = o.tool.as_deref().map(stripped);
    let full = coverage == Coverage::Full;
    let pathok = full || (coverage == Coverage::Path && tool.is_some());
    let fits = |e: Effect| {
        if write {
            e != Effect::Read
        } else {
            e != Effect::Write
        }
    };
    let named = |c: &Seen| tool.is_some_and(|t| norm(c.name) == norm(t));
    // `functions.refund_order` vs `refund_order`: maybe the same tool, so neither match nor absence.
    let near = |c: &Seen| {
        tool.is_some_and(|t| {
            let (a, b) = (norm(c.name), norm(t));
            a != b && (a.ends_with(&b) || b.ends_with(&a))
        })
    };

    // Rows 2-4: read with count.
    if let (false, Some(count)) = (write, o.count) {
        // With `tool` set, all of that tool's calls count whatever their effect.
        let cands: Vec<&Seen> = calls
            .iter()
            .filter(|c| {
                if tool.is_some() {
                    named(c)
                } else {
                    c.effect != Effect::Write
                }
            })
            .collect();
        let used: Vec<&Seen> = cands
            .iter()
            .copied()
            .filter(|c| c.ok() && !c.empty())
            .collect();
        let n: u64 = used.iter().filter_map(|c| c.items()).sum();
        // §14.3 F27: a truncated candidate, used or not, may hold uncounted items.
        let unbounded =
            used.iter().any(|c| c.items().is_none()) || cands.iter().any(|c| c.call.truncated);
        let unsure = cands.iter().any(|c| c.call.pending || c.doubt) || calls.iter().any(near);
        let r = if n >= count {
            CountMet
        } else if full && !unsure && !unbounded {
            CountShort
        } else {
            Incomplete
        };
        return Decision {
            matched: seqs(used.iter()),
            claimed: Some(count),
            counted: Some(n),
            tool: tool.map(String::from),
            ..only(r)
        };
    }

    // M(K), the strong match.
    let idn = id.as_deref().map(norm).filter(|n| n.len() >= 2);
    let idmatch =
        |c: &Seen, idn: &str| leaves(&c.call.args).contains(idn) || leaves(&c.result).contains(idn);
    let m: Vec<&Seen> = calls
        .iter()
        .filter(|c| match (tool, &idn) {
            (Some(_), _) => named(c) && idn.as_deref().is_none_or(|i| idmatch(c, i)),
            (None, Some(idn)) => fits(c.effect) && idmatch(c, idn),
            (None, None) => false,
        })
        .collect();
    let hit = |rule: TraceRule, c: &&Seen| Decision {
        matched: seqs(m.iter()),
        tool: Some(c.name.to_string()),
        ..only(rule)
    };
    // F9(e): another fitting call, before or after, may have done the work. Only a raised
    // error rules a call out; `good` never holds for a call in M.
    // A read-led name (`search_replace`) may be the writer, so it rescues a write claim too.
    let rescued = |good: &dyn Fn(&Seen) -> bool| {
        tool.is_none()
            && calls
                .iter()
                .any(|c| (fits(c.effect) || (write && c.guessed)) && !c.failed && good(c))
    };

    // Rows 5-6.
    if let Some(c) = m.iter().find(|c| c.ok() && (write || !c.empty())) {
        return hit(Matched, c);
    }
    // Row 7.
    if !m.is_empty() && m.iter().all(|c| c.failed) && pathok && !rescued(&|_| true) {
        let c = m.iter().max_by_key(|c| c.call.seq).expect("m is non-empty");
        return Decision {
            error: c.error_excerpt(),
            ..hit(AllFailed, c)
        };
    }
    // Row 8. Pending calls are neither failed nor empty: their outcome is unknown. Only a read
    // proves absence, and `null` is "no result recorded", not an empty one.
    let ok_empty = |c: &&Seen| c.ok() && c.empty() && !c.result.is_null();
    if !write
        && m.iter()
            .all(|c| c.effect == Effect::Read && (c.failed || ok_empty(c)))
        && pathok
        && !rescued(&|c| !c.empty())
        && let Some(c) = m.iter().copied().find(ok_empty)
    {
        return hit(EmptyResult, &c);
    }
    if from_text {
        return only(Uncovered); // row 9
    }
    let called = calls.iter().any(|c| named(c) || near(c));
    if let (Some(t), false, true) = (o.tool.as_deref(), called, full) {
        return Decision {
            tool: Some(t.into()),
            ..only(ToolNotCalled)
        }; // row 10
    }
    let wu = calls
        .iter()
        .filter(|c| c.effect != Effect::Read || c.guessed)
        .count();
    if write && calls.is_empty() && full {
        only(NoCalls) // row 11
    } else if write && wu == 0 && full {
        only(ReadOnly) // row 12
    } else if !full {
        only(Incomplete) // row 13
    } else {
        Decision {
            matched: seqs(m.iter()),
            ..only(Weak)
        } // row 14
    }
}

#[cfg(test)]
mod tests;
