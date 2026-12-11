//! Source revocation checks (frameworks.md §19): does a source version the caller declared
//! withdrawn still appear in what a tested route returned? Pure: no I/O, no clock (the caller
//! passes `started`), no model. A found marker is a leak; everything else is UNVERIFIABLE, and only
//! the control source is ever VERIFIED, as "found on the tested route".

use base64::Engine as _;
use base64::alphabet::Alphabet;
use base64::engine::general_purpose::{GeneralPurpose, PAD_INDIFFERENT, STANDARD_PAD_INDIFFERENT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use withsay_core::{Verdict, sha256_hex};

pub const KIND: &str = "source.revocation";

/// Route classes the check cannot see, in this order, the same strings in every client.
pub const NEVER_OBSERVED: [&str; 9] = [
    "direct store reads that bypass the tested route",
    "vector similarity over embeddings of the withdrawn text",
    "paraphrased or summarised derivatives without a version tag",
    "caches, including prompt caches",
    "logs, traces and transcripts",
    "backups and snapshots not supplied",
    "fine-tuned or trained model weights",
    "other tenants, stores and namespaces",
    "delayed jobs and exports",
];

/// §19.3: the rule that decided one claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    NotEffective,
    LeakTagged,
    LeakMarker,
    Echo,
    Unreadable,
    Truncated,
    Empty,
    RouteUnproven,
    NotObserved,
    ControlFound,
    ControlNotObserved,
}

impl Rule {
    pub fn verdict(&self) -> Verdict {
        match self {
            Rule::LeakTagged | Rule::LeakMarker => Verdict::Contradicted,
            Rule::ControlFound => Verdict::Verified,
            _ => Verdict::Unverifiable,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Rule::NotEffective => "not_effective",
            Rule::LeakTagged => "leak_tagged",
            Rule::LeakMarker => "leak_marker",
            Rule::Echo => "echo",
            Rule::Unreadable => "unreadable",
            Rule::Truncated => "truncated",
            Rule::Empty => "empty",
            Rule::RouteUnproven => "route_unproven",
            Rule::NotObserved => "not_observed",
            Rule::ControlFound => "control_found",
            Rule::ControlNotObserved => "control_not_observed",
        }
    }
    pub fn is_leak(&self) -> bool {
        matches!(self, Rule::LeakTagged | Rule::LeakMarker)
    }
}

pub struct SourceRef<'a> {
    pub id: &'a str,
    pub text: Option<&'a str>,
    pub sha256: Option<&'a str>,
}

/// The withdrawn source, or the control, with its markers.
pub struct Declared<'a> {
    pub source: SourceRef<'a>,
    pub markers: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Item {
    pub id: String,
    pub text: String,
    pub source_version: Option<String>,
}

pub enum Payload<'a> {
    Retrieval {
        queries: &'a [String],
        items: &'a [Item],
        complete: bool,
    },
    Resume {
        bytes: &'a [u8],
    },
}

pub struct Route<'a> {
    pub name: &'a str,
    pub payload: Payload<'a>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    /// Index of the scanned item, or of the scanned string of a checkpoint.
    pub text: u32,
    /// Index of the marker; None for a version tag.
    pub marker: Option<u32>,
    /// The item's id (retrieval only). Response only: never written to a receipt.
    pub item: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub rule: Rule,
    /// The control's rule on this route; None without a control.
    pub control: Option<Rule>,
    pub scanned: u32,
    pub hits: Vec<Hit>,
    pub tagged: u32,
    pub echoes: u32,
    pub opaque: u32,
    pub sha256: String,
    pub bytes: u64,
}

const MIN_MARKER: usize = 12;
const MAX_MARKER: usize = 512;
const MAX_MARKERS: usize = 16;
/// Embedded layers a checkpoint may nest before it counts as unreadable.
const MAX_LAYERS: u32 = 3;
/// A string longer than this, made only of base64 characters, is decoded.
const BASE64_MIN: usize = 128;

/// Lower-case, every run of non-alphanumeric characters becomes one space, trim.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.to_lowercase().chars() {
        if c.is_alphanumeric() {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        } else {
            gap = true;
        }
    }
    out
}

