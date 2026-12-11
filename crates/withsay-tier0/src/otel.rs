//! OTel GenAI ingest (frameworks.md §14.2–§14.3): an OTLP/JSON `resourceSpans` document → §4.1 trace.

use serde_json::Value;

pub const SEMCONV: &str = "semantic-conventions-genai/v0.1.0";

#[derive(Debug, Clone, PartialEq)]
pub struct Converted {
    /// §4.1 trace; this is what gets hashed and parsed.
    pub trace: Value,
    /// The single `gen_ai.conversation.id` seen, if any.
    pub session: Option<String>,
    /// Lower-case hex traceId of the last kept call.
    pub trace_id: Option<String>,
    /// That trace's root span, when the document has it.
    pub root_span_id: Option<String>,
    /// Spans in the document.
    pub spans: u32,
    /// Sorted, deduplicated (§14.2 step 7).
    pub notes: Vec<&'static str>,
}

/// An object with a `resourceSpans` member.
pub fn is_otlp(trace: &Value) -> bool {
    trace.get("resourceSpans").is_some()
}

/// Pure, never panics.
pub fn to_trace(_otlp: &Value, _session: Option<&str>) -> Result<Converted, String> {
    Err("OTel ingest is not implemented yet".into())
}