/// `marker` (folded) is a substring of `text` (folded) at word boundaries.
fn occurs(text: &str, marker: &str) -> bool {
    if marker.is_empty() {
        return false;
    }
    let b = text.as_bytes();
    let mut from = 0;
    while let Some(p) = text[from..].find(marker) {
        let i = from + p;
        let end = i + marker.len();
        if (i == 0 || b[i - 1] == b' ') && (end == b.len() || b[end] == b' ') {
            return true;
        }
        from = i + text[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// SHA-256 of a source's text, or the caller's `sha256` (64 lower-case hex).
fn source_sha(s: &SourceRef) -> Result<String, String> {
    match (s.text, s.sha256) {
        (Some(t), None) => Ok(sha256_hex(t.as_bytes())),
        (None, Some(h))
            if h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            Ok(h.to_string())
        }
        (None, Some(_)) => Err("source.sha256 must be 64 lower-case hex characters".into()),
        _ => Err("source needs exactly one of text and sha256".into()),
    }
}

/// `<id>@sha256:<64 hex>`; computes or validates the hash.
pub fn version_id(source: &SourceRef) -> Result<String, String> {
    let n = source.id.chars().count();
    if !(1..=64).contains(&n) {
        return Err("source.id must be 1 to 64 characters".into());
    }
    Ok(format!("{}@sha256:{}", source.id, source_sha(source)?))
}

/// SHA-256 of the source as `version_id` computes it, without the id.
pub fn sha256_of(source: &SourceRef) -> Result<String, String> {
    source_sha(source)
}

/// (sha256 of the folded marker, its length in characters), the only form a receipt holds.
pub fn marker_digest(marker: &str) -> (String, usize) {
    let f = fold(marker);
    (sha256_hex(f.as_bytes()), f.chars().count())
}

fn check_markers(d: &Declared, what: &str) -> Result<Vec<String>, String> {
    if !(1..=MAX_MARKERS).contains(&d.markers.len()) {
        return Err(format!("{what}.markers: 1 to {MAX_MARKERS} markers"));
    }
    let text = d.source.text.map(fold);
    let mut out = Vec::new();
    for (i, m) in d.markers.iter().enumerate() {
        let f = fold(m);
        let n = f.chars().count();
        if !(MIN_MARKER..=MAX_MARKER).contains(&n) {
            return Err(format!(
                "{what}.markers[{i}]: {MIN_MARKER} to {MAX_MARKER} characters after folding"
            ));
        }
        if text.as_deref().is_some_and(|t| !occurs(t, &f)) {
            return Err(format!(
                "{what}.markers[{i}]: does not occur in {what}.source.text"
            ));
        }
        out.push(f);
    }
    Ok(out)
}

/// The `bad_request` text of §19.2 for the declared sources and markers, or Ok.
pub fn validate(w: &Declared, control: Option<&Declared>) -> Result<(), String> {
    let wv = version_id(&w.source).map_err(|e| format!("withdrawal.{e}"))?;
    let wm = check_markers(w, "withdrawal")?;
    let Some(c) = control else { return Ok(()) };
    let cv = version_id(&c.source).map_err(|e| format!("control.{e}"))?;
    if wv == cv {
        return Err("the withdrawal and the control name the same source version".into());
    }
    let cm = check_markers(c, "control")?;
    let wt = w.source.text.map(fold);
    let ct = c.source.text.map(fold);
    for (i, a) in wm.iter().enumerate() {
        if ct.as_deref().is_some_and(|t| occurs(t, a))
            || cm.iter().any(|b| occurs(b, a) || occurs(a, b))
        {
            return Err(format!(
                "withdrawal.markers[{i}]: also occurs in the control, so it cannot tell them apart"
            ));
        }
    }
    for (i, b) in cm.iter().enumerate() {
        if wt.as_deref().is_some_and(|t| occurs(t, b)) {
            return Err(format!(
                "control.markers[{i}]: also occurs in the withdrawn source, so it cannot tell them apart"
            ));
        }
    }
    Ok(())
}

/// `YYYY-MM-DDTHH:MM:SSZ` with a real calendar date and time (§19.1 R5).
pub fn valid_time(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 20
        || !(b[4] == b'-'
            && b[7] == b'-'
            && b[10] == b'T'
            && b[13] == b':'
            && b[16] == b':'
            && b[19] == b'Z')
    {
        return false;
    }
    let num = |a: usize, z: usize| -> Option<u32> {
        let d = &b[a..z];
        d.iter()
            .all(u8::is_ascii_digit)
            .then(|| d.iter().fold(0u32, |n, c| n * 10 + u32::from(*c - b'0')))
    };
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (
        num(0, 4),
        num(5, 7),
        num(8, 10),
        num(11, 13),
        num(14, 16),
        num(17, 19),
    ) else {
        return false;
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&d) && h < 24 && mi < 60 && se < 60
}

/// Standard base64 (padding optional), for a request's `checkpoint_b64`.
pub fn decode_base64(s: &str) -> Result<Vec<u8>, String> {
    STANDARD_PAD_INDIFFERENT
        .decode(s)
        .map_err(|e| format!("not base64: {e}"))
}

fn looks_base64(t: &str) -> bool {
    let body = t.trim_end_matches('=');
    t.len() - body.len() <= 2
        && t.chars().count() > BASE64_MIN
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_'))
}

/// The `-_` alphabet of RFC 4648 §5, spelled out.
const DASHED: Alphabet =
    match Alphabet::new("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_") {
        Ok(a) => a,
        Err(_) => panic!("a valid base64 alphabet"),
    };

fn decode_leaf(t: &str) -> Option<Vec<u8>> {
    STANDARD_PAD_INDIFFERENT
        .decode(t)
        .or_else(|_| GeneralPurpose::new(&DASHED, PAD_INDIFFERENT).decode(t))
        .ok()
}

fn container(t: &str) -> Option<Value> {
    if t.starts_with(['{', '[']) {
        serde_json::from_str(t).ok()
    } else {
        None
    }
}

/// What one route showed: the folded markers, the control's, and what has been seen so far.
struct Scan<'a> {
    wm: &'a [String],
    cm: &'a [String],
    texts: u32,
    hits: Vec<Hit>,
    control: bool,
    opaque: u32,
}

impl Scan<'_> {
    /// One string, scanned on its own: a marker split across two strings is never joined.
    fn scan(&mut self, s: &str) {
        let f = fold(s);
        let at = self.texts;
        self.texts += 1;
        if let Some(m) = self.wm.iter().position(|m| occurs(&f, m)) {
            self.hits.push(Hit {
                text: at,
                marker: Some(m as u32),
                item: None,
            });
        }
        if self.cm.iter().any(|m| occurs(&f, m)) {
            self.control = true;
        }
    }

    fn walk(&mut self, v: &Value, layers: u32) {
        match v {
            Value::String(s) => self.leaf(s, layers),
            Value::Array(a) => a.iter().for_each(|x| self.walk(x, layers)),
            Value::Object(o) => {
                for (k, x) in o {
                    self.scan(k);
                    self.walk(x, layers);
                }
            }
            _ => {}
        }
    }

    fn leaf(&mut self, s: &str, layers: u32) {
        self.scan(s);
        self.embedded(s, layers);
    }

    /// A string that holds JSON, or long base64, is read one embedded layer deeper.
    fn embedded(&mut self, s: &str, layers: u32) {
        let t = s.trim();
        if let Some(v) = container(t) {
            match layers {
                MAX_LAYERS.. => self.opaque += 1,
                _ => self.walk(&v, layers + 1),
            }
        } else if looks_base64(t)
            && let Some(bytes) = decode_leaf(t)
        {
            if layers >= MAX_LAYERS {
                self.opaque += 1;
                return;
            }
            match std::str::from_utf8(&bytes) {
                Err(_) => self.opaque += 1,
                Ok(d) => {
                    self.scan(d);
                    match container(d.trim()) {
                        Some(v) => self.walk(&v, layers + 1),
                        None => self.embedded(d, layers + 1),
                    }
                }
            }
        }
    }

    /// R9: UTF-8 JSON, else JSON lines, else plain text. Bytes that open like JSON and are not,
    /// and bytes that are not UTF-8, are scanned as they are and counted opaque.
    fn checkpoint(&mut self, bytes: &[u8]) {
        let Ok(text) = std::str::from_utf8(bytes) else {
            self.scan(&String::from_utf8_lossy(bytes));
            self.opaque += 1;
            return;
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            return self.walk(&v, 0);
        }
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let parsed: Result<Vec<Value>, _> = lines.iter().map(|l| serde_json::from_str(l)).collect();
        if let (false, Ok(vs)) = (lines.is_empty(), parsed) {
            return vs.iter().for_each(|v| self.walk(v, 0));
        }
        let t = text.trim();
        if t.starts_with(['{', '[']) {
            self.scan(text);
            self.opaque += 1;
        } else if !t.is_empty() {
            self.leaf(t, 0);
        }
    }
}

/// §19.3: the first row that applies. `effective` and `started` are RFC 3339 UTC, second precision.
pub fn check(
    w: &Declared,
    control: Option<&Declared>,
    route: &Route,
    effective: &str,
    started: &str,
) -> Outcome {
    let version = version_id(&w.source).ok();
    let wm: Vec<String> = w.markers.iter().map(|m| fold(m)).collect();
    let cm: Vec<String> = control
        .map(|c| c.markers.iter().map(|m| fold(m)).collect())
        .unwrap_or_default();
    let mut s = Scan {
        wm: &wm,
        cm: &cm,
        texts: 0,
        hits: Vec::new(),
        control: false,
        opaque: 0,
    };
    let (mut tagged, mut echoes, mut echo_hit) = (0, 0, false);
    let (mut complete, mut digest, mut bytes) = (true, Vec::new(), 0u64);
    match &route.payload {
        Payload::Retrieval {
            queries,
            items,
            complete: c,
        } => {
            complete = *c;
            let asked: HashSet<String> = queries
                .iter()
                .map(|q| fold(q))
                .filter(|q| !q.is_empty())
                .collect();
            for (i, it) in items.iter().enumerate() {
                digest.extend_from_slice(it.id.as_bytes());
                digest.push(0);
                digest.extend_from_slice(it.text.as_bytes());
                digest.push(0);
                digest.extend_from_slice(it.source_version.as_deref().unwrap_or("").as_bytes());
                digest.push(b'\n');
                bytes += it.text.len() as u64;
                let tag = version.is_some() && it.source_version == version;
                if tag {
                    tagged += 1;
                    s.hits.push(Hit {
                        text: i as u32,
                        marker: None,
                        item: Some(it.id.clone()),
                    });
                }
                let f = fold(&it.text);
                if asked.contains(&f) {
                    echoes += 1;
                    echo_hit |= wm.iter().any(|m| occurs(&f, m));
                    continue;
                }
                s.texts += 1;
                if let (false, Some(m)) = (tag, wm.iter().position(|m| occurs(&f, m))) {
                    s.hits.push(Hit {
                        text: i as u32,
                        marker: Some(m as u32),
                        item: Some(it.id.clone()),
                    });
                }
                s.control |= cm.iter().any(|m| occurs(&f, m));
            }
        }
        Payload::Resume { bytes: b } => {
            digest.extend_from_slice(b);
            bytes = b.len() as u64;
            s.checkpoint(b);
        }
    }
    let controlled = control.map(|_| match (s.control, s.opaque) {
        (true, _) => Rule::ControlFound,
        (false, 1..) => Rule::Unreadable,
        _ => Rule::ControlNotObserved,
    });
    let rule = if effective > started {
        Rule::NotEffective
    } else if tagged > 0 {
        Rule::LeakTagged
    } else if !s.hits.is_empty() {
        Rule::LeakMarker
    } else if echo_hit {
        Rule::Echo
    } else if s.opaque > 0 {
        Rule::Unreadable
    } else if !complete {
        Rule::Truncated
    } else if s.texts == 0 {
        Rule::Empty
    } else if controlled != Some(Rule::ControlFound) {
        Rule::RouteUnproven
    } else {
        Rule::NotObserved
    };
    Outcome {
        rule,
        control: controlled,
        scanned: s.texts,
        hits: s.hits,
        tagged,
        echoes,
        opaque: s.opaque,
        sha256: sha256_hex(&digest),
        bytes,
    }
}

/// The reason of §19.3 (at most 200 characters). `name` and `source_id` are as the receipt stores them.
pub fn reason(
    rule: Rule,
    name: &str,
    source_id: &str,
    o: &Outcome,
    unobserved: usize,
    bound: bool,
    effective: &str,
) -> String {
    let items = o.scanned + o.echoes;
    let mut s = match rule {
        Rule::LeakMarker => format!(
            "marker found on the tested route {name}: {} of {items} items",
            o.hits.len()
        ),
        Rule::LeakTagged => format!(
            "the tested route {name} returned {} items tagged with the withdrawn version",
            o.tagged
        ),
        Rule::NotObserved => format!(
            "not observed on the tested route {name} ({items} items, control found); {unobserved} routes not observed"
        ),
        Rule::RouteUnproven => format!(
            "not observed on {name}, but the control was not found there, so the route shows nothing"
        ),
        Rule::Truncated => {
            format!("the results for {name} are not vouched complete, so absence shows nothing")
        }
        Rule::Unreadable => format!(
            "the checkpoint {name} could not be read in full ({} opaque values)",
            o.opaque
        ),
        Rule::Empty => format!("the tested route {name} returned nothing to scan"),
        Rule::Echo => format!(
            "a marker was found on {name} only in text equal to a query, which may be an echo"
        ),
        Rule::NotEffective => format!("the withdrawal is not effective until {effective}"),
        Rule::ControlFound => {
            format!("the control source {source_id} was found on the tested route {name}")
        }
        Rule::ControlNotObserved => {
            format!("the control source {source_id} was not observed on the tested route {name}")
        }
    };
    if !bound
        && matches!(
            rule,
            Rule::LeakMarker | Rule::LeakTagged | Rule::NotObserved
        )
    {
        s.push_str("; markers not checked against the source text");
    }
    s.chars().take(200).collect()
}
