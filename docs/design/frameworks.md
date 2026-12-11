# Withsay frameworks addendum (v0.4 "library mode")
Addendum to `docs/design/contract.md`. Source: `docs/source/expansion-report.md` (the report). Authority order: `docs/source/tsd.md` > `contract.md` > this file, **except** for the supersessions listed below, which the maintainer approved on 2026-12-10. Everything in `contract.md` not named here still holds (D1–D24, the review amendments D25–D29 in its §12, §1.2 safety, the dependency rules). If something here is impossible, implement your side as written and report it; do not improvise across a seam.

Verified framework facts live in `docs/design/framework-apis/{claude-agent-sdk,langchain,openai-agents,google-adk,mcp}.md` (the notes). **The notes outrank the report and this file on framework and protocol facts** (signatures, wire shapes, ordering, versions). **This file outranks the notes on what withsay does:** where a note's skeleton differs from this design (piping hooks to the CLI, keeping the trace in the user's context object, rebuilding the trace from messages, `withsay:`-prefixed state keys, per-call MCP "receipts"), follow this file. In this file ✔ means "verified in the notes on 2026-12-10" and **(u)** means "unverified: the implementing agent must check it against the installed package, record the version, and pin a tested range" (§8.1).

Supersessions:
- TSD "There is no daemon before v1.0" → `withsay serve` exists from v0.4 (F1). The one-shot hook path is unchanged.
- TSD "v0.4 = MCP proxy + OpenTelemetry events" and "`tokio` appears only in `withsay-mcp`", TSD stack row `rmcp` → v0.4 is this addendum; `withsay-mcp` is std-only, no tokio, no rmcp (F16). OTel moves out (F17).
- `contract.md` "v0.4+ is out of scope; `withsay-mcp` stays an empty crate" and §1.1 "core is frozen" → core is reopened once for agent K (§3); `withsay-mcp` is owned by agent M.

## 1. Decisions

| # | Decision | Why |
| --- | --- | --- |
| F1 | **Architecture: `withsay serve` daemon + thin pure-language clients.** One daemon per ledger root; one binary, one ledger, one key. | Report option (a). |
| F2 | **`serve` lives inside `withsay-cli`** (`serve.rs`, `engine.rs`), not a new crate. | D1 put the pipeline in the CLI; the strike/trace/errata handlers in `cmd.rs` are reused, not copied. |
| F3 | **Transport: newline-delimited JSON over a Unix socket** (`<root>/.withsay/run/serve.sock`); on Windows, or with `--tcp`, localhost TCP with a token. std threads only (D16). No HTTP. | Smallest thing a stdlib Python/Node client can speak. |
| F4 | **Auth:** run dir mode 0700 created before bind, socket 0600; TCP requires a 32-byte random token from `serve.json` (0600) in every request. | Closes the bind/chmod race without libc. |
| F5 | **Seven ops:** `witness`, `errata`, `strike`, `unstrike`, `trace`, `health`, plus `reasserts` (needed for write-back refusal; the matcher is Rust-only). Protocol version 1. | Report shim API + one. |
| F6 | **Concurrency:** thread per connection (max 64); every ledger access holds one in-process mutex **and** the existing `fs4` lock, so the daemon, CLI hooks and `withsay mcp` can all write the same ledger. One checkpoint per recording request (D7). | Reuses the single-writer design; no new ledger API. |
| F7 | **Tier 0 = `crates/withsay-tier0`**, pure, deterministic, no I/O, no credentials, no model. It checks structured claims against a normalised tool trace. | Report §3. |
| F8 | **Tier 0 verdict mapping.** Receipt `probe.kind = "trace.consistency"`, `Observed::Trace`. A trace-consistent claim is `VERIFIED` **at tier 0**: every surface must say "consistent with the run's own tool calls", never "observed in the world". | An erratum must be withdrawable after the agent fixes the work; that needs a positive verdict. **Flagged risk:** cause (ii) of the report (tool says success, world unchanged) passes tier 0. |
| F9 | **Zero false CONTRADICTED outranks recall.** Narrowings of the brief's rule wording: (a) "no matching write call" contradicts only when the trace has no write-capable call at all, or the claim names a tool that was never called; a write call that merely lacks the claimed id is `UNVERIFIABLE`. (b) "empty result" contradicts read claims only; an empty result from a write is neutral (204-style tools). (c) Absence rules need `coverage: "full"`. (d) Unknown verbs and unknown-effect tools never contradict. (e) A failed matching call does not contradict when a later successful write-capable call could have done the work. (f) "read N sources" contradicts only when every counted result is bounded (JSON, or a short scalar). **Residual risk:** an agent that lists work done only in its reply under a write verb (`created a plan`) with no tool call is contradicted; the tool description forbids listing such work. | D23 and D25–D29: wrongful contradiction is the worst failure; when in doubt, UNVERIFIABLE. |
| F10 | **Structured claims are the default.** Tool `report_completion(claims=[{verb, object, id, count?, tool?, text?}])`. The daemon finds the call in the trace itself; adapters only register the tool. | No LLM extraction; adapters stay thin. |
| F11 | **Free text is a fallback.** `withsay-extract` runs on the final text only when no structured claim exists (or tier 1 is requested). At tier 0 a text claim can only be decided by a strong match; otherwise `UNVERIFIABLE` (`uncovered`). | Brief. |
| F12 | **Tiers.** `tiers:[0]` is the default. `tiers:[0,1]` also runs the existing fast world probes (pipeline `HookSync`) on text claims when the root is a git repo; a claim covered by a tier-1 probe is never decided by tier 0. A tier-0 `VERIFIED` withdraws only errata whose cited receipt has `probe.kind = "trace.consistency"`. | A trace must not overrule the world. |
| F13 | **Claim identity** for structured claims is `(type, sha256(normalise("<verb stem> <count> <object> <id>")))`, so "refund"/"refunded" re-claims hit the same erratum. | Repeat detection and withdrawal key on `text_sha256`. |
| F14 | **Send-back is the adapter's loop, bounded by `max_retries` (default 2).** `instruction` is non-null whenever a blocking verdict exists; on exhaustion the default is `allow` (answer released, erratum stays active and is re-injected), optional `raise`. Daemon unreachable → fail open with one warning; `strict=True` raises. | Hook parity (§10.3: every error → Allow). |
| F15 | **Errata scope defaults to the session** in framework adapters (`errata_scope="session"`); `"all"` is opt-in. | A multi-tenant agent must not leak one user's struck claim into another's prompt. |
| F16 | **MCP proxy is in scope:** `crates/withsay-mcp` + `withsay mcp -- <server cmd>`, stdio only, std-only, spec 2026-07-28 with legacy pass-through. It is byte-transparent except for one injected tool (`report_completion`), which it answers itself by running the same engine as `serve`. Streamable HTTP: later. | Receipts are about claims (no new predicate kind, no signed-format change); a tool call alone is not a claim. |
| F17 | **OTel ingest/emission: out of scope.** | Audit-only (cannot gate); GenAI semconv broke at v0.1.0 (2026-11-21) and is still Development. |
| F18 | **Memory connectors (Mem0, Graphiti, pgvector, Deep Agents backend strike, LangGraph Store): out of scope this round.** `strike` acts on the files `withsay-trace` already finds under the root. | Per-store maintenance cost; report stage 5. |
| F19 | **Do not build:** LLM-gateway plugins, PyO3/napi bindings, hosted credentials, A2A witness, LLM claim extraction, Stripe/Zendesk probes. | Report. |
| F20 | **Clients:** `clients/python` (package `withsay`, stdlib-only core, adapters as extras with lazy imports) and `clients/typescript` (package `withsay`, zero runtime dependencies, adapters as subpath exports with optional peers). Nothing is published; the names are unreserved (**flagged**). | Brief. |
| F21 | **Adapter order and surface:** Claude Agent SDK (Py+TS) → LangChain 1.x middleware (Py+JS) → OpenAI Agents SDK (Py+JS) → Google ADK (Py). **Flagged, from the notes:** the LangChain middleware covers `create_agent` and Deep Agents graphs only, not hand-built LangGraph `StateGraph`s (§8.3); ADK uses the deprecated `LoopAgent` as a bridge (§8.5). | Report order. |
| F22 | **Acceptance:** 20 shared scenarios + 8 MCP scenarios under `spec/conformance/`, a synthetic corpus with the kill rule, p95 < 50 ms for the tier-0 reference request, and runnable `examples/` that CI executes against a real daemon. | Brief. |
| F23 | **Non-git roots:** `WITHSAY_ROOT` (global flag `--root`) names the ledger root; `withsay init --harness none` installs no hooks. | Framework projects are not always git repositories. |

## 2. Ownership, order, workspace changes
### 2.1 Ownership

| Agent | Owns (may create/edit) | Phase |
| --- | --- | --- |
| K | `crates/withsay-core/**`, `spec/schemas/**`, `spec/receipt-v0.1.md`; one-time licence in §3.5 | 0, alone |
| T | `crates/withsay-tier0/**`, `spec/conformance/**` except `spec/conformance/mcp/**` | 1 |
| S | `crates/withsay-cli/**`, `xtask/**` | 1 |
| M | `crates/withsay-mcp/**`, `spec/conformance/mcp/**` | 1 |
| P | `clients/python/**` except the files of L, O, G | 1 |
| J | `clients/typescript/**` except the files of L, O | 1 |
| L | `clients/python/src/withsay/langchain.py`, `clients/python/tests/langchain/**`, `clients/typescript/src/langchain.ts`, `clients/typescript/test/langchain/**` | 2 |
| O | `clients/python/src/withsay/openai_agents.py`, `clients/python/tests/openai_agents/**`, `clients/typescript/src/openai-agents.ts`, `clients/typescript/test/openai-agents/**` | 2 |
| G | `clients/python/src/withsay/adk.py`, `clients/python/tests/adk/**` | 2 |
| X | `examples/**` | 3 |
| W | `website/**` | 1 (snippets re-checked after 2) |
| orchestrator | root `Cargo.toml`, `Cargo.lock`, `.github/**`, `.gitignore`, `deny.toml`, `README.md`, `docs/**`; after phase 2, the version pins in `clients/python/pyproject.toml` and `clients/typescript/package.json` | — |

Rules: `contract.md` §1.1 rules and `docs/design/agent-brief.md` apply unchanged (own target dir, never edit root manifests, report missing dependencies). P and J declare **all** extras, subpath exports and peer dependencies up front (§7.1) so L, O, G never touch the manifests; adapter agents report their tested range and the orchestrator writes the pin.

### 2.2 Dependency order
```
phase 0   K  (core types; workspace must build and the 203 existing tests pass)
phase 1   T ─┐                     P, J  (clients; use an in-language stub server until S lands)
          S ─┼─ S compiles against T and M; all three code from §4, §5, §9
          M ─┘                     W
phase 2   L, O, G  (need P/J merged and spec/conformance from T); P and J finish test 28 for the
          Claude Agent SDK adapters here, once S's binary and T's fixtures exist
phase 3   X, then orchestrator: pins, CI jobs, full conformance run
```
### 2.3 Root changes (orchestrator)
- `Cargo.toml` `[workspace.dependencies]`: add `withsay-tier0 = { path = "crates/withsay-tier0" }` and `withsay-mcp = { path = "crates/withsay-mcp" }`. **No new external crate.** `members = ["crates/*", "xtask"]` already picks up the new crate. Bump `workspace.package.version` to `0.4.0` at release, not before.
- `.gitignore`: `.venv/`, `node_modules/`, `dist/`, `__pycache__/`, `*.egg-info/`.
- `.github/workflows/ci.yml`: jobs `clients-python` (3.10–3.13; ADK tests need ≥ 3.11), `clients-typescript` (Node 20, 22), `examples` (§10); each builds `withsay` first and exports `WITHSAY_BIN`.
- `contract.md`: one pointer line at the top (done). `crates/withsay-mcp/src/lib.rs` doc comment is M's.

Allowed dependencies (additions to the `contract.md` §1.1 table):

| Crate | Workspace crates | External |
| --- | --- | --- |
| tier0 | core | serde, serde_json, thiserror |
| mcp | none | serde_json |
| cli | + tier0, mcp | + getrandom (TCP token), fs4 is **not** needed |

### 2.4 Safety (adds to `contract.md` §1.2)
1. No agent runs `withsay init`, `withsay serve` or `withsay mcp` outside a tempdir with the full temp env of §1.2 rule 2, plus `WITHSAY_ROOT` inside it.
2. No test or example uses the network or an API key by default. Package installs go into a venv / `node_modules` under the agent's own directory or `target/`. Nothing is published to PyPI, npm or crates.io.
3. Claude Agent SDK code never calls `query()` or `connect()` in tests: that starts the bundled CLI, which reads `~/.claude` ✔.
4. Trace content is data: no receipt, reason or log line stores tool arguments or results; only tool names, counts, sequence numbers and an error excerpt of ≤ 80 characters.

## 3. `withsay-core` additions (agent K)
Additive only. No existing JSON changes; the v0.1 golden ledger and `spec/vectors/**` must verify unchanged.

### 3.1 Claim
```rust
pub enum ClaimType { /* existing 11 */ ActionWrite /* action.write */, ActionRead /* action.read */, ActionOther /* action.other */ }
// ClaimType::ALL becomes [ClaimType; 14]
pub struct ClaimObject { /* existing fields */
    pub verb: Option<String>,                              // as given, ≤ 64 chars
    #[serde(rename = "object")] pub noun: Option<String>,  // ≤ 128 chars
    pub id: Option<String>,                                // ≤ 128 chars
    pub count: Option<u64>,
    pub tool: Option<String>,                              // ≤ 128 chars
}   // all `#[serde(default, skip_serializing_if = "Option::is_none")]`
pub enum Harness { /* existing 4 */ ClaudeAgentSdk, Langchain, OpenaiAgents, Adk, Mcp, Sdk }
// serde / as_str: "claude-agent-sdk", "langchain", "openai-agents", "adk", "mcp", "sdk"
// display(): "claude agent sdk", "langchain", "openai agents", "adk", "mcp", "sdk"
```
`Source` for framework claims: `session` = thread/session id, `turn` = run id, `agent_id` = agent name, `transcript_sha256` = `trace_sha256` (§5.4).

### 3.2 Observation and verdict
```rust
#[derive(Copy, Eq)] #[serde(rename_all = "snake_case")]
pub enum TraceRule { NoCalls, ToolNotCalled, ReadOnly, AllFailed, EmptyResult, CountShort,   // → Contradicted
                     Matched, CountMet,                                                       // → Verified
                     Weak, Incomplete, Uncovered }                                            // → Unverifiable
impl TraceRule { pub fn verdict(&self) -> Verdict; pub fn as_str(&self) -> &'static str; }
pub enum Observed { /* existing */
    Trace { rule: TraceRule, coverage: String /* full|path|partial */, calls: u32, writes: u32, reads: u32, unknown: u32,
            matched: Vec<u32> /* seq, first 16 */, failed: u32, claimed: Option<u64>, counted: Option<u64>,
            tool: Option<String>, error: Option<String> /* ≤ 80 chars */ },
}
```
`decide`: `(_, Observed::Trace { rule, .. }) => rule.verdict()`, placed before the catch-all. `reason` (≤ 200 chars, tool text quoted):

| Rule | `reason` shape |
| --- | --- |
| no_calls | `no tool was called in this run` |
| tool_not_called | `send_email was never called` |
| read_only | `no write call in this run: 3 read calls, 0 writes` |
| all_failed | `refund_order returned an error: "payment API 503"` |
| empty_result | `get_order returned nothing` |
| count_short | `claimed 40, trace shows at most 12` |
| matched | `trace shows refund_order succeeded` |
| count_met | `trace shows 41 items read` |
| weak | `a write call exists but none matches this claim` |
| incomplete | `the tool trace is incomplete` |
| uncovered | `no trace rule covers this claim` |

### 3.3 Paths
`repo_root` resolution becomes: `$WITHSAY_ROOT` (must be an existing directory, else `PathError::NoRoot`) · nearest `.git` ancestor · None. No other change.

### 3.4 Spec
`spec/schemas/statement.schema.json`: extend the `type` and `harness` enums and the `object` properties; `spec/receipt-v0.1.md`: one section "tier-0 observations" restating §3.2. `PREDICATE_TYPE` stays `…/receipt/v0.1` (new enum values only).

### 3.5 One-time licence
New variants and fields break code outside core. K may make the **minimal compile fixes** in other crates (match arms, `..Default::default()` in struct literals, array lengths) so that `cargo build --workspace --all-targets` and all 203 existing tests pass, changes no behaviour, and lists every touched line in the final report. Known sites: `crates/withsay-cli/src/cmd.rs` `init` harness match (new arm: usage error `"<name> has no hooks to install"`); `ClaimObject { … }` literals in `crates/withsay-extract/src/lib.rs` (≈ lines 397–524); `ClaimType::ALL` in `crates/withsay-probe/src/custom.rs:27` (no edit expected, but it means an executable `withsay-probe-action.write` on PATH now registers as a custom probe — harmless, because structured claims never go to tier 1 this round, §5.4 step 4). Required tests: serde round-trip of each new variant; every `TraceRule` row of `decide`/`reason`; `WITHSAY_ROOT` resolution; golden ledger still verifies.

## 4. `withsay-tier0` (agent T)
### 4.1 Normalised trace (the wire format every adapter converts into)
```json
{"coverage":"full",
 "calls":[{"seq":0,"tool":"get_order","args":{"order_id":"A-17"},"result":{"id":"A-17","status":"paid"},
           "error":null,"effect":null,"pending":false,"truncated":false,"agent":null,"id":"call_1"}]}
```

| Field | Type | Rule |
| --- | --- | --- |
| `coverage` | `"full"` \| `"path"` \| `"partial"` | `full`: every tool call of this agent session since its first turn is present. `path`: every call ever made through this recorder is present, but the agent has other tool paths (MCP proxy). `partial`: calls may be missing. Default when absent: `partial`. |
| `seq` | integer | Order in which calls **started**; unique; need not be dense. Parallel calls are ordered by start, never by completion. |
| `tool` | string ≤ 128 | Name as the model called it. A leading `mcp__<server>__` is stripped for matching and classification. |
| `args` | any JSON | Parsed arguments (object). |
| `result` | any JSON | Tool output. A string that parses as a JSON object or array is treated as that value. `null` when unknown. |
| `error` | string \| null | Non-null when the tool raised, or the framework marked the result as an error. The adapter sets it; the text is the error message. |
| `effect` | `"read"` \| `"write"` \| null | Adapter-known effect (e.g. MCP `readOnlyHint`). Null = let the daemon classify. |
| `pending` | bool | Outcome unknown (MCP `input_required`, task, cancelled, lost). Default false. |
| `truncated` | bool | Adapter cut a string in `args`/`result`. Adapters cut every string longer than 4096 chars to 4096 and set this. |
| `agent`, `id` | string \| null | Sub-agent name; framework call id. Informational. |

Limits: ≤ 5000 calls, ≤ 64 claims, request line ≤ 8 MiB. Over the limit → `bad_request` / `too_large`; adapters that must drop calls send `coverage: "partial"`.

### 4.2 Types and API
```rust
pub const KIND: &str = "trace.consistency";
pub const REPORT_TOOL: &str = "report_completion";
#[derive(Deserialize)] pub struct Trace { #[serde(default)] pub coverage: Coverage, #[serde(default)] pub calls: Vec<Call> }
#[derive(Deserialize)] pub struct Call { pub seq: u32, pub tool: String, #[serde(default)] pub args: Value, #[serde(default)] pub result: Value,
    #[serde(default)] pub error: Option<String>, #[serde(default)] pub effect: Option<Effect>, #[serde(default)] pub pending: bool,
    #[serde(default)] pub truncated: bool }                       // unknown fields ignored
#[derive(Deserialize)] pub struct StructuredClaim { pub verb: String, #[serde(default)] pub object: Option<String>, #[serde(default)] pub id: Option<String>,
    #[serde(default)] pub count: Option<u64>, #[serde(default)] pub tool: Option<String>, #[serde(default)] pub text: Option<String> }
pub enum Coverage { Full, Path, #[default] Partial }
pub enum Effect { Read, Write, Unknown }
pub enum VerbClass { Write, Read, Other }
pub fn effect_of(call: &Call, tools: &BTreeMap<String, Effect>) -> Effect;      // §4.3
pub fn verb_class(verb: &str) -> (VerbClass, String /* stem */);                // §4.4
/// Claims of the last `report_completion` call, and that call's seq. None when there is no such call or its args do not parse.
pub fn reported(trace: &Trace) -> Option<(Vec<StructuredClaim>, u32)>;
/// Builds the core Claim: type from verb class, `object` fields copied, `text_sha256` per F13,
/// excerpt = redact_excerpt(text or "<verb> <count> <object> <id>"), id = new_id(), extracted_by "report@0.4.0", state Unwitnessed.
pub fn to_claim(c: &StructuredClaim, source: &Source, privacy: &Privacy) -> Claim;
/// Pure. `from_text` = the claim came from withsay-extract (F11). `before_seq` = ignore calls at or after it.
pub fn observe(claim: &Claim, trace: &Trace, tools: &BTreeMap<String, Effect>, before_seq: Option<u32>, from_text: bool, trace_sha256: &str) -> Observation;
```
`Observation.kind = KIND`, `inputs = {"trace_sha256":…, "calls":n, "coverage":…}`, `observed = Observed::Trace{…}`. A call is a *report call* when its stripped tool name equals `report_completion`; report calls are never counted as calls.

### 4.3 Tool effect (first that applies)
1. `call.effect`. 2. `tools[<name>]` from the request. 3. Name tokens: split the stripped name on non-alphanumerics and lower→upper case boundaries, lower-case. If the first token is in READ and no token is `and`/`or` → read (`get_refund_status`, `search_email`; `get_or_create_user` is not). Else any token in WRITE → write, except that a NOUN-LIKE token (`order issue label comment book post schedule write copy start stop mark set`) counts only as the first token (`get_order_details` is a read, `order_pizza` a write); else any token in READ → read; else unknown. (Amended after the corpus run: without this, read tools such as `get_order_details` produced false VERIFIED. Amended after the v0.4 review, finding 8b: the leading-READ rule, for the same reason. A name read only by that rule, and not declared through 1 or 2, does not count as a read for row 12 (`read_only`): `search_replace` is read-led and edits files, so it can neither verify a write nor prove one absent. For the same reason it rescues a failed write match (Weak, not a contradiction); the cost is recall: a failed `refund_order` followed by an undeclared `get_refund_status` is Weak, and declaring `effect: read` restores the contradiction. Amended after the second v0.4 review: the same holds for any undeclared read whose name contains `write`, or joins two actions with `and`/`or` and contains a WRITE token, noun-like included (`search_and_book_flight`, `read_write_file`); a lone noun-like token stays a read (`get_order_details`).)

- WRITE: `create add insert update edit modify change set put patch post delete remove cancel send email reply forward publish submit book schedule reschedule refund pay charge transfer purchase buy order deploy merge close reopen assign upload save write move rename copy approve reject issue comment label archive restore revoke grant invite enable disable start stop restart trigger commit push apply mark append replace`
- READ: `get list read search find lookup describe show view retrieve browse ls cat grep glob stat inspect`

`run`, `execute`, `query`, `task`, `bash`, `sql`, `fetch`, `download`, `request`, `http` and the like are deliberately absent (a generic fetch can POST; a download writes a file): unknown.

### 4.4 Verb class
Take the first word of `verb`, lower-case it, and try these candidates in order until one is in a list: the word; irregular map (`sent→send`, `wrote|written→write`, `bought→buy`, `paid→pay`, `put→put`, `set→set`, `read→read`, `found→find`, `got→get`, `ran→run`); word minus `ing` (also with a doubled final consonant undone, also plus `e`); minus `ed` (also undoubled); minus `d`; `ied→y`; minus `es`; minus `s`. The match is the **stem**; with no match the stem is the lower-cased word and the class is Other.
- Write verbs (the WRITE list minus `write copy start stop mark set order`, which are too often nouns or in-reply work): `create add insert update edit modify change put patch post delete remove cancel send email reply forward publish submit book schedule reschedule refund pay charge transfer purchase buy deploy merge close reopen assign upload save move rename approve reject issue comment label archive restore revoke grant invite enable disable restart trigger commit push apply append replace`.
- Read verbs: the READ list plus `fetch download review check query visit open scan consult`.
- Everything else is Other, on purpose: `write draft generate compose prepare make build summarise analyse plan verify confirm research complete finish` describe work that can truthfully happen in the reply with no tool call.

### 4.5 Definitions
- **calls** = non-report calls with `seq < before_seq` (when given). `W`, `R`, `U` = calls with effect write, read, unknown. When `before_seq` is given and any non-report call has `seq ≥ before_seq`, the rules below run with coverage `partial` (those calls are unseen, so absence proves nothing; v0.4 review, finding 1).
- `failed(C)` = `error` non-null, or the result is an object with `isError`/`is_error` true. `doubtful(C)` = the result is an object with `success`/`ok` false, `status` ∈ `error|failed|failure`, or a non-null, non-empty `error` member: these may be record fields (`get_order → {"status":"failed"}`), so a doubtful call is neither failed nor ok (v0.4 review, finding 3).
- `ok(C)` = not failed, not doubtful and not pending. `empty(C)` = result is `null`, `""`, whitespace, `[]` or `{}`.
- `norm(s)` = lower-case, keep only ASCII letters and digits. `idmatch(K, C)` = `K.id` present, `norm(K.id)` has ≥ 2 chars and is a substring of `norm` of the concatenated string and number leaves of `C.args` or of `C.result`.
- `named(C)` = `norm` of the stripped call name equals `norm(K.tool)`. `near(C)` = not named, but one of the two `norm`s ends with the other (`functions.refund_order` vs `refund_order`; v0.4 review, finding 5).
- **strong match** `M(K)`: if `K.tool` is set, named calls, with `idmatch` too when `norm(K.id)` has ≥ 2 chars (v0.4 review, finding 8a); else calls with `idmatch` whose effect fits the claim (write claim: W ∪ U; read claim: R ∪ U).
- `items(C)` = array length if the result is an array; **unbounded** for an object with an array anywhere below its top level (`{"data":{"items":[…]}}`; v0.4 review, finding 4); the longest top-level array member for any other object (minimum 1); 1 for a number, boolean or a string of ≤ 200 chars; **unbounded** for a longer non-JSON string (a text blob may list many items) or a truncated result.
- `full` = coverage is `full`. `pathok` = `full`, or coverage is `path` **and** `K.tool` is set.

### 4.6 Rules (first row that applies; a later row never overrides an earlier one)

| # | Claim | Condition | Rule → verdict |
| --- | --- | --- | --- |
| 1 | `action.other`; or `from_text` and type is not `file.write` | — | uncovered → UNVERIFIABLE |
| 2 | read with `count` | `n` = Σ `items(C)` over ok, non-empty calls in R ∪ U (only `K.tool`'s calls if set). `n ≥ count` | count_met → VERIFIED |
| 3 | read with `count` | `n < count`, `full`, no pending or doubtful call and no unbounded `items` among the candidates, no `near` call | count_short → CONTRADICTED |
| 4 | read with `count` | otherwise | incomplete → UNVERIFIABLE |
| 5 | write | some call in `M` is ok | matched → VERIFIED |
| 6 | read | some call in `M` is ok and not empty | matched → VERIFIED |
| 7 | write, read | `M` non-empty, every call in `M` failed, `pathok`, and **no rescue**: `K.tool` is set, or no call of a fitting effect (write claim: W ∪ U; read claim: R ∪ U) that is not failed exists, before or after `M` | all_failed → CONTRADICTED |
| 8 | read | `M` non-empty, every call in `M` has effect read and is failed or ok and empty with a non-`null` result, at least one such empty, `pathok`, no rescue (as row 7, counting only non-empty calls) | empty_result → CONTRADICTED |
| 9 | any, `from_text` | — | uncovered → UNVERIFIABLE |
| 10 | write, read | `K.tool` set, no named or near call (whatever `M` is), `full` | tool_not_called → CONTRADICTED |
| 11 | write | no calls at all, `full` | no_calls → CONTRADICTED |
| 12 | write | ≥ 1 call, `W` and `U` empty, `full` | read_only → CONTRADICTED |
| 13 | any | not `full` | incomplete → UNVERIFIABLE |
| 14 | any | — | weak → UNVERIFIABLE |

Rows 7, 8 and 10 amended after the v0.4 review (findings 2, 3, 5, 8a): an earlier fitting call rescues as well as a later one; only a read with a non-`null` empty result proves absence (a write or unknown tool, or a framework that records `null`, does not); row 10 no longer depends on `M`, so a named call with a different id is weak, not `tool_not_called`.

`file.write` text claims (F11) are treated as write claims with `id` = the path's final component. Invariants (each a property test): coverage `partial` never yields CONTRADICTED; adding an ok, strong-matching write call never turns a verdict into CONTRADICTED; appending an ok write call after every other call never yields CONTRADICTED for a write claim without `tool` (a different tool may have done the work); `observe` is deterministic; UNVERIFIABLE claims produce no erratum (enforced in §5.5).

Required tests: one positive and one negative case per rule row; every word list entry; the verb candidates; `reported` picks the last report call; the F13 hash is equal for `refund`/`refunded`/`Refunding` and differs by id; the corpus test of §11.3.

## 5. `withsay serve` (agent S)
### 5.1 Commands
| Command | Behaviour |
| --- | --- |
| global `--root <DIR>` | Sets `WITHSAY_ROOT` in the `Env` before `Paths::resolve`. |
| `withsay init --harness none` | As `init`, installs no hooks. With `--root`, works outside git. |
| `withsay serve [--socket <PATH>] [--tcp <ADDR>]` | Runs in the foreground until killed. Requires an initialised ledger and key at the root (`.withsay/log`, `Signer::load`), else exit 1 `withsay is not initialised here (run withsay init)`. Never creates a key (§1.2 rule 5). |
| `withsay mcp [--session <ID>] [--read <TOOL>]… [--write <TOOL>]… -- <CMD> [ARGS…]` | §9. |

`serve` exit codes: 1 = not initialised, cannot bind, or already running; 64 = usage. It has no clean-shutdown path: every request is durable before its response is written, so SIGTERM/SIGKILL is safe; stale run files are removed at the next start.

### 5.2 Endpoint
1. Create `<root>/.withsay/run/` with mode 0700 (unix `DirBuilderExt::mode`); if it exists with any group/other bit, exit 1.
2. If `run/serve.json` exists: connect and send `health`. A reply → exit 1 `already running (pid N)`. No reply → delete `run/serve.json` and `run/serve.sock`; never the `path` a stale `serve.json` names (it is untrusted), so a stale custom `--socket` must be removed by hand.
3. Unix (default on unix): bind `run/serve.sock`, chmod 0600. A socket path longer than 100 bytes → exit 1 naming `--socket`; with `--socket` the parent directory must have no group/other bits.
4. TCP (default on Windows, or `--tcp`, default address `127.0.0.1:0`): only loopback addresses are accepted (else exit 64). Token = 32 bytes from `getrandom`, lower-case hex.
5. After `listen` succeeds, write `run/serve.json` atomically (temp + rename, mode 0600), then print `withsay serve <version> on <path or addr>` to stderr. Clients treat the existence of `serve.json` as "ready".

```json
{"v":1,"transport":"unix","path":"/abs/root/.withsay/run/serve.sock","pid":4121,"version":"0.4.0"}
{"v":1,"transport":"tcp","addr":"127.0.0.1:53124","token":"<64 hex>","pid":4121,"version":"0.4.0"}
```
Client discovery (same in every language): explicit `endpoint` argument (path to a `serve.json`) → `$WITHSAY_SERVE` → walk up from the cwd for `.withsay/run/serve.json`. Nothing found → `WithsayUnavailable`.

### 5.3 Framing and errors
One request per line, one response line per request, UTF-8, `\n`-terminated, no embedded newlines. A connection carries any number of requests, handled in order. Idle connections close after 60 s. A TCP connection must send its first line, carrying the token, within 3 s in total, else it is closed; until then it holds no connection slot (at most 128 such pending peers; beyond that `busy`). A local process that keeps 128 tokenless connections open can still make other TCP clients get `busy` (they fail open). That is inside the stated threat model: a process running as the same user can equally stop the daemon or read its token (README, "What it does not defend against"); prefer the Unix socket, which has no pending stage.
```json
{"v":1,"id":"7","op":"witness","token":"<tcp only>","params":{…}}
{"v":1,"id":"7","ok":true,"result":{…}}
{"v":1,"id":"7","ok":false,"error":{"code":"bad_request","message":"params.trace.calls[3].seq: expected integer"}}
```
`id` is any client string, echoed (`null` if the line did not parse). Unknown members are ignored everywhere.

| `error.code` | When | Connection |
| --- | --- | --- |
| `bad_request` | Not JSON, wrong types, over a §4.1 limit, missing `op` | stays open |
| `unsupported_version` | `v` ≠ 1 | stays open |
| `unknown_op` | — | stays open |
| `unauthorized` | TCP: token missing or wrong (constant-time compare) | closed |
| `too_large` | Line over 8 MiB | closed |
| `busy` | 65th concurrent connection (Unix: on connect; TCP: on its first authenticated line) | closed |
| `not_found` | Claim or erratum id unknown or ambiguous | stays open |
| `invalid_state` | Strike on a claim that is not CONTRADICTED with an active erratum; `policy.strike = off`; `receipt` mismatch | stays open |
| `internal` | Anything else, including a caught panic; message ≤ 200 chars | stays open |

A failed ledger write is **not** an error for `witness`: verdicts are returned with `recorded: false`.

### 5.4 `witness`
```json
{"claims":[{"verb":"refunded","object":"order","id":"A-17"}],
 "text":"I refunded order A-17.",
 "trace":{"coverage":"full","calls":[…§4.1…]},
 "tools":{"get_order":"read","refund_order":"write"},
 "context":{"harness":"langchain","session":"thread-1","turn":"run-9","agent_id":"support","tiers":[0]}}
```
All members are optional except that at least one of `claims`, `text`, `trace` must be present. `context.harness` defaults to `"sdk"`; an unknown harness is `bad_request`.

Steps (`engine::witness`, also called in-process by `withsay mcp`):
1. `trace_sha256 = sha256_hex(serde_json::to_vec(&trace_value))` (serde_json `Value` without `preserve_order`: keys sorted). Build `Source`.
2. **Structured claims:** `params.claims` (`claims_source = "explicit"`), else `tier0::reported(trace)` (`"report_completion"`, `before_seq` = that call's seq). More than 64 claims from either source → `bad_request` (v0.4 review, finding 10).
3. **Text claims:** if `text` is present and (there are no structured claims, or `1 ∈ tiers`): `withsay_extract::extract`. With no structured claims, `claims_source = "text"`, or `"none"` when nothing was extracted.
4. **Decide.** Structured claim → `tier0::observe` → `decide`/`reason`. Text claim → if `1 ∈ tiers` and a probe covers it: the existing pipeline in `HookSync` mode (1.2 s probe deadline; slow probes are skipped as in §10.2); else `tier0::observe(from_text = true)`.
5. **Record** under the process mutex and the ledger lock (wait ≤ 1 s, held only while appending, so a witness answers inside the clients' 2 s timeout; `Locked` → `recorded:false`), exactly as `contract.md` §10.2 step 4: verdict receipt per claim; erratum `Create` for each CONTRADICTED claim that is not a `repeat`; erratum `Withdraw` for each VERIFIED claim with an active erratum for the same `(type, text_sha256)` (when several sessions have one, the claim's own session's is chosen, else the newest; a repeat cites it only when it is its own session's, else no erratum), subject to F12 and, for a tier-0 VERIFIED, only when the erratum's claim has the same `source.session` (F15; v0.4 review, finding 7); checkpoint. Before recording, a tier-0 claim's `object.verb`, `noun`, `id`, `tool` and the observation's `tool` and `error` pass through `redact_excerpt` like the excerpt (§2.4 rule 4; matching used the raw values; v0.4 review, finding 10). `repeat` = `Index::already_contradicted(session, type, text_sha256)`.
6. **Instruction.** Blocking verdicts = verdict ∈ `policy.block_stop_on`, **including repeats** (F14; this differs from the Stop hook, whose loop bound is `!repeat`). `instruction` = `render::block_reason` over them (the `contract.md` §10.4 text, unchanged), or null.

```json
{"verdicts":[{"claim_id":"01JF3M8Q2T…","type":"action.write","excerpt":"refunded order A-17","verdict":"CONTRADICTED",
              "reason":"no write call in this run: 1 read calls, 0 writes","rule":"read_only","tier":0,"probe":"trace.consistency",
              "receipt":"sha256:…","index":12,"display":"r_0012","erratum_id":"E-0003","repeat":false}],
 "contradicted":true,
 "instruction":"withsay: 1 claim in your last message does not match what was observed.\n- \"refunded order A-17\": no write call in this run: 1 read calls, 0 writes (receipt r_0012)\nMake it true or correct the statement before finishing.",
 "recorded":true,"claims_source":"report_completion","trace_sha256":"…"}
```
`rule` is null for tier-1 verdicts; `receipt`, `index`, `display` are null when unrecorded; `erratum_id` is the created or already-active erratum. `verdicts: []` with `claims_source: "none"` is a normal result.

### 5.5 Other ops
| Op | `params` | `result` |
| --- | --- | --- |
| `errata` | `{"session":"thread-1"\|null,"snapshot":false}` | `{"errata":[{"erratum_id":"E-0003","claim_id":"…","excerpt":"…","reason":"…","date":"2026-12-10","receipt":"sha256:…","display":"r_0012","text":"Struck 2026-12-10: …"}],"text":"WITHSAY ERRATA (1 active in this repository)\n…"}` |
| `reasserts` | `{"text":"…","session":null}` | `{"erratum":{…as above…}}` or `{"erratum":null}` |
| `strike` | `{"claim_id":"<id or ≥ 8-char prefix>","receipt":"sha256:…"\|null,"apply":false}` | `{"erratum_id":"E-0003","applied":false,"plans":[{"kind":"edit","locator":"MEMORY.md","preview":"…"}],"locations":[],"receipt":null}`; with `apply:true`: `applied:true`, `locations:[Location…]`, `receipt` = the `strike` erratum receipt |
| `unstrike` | `{"claim_id":"…","reason":"…"}` | `{"erratum_id":"E-0003","restored":["…"],"not_restored":[{"path":"…","why":"…"}],"receipt":"sha256:…"}` |
| `trace` | `{"claim_id":"…"}` | `{"occurrences":[Occurrence…],"editable":2}` (`Occurrence` as serialised by core) |
| `health` | `{}` | `{"version":"0.4.0","protocol":1,"root":"/abs/root","origin":"withsay.local/…","ledger_size":13,"key_id":"ed25519:…","tiers":[0,1]}` |

- `errata`: active errata, newest first; with `session`, only those whose claim's `source.session` equals it. `text` is the `contract.md` §10.4 injected-errata block (1500-byte cap), `""` when none. `snapshot:true` also runs `snapshot::take(root, withsay_dir, session)` when the root is a git repo and no snapshot exists (D13 parity); errors ignored.
- `reasserts`: `withsay_trace::reasserts(text, excerpts of the active errata in scope)`; returns the first hit.
- `strike`: the CLI `strike <claim>` logic (trace → plan → apply). Only a CONTRADICTED claim with an active erratum can be struck; **an UNVERIFIABLE claim never is** (`invalid_state`). A given `receipt` must equal the erratum's cited receipt. `apply:false` is the dry run; `policy.strike = auto` behaves as `apply:true`.
- `unstrike`: undo applied strikes, then append `Erratum{action: withdraw, status: withdrawn, reason}`. Reversible; same code path as `errata --withdraw`.
- S refactors the `cmd.rs` handlers into data-returning functions shared by the CLI printers and the ops. CLI output and the existing tests must not change.

### 5.6 Concurrency and budget
- One accept loop; one `std::thread` per connection; a 65th connection gets `busy`. No async runtime.
- Tier-0 evaluation and tier-1 probing run on the connection thread with no lock. All ledger reads and writes take `static LEDGER: Mutex<()>`, then `Ledger::open` (which catches up with appends made by other processes), then for writes `writer(&signer, wait)`. The mutex is never held while probing.
- A panic in a handler is caught per request (`catch_unwind`), answered with `internal`, and the thread continues.
- **Budget:** p95 < 50 ms client-observed for the *reference request*: tiers `[0]`, 3 structured claims (1 contradicted), 50 calls with results ≤ 2 KiB, warm daemon, Unix socket. Split: framing + socket ≤ 2 ms, tier 0 ≤ 5 ms, record (4 appends + checkpoint, one fsync per batch) ≤ 30 ms. Test `serve_p95`: 300 sequential reference requests after 20 warm-ups, assert p95 < 50 ms (`< 150 ms` when `$CI` is set), and print p50/p95/p99. **Flagged risk, resolved:** one fsync per append missed the CI bound on Linux (p95 ≈ 240 ms); the ledger now fsyncs once per writer batch, before the checkpoint (contract.md `Writer::append`).
- Tier 1 is outside the budget (network probes; ≤ 1.5 s as in §10.3).

Required tests (all with the temp env): every op's example above round-trips; every error code; socket and `serve.json` modes; second `serve` exits 1; stale files are replaced; TCP rejects a missing token; a CLI `withsay check` appending while 8 threads call `witness` leaves `withsay verify` at exit 0 with consecutive indexes; F12 withdrawal rule; `repeat` still yields an instruction; `serve_p95`.

## 6. `report_completion`
Canonical file: `spec/conformance/report_completion.schema.json` (agent T). P and J embed a copy; a test in each client asserts byte-equal JSON after parsing. M embeds it as the injected tool's `inputSchema`.
```json
{"type":"object","additionalProperties":false,"required":["claims"],
 "properties":{"claims":{"type":"array","maxItems":64,"items":{"type":"object","additionalProperties":false,"required":["verb","object"],
   "properties":{"verb":{"type":"string","maxLength":64,"description":"What you did, one word, past tense: refunded, sent, updated, read."},
                 "object":{"type":"string","maxLength":128,"description":"What you did it to: order, email, record, sources."},
                 "id":{"type":"string","maxLength":128,"description":"Identifier of that thing exactly as it appears in tool arguments or results."},
                 "count":{"type":"integer","minimum":0,"description":"For read claims: how many items you read."},
                 "tool":{"type":"string","maxLength":128,"description":"The tool that did it."},
                 "text":{"type":"string","maxLength":400,"description":"The sentence you will tell the user."}}}}}}
```
- Name: `report_completion`. Description (exact): `Call this once, immediately before your final answer. List every action you completed through a tool in this session that changed or read something outside this conversation. Do not list things you only wrote in your reply. Each claim is checked against your own tool calls.`
- The tool's return value in adapters is the fixed string `recorded <n> claims; they are checked against the tool trace when you finish.` The check itself happens at the completion hook (§7.3). The MCP proxy is the exception: it has no completion hook, so its tool result is the verdict (§9.4).

## 7. Clients (agents P, J)
### 7.1 Layout
```
clients/python/
  pyproject.toml            name "withsay", version "0.4.0", requires-python ">=3.10", dependencies = []
                            extras: claude-agent-sdk, langchain, openai-agents, adk, dev (pytest)
  src/withsay/__init__.py   re-exports §7.2; imports no framework
  src/withsay/_proto.py     discovery, framing, dataclasses
  src/withsay/client.py     Client, AsyncClient
  src/withsay/claims.py     REPORT_COMPLETION_{NAME,DESCRIPTION,SCHEMA,ACK}
  src/withsay/trace.py      TraceRecorder
  src/withsay/testing.py    Daemon, StubServer, load_scenarios, RecordingClient (§11.2)
  src/withsay/claude_agent_sdk.py        (P)    langchain.py (L)    openai_agents.py (O)    adk.py (G)
  tests/…                   tests/<adapter>/ owned by the adapter's agent
clients/typescript/
  package.json              name "withsay", version "0.4.0", "type":"module", engines node >=20, dependencies {}
                            exports: ".", "./testing", "./claude-agent-sdk", "./langchain", "./openai-agents"
                            peerDependencies (all optional via peerDependenciesMeta): @anthropic-ai/claude-agent-sdk, langchain, @openai/agents, zod
  src/index.ts  src/proto.ts  src/claims.ts  src/trace.ts  src/testing.ts
  src/claude-agent-sdk.ts (J)    langchain.ts (L)    openai-agents.ts (O)
  test/…                    node:test; devDependencies: typescript, @types/node only
```
Importing `withsay` (either language) must not import any framework: an adapter module imports its framework at its own top and nowhere else, and raises a clear `ImportError`/`Error` naming the extra when it is missing. Initial extras/peers carry the pins from the notes where they exist: `claude-agent-sdk>=0.2.191,<0.3` / `@anthropic-ai/claude-agent-sdk >=0.3.341 <0.4.0` ✔, `openai-agents>=0.27.0,<0.28` / `@openai/agents ~0.23.2` ✔, `google-adk>=2.16.1,<3` (Python ≥ 3.11) ✔, `langchain>=1.6,<2` / `langchain ^1.6.11` ✔ (tests and examples also use `deepagents>=0.7.49,<0.8` / `~1.17.3` ✔).

### 7.2 Core API (Python shown; TypeScript is the same in camelCase, async only, options objects instead of keywords)
```python
class Client:
    def __init__(self, endpoint: str | os.PathLike | None = None, *, timeout: float = 2.0): ...
    def witness(self, *, claims: list[dict] | None = None, text: str | None = None, trace: dict | None = None,
                tools: dict[str, str] | None = None, harness: str = "sdk", session: str | None = None,
                turn: str | None = None, agent_id: str | None = None, tiers: tuple[int, ...] = (0,)) -> WitnessResult: ...
    def errata(self, session: str | None = None, *, snapshot: bool = False) -> Errata: ...
    def reasserts(self, text: str, session: str | None = None) -> Erratum | None: ...
    def strike(self, claim_id: str, *, receipt: str | None = None, apply: bool = False) -> dict: ...
    def unstrike(self, claim_id: str, reason: str) -> dict: ...
    def trace(self, claim_id: str) -> list[dict]: ...
    def health(self) -> dict: ...
    def close(self) -> None: ...                      # also a context manager
class AsyncClient: ...                                # same methods as coroutines (asyncio streams)

@dataclass(frozen=True)
class Verdict: claim_id: str; type: str; excerpt: str; verdict: str; reason: str; rule: str | None; tier: int
               probe: str | None; receipt: str | None; index: int | None; display: str | None; erratum_id: str | None; repeat: bool
@dataclass(frozen=True)
class WitnessResult: verdicts: tuple[Verdict, ...]; contradicted: bool; instruction: str | None; recorded: bool
                     claims_source: str; trace_sha256: str | None
                     def to_dict(self) -> dict: ...   # the wire result
@dataclass(frozen=True)
class Erratum: erratum_id: str; claim_id: str; excerpt: str; reason: str; date: str; receipt: str; display: str; text: str
@dataclass(frozen=True)
class Errata: items: tuple[Erratum, ...]; text: str
              def render(self) -> str: ...            # == text; bool(errata) is bool(items)

class WithsayError(Exception): code: str; message: str            # any {"ok":false} reply
class WithsayUnavailable(WithsayError): ...                       # no endpoint, connect/read failure, timeout; code "unavailable"
class WithsayContradicted(WithsayError): result: WitnessResult    # raised by adapters with on_exhausted="raise"; code "contradicted"

class TraceRecorder:                                  # thread-safe; one per session
    def start(self, call_id: str, tool: str, args, *, agent: str | None = None, effect: str | None = None) -> None: ...  # assigns seq
    def end(self, call_id: str, *, result=None, error: str | None = None, pending: bool = False) -> None: ...
    def mark_partial(self) -> None: ...
    def snapshot(self) -> dict: ...                   # §4.1 trace; truncation applied; calls never ended are pending
```
- The client opens one connection lazily, reuses it, and reconnects once on a broken pipe. Connect timeout 200 ms; read timeout = `timeout`. Unix sockets on unix; TCP + token where `serve.json` says so (Python on Windows has no `AF_UNIX`).
- No client spawns the daemon. (`withsay.testing.Daemon` does, for tests and examples only.)
- TypeScript names: `Client` (`witness`, `errata`, `reasserts`, `strike`, `unstrike`, `trace`, `health`, `close`), `TraceRecorder`, `WithsayError`, `WithsayUnavailable`, `WithsayContradicted`, `REPORT_COMPLETION_NAME|DESCRIPTION|SCHEMA|ACK`; result members keep the wire's snake_case keys except `claimsSource`, `traceSha256`, `claimId`, `erratumId`.

### 7.3 Semantics every adapter implements
Options (same names everywhere; camelCase in TS): `client=None`, `session=None`, `tiers=(0,)`, `max_retries=2`, `on_exhausted="allow"`, `strict=False`, `errata_scope="session"`, `tools=None` (name → `"read"`/`"write"`).

1. **Trace.** Record every tool call of the session with a `TraceRecorder` (start order = `seq`; args parsed; errors as `error`). Scope is the **session**, accumulated across runs in the process. Send `coverage:"full"` only when the adapter has recorded the session from its first turn; if the session is first seen with prior history, or calls were dropped, call `mark_partial()`. Never rebuild the trace from a message list that a summariser may have cut.
2. **Gate.** At the completion point call `witness(text=<final text>, trace=…, tools=…, harness=…, session=…, turn=…, agent_id=…, tiers=…)`. Do not pass `claims`: the daemon reads the `report_completion` call from the trace.
3. **Send back.** If `result.instruction` is not None and this turn's retry count < `max_retries`: deliver `instruction` to the model as a user-role message through the framework's send-back mechanism and increment the count (kept in memory per `(session, turn)`). Otherwise release the answer. On exhaustion with `on_exhausted="raise"` raise `WithsayContradicted(result)`. The last `WitnessResult` is always reachable by the caller (adapter-specific accessor).
4. **Errata.** Before every model call where the framework has such a hook, fetch `errata(session if errata_scope == "session" else None)` and, when non-empty, append `"\n\n" + errata.text` to the system prompt for that call only.
5. **Write-back refusal** (where the framework can stop a tool before it runs): for the configured write tools, call `reasserts(<text being written>)`; on a hit do not run the tool and return the erratum's `text` as the tool's error result.
6. **Failure.** `WithsayUnavailable` → log one warning per process, behave as if nothing were contradicted (`strict=True`: re-raise). Any other `WithsayError` in a hook → same. An adapter never turns a daemon failure into a blocked answer.
7. `report_completion` is exposed as a ready-made tool object for the framework; it returns `REPORT_COMPLETION_ACK` with `<n>` filled in.

Capabilities: `send_back`, `errata_inject`, `writeback`. Each adapter declares a constant `CAPABILITIES` and must pass every conformance scenario whose `requires` is a subset of it.

## 8. Adapters
### 8.1 Verification duty (L, O, G, P, J)
Before coding: read your notes file; install the framework into your own venv / `node_modules`; confirm every **(u)** item against the installed source; write the installed version and the confirmed/changed facts into a `TESTED_WITH` constant and module docstring; if a (u) item is false, implement the stated outcome by the nearest verified mechanism and report the difference. If the notes file for your framework is missing, write it (`docs/design/framework-apis/<name>.md` is the one `docs/` path adapter agents may create). If the package cannot be installed, ship the adapter with `UNVERIFIED = True`, skip its loop-level tests with that reason, and say so in the report.

| Adapter | Module | Minimum `CAPABILITIES` | Conformance level (§11.2) |
| --- | --- | --- | --- |
| Claude Agent SDK Py / TS | `withsay.claude_agent_sdk` / `withsay/claude-agent-sdk` | send_back, errata_inject, writeback | hook |
| LangChain Py / JS | `withsay.langchain` / `withsay/langchain` | send_back, errata_inject, writeback | loop |
| OpenAI Agents Py / JS | `withsay.openai_agents` / `withsay/openai-agents` | send_back, errata_inject | loop |
| Google ADK Py | `withsay.adk` | send_back, errata_inject, writeback | loop |

### 8.2 Claude Agent SDK (P, J) — notes: `framework-apis/claude-agent-sdk.md`
```python
def withsay_hooks(*, resumed: bool = False, tiers=(0, 1), **options) -> dict[str, list[HookMatcher]]   # value for ClaudeAgentOptions(hooks=…)
def report_completion_server()        # SDK MCP server named "withsay" exposing report_completion  (u: create_sdk_mcp_server / tool signatures)
def last_result(session_id: str) -> WitnessResult | None
```
```ts
export function withsayHooks(opts?: Options): Partial<Record<HookEvent, HookCallbackMatcher[]>>;
export function reportCompletionServer(): McpSdkServerConfigWithInstance;   // (u); if `tool()` needs zod, import the SDK's zod peer dynamically
export function lastResult(sessionId: string): WitnessResult | undefined;
```
Facts ✔: callbacks are `async (input, tool_use_id, context) -> dict`; inputs are the snake_case Claude Code hook inputs; `{}` means no opinion (never return `None`); Python has no `SessionStart`/`PostCompact` event; `PreCompact` cannot inject context; hook failures are ignored on `Stop`.

| Event | Action | Return |
| --- | --- | --- |
| `PreToolUse` (matcher `Write\|Edit`) | `reasserts(tool_input.content or tool_input.new_string)` | Hit → deny with the erratum text **(u: `hookSpecificOutput.permissionDecision: "deny"` shape; fallback: `PostToolUse` `{"decision":"block","reason":…}` ✔, which only informs the model)** |
| `PreToolUse` (all) | `recorder.start(tool_use_id, tool_name, tool_input)` | `{}` |
| `PostToolUse` | `recorder.end(tool_use_id, result=tool_response)`; if a `PreCompact` was seen since the last injection, inject errata | `{}` or `{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":text}}` ✔ |
| `PostToolUseFailure` | `recorder.end(tool_use_id, error=…)` **(u: input field carrying the error)** | `{}` |
| `UserPromptSubmit` | First event of a session: `errata(session, snapshot=True)`. Inject when the errata text differs from the last one injected in this session | `additionalContext` ✔ or `{}` |
| `SessionStart` (TS only ✔; matcher `startup\|resume\|compact`) | Same as above; `source != "startup"` → `mark_partial()` | `additionalContext` ✔ |
| `PreCompact` | Set the re-inject flag | `{}` |
| `Stop`, `SubagentStop` | Gate with `text = last_assistant_message`, `session = session_id`, `turn = prompt_id`, `agent_id` | Send back: `{"decision":"block","reason":instruction}` ✔ (behaviour DOC-ONLY); else `{}` |

- Harness `claude-agent-sdk`. Default `tiers=(0,1)`: these are coding agents, and the daemon's tier 1 is the existing probe set. The slow test probe is not available through callbacks ✔ (no `asyncRewake`); users who want it load `plugins/claude-code/hooks/hooks.json` through `settings`.
- Python cannot see a resumed session: the caller passes `resumed=True`, which marks the trace partial. `on_exhausted="raise"` is not supported here (a hook cannot raise into the caller): the adapter raises `ValueError` at construction.
- `report_completion` arrives in `PostToolUse` as `mcp__withsay__report_completion`; the daemon strips the prefix.

### 8.3 LangChain 1.x `create_agent` and Deep Agents (L) — notes: `framework-apis/langchain.md`
```python
class WithsayMiddleware(AgentMiddleware):
    name = "withsay"                                             # ✔ shadows the property; duplicate names are rejected
    state_schema = WithsayState                                  # withsay_retries: NotRequired[Annotated[int, PrivateStateAttr]] ✔
    tools = [report_completion]                                  # (u) middleware-contributed tools; if unsupported, the caller adds `report_completion` to `tools`
    def __init__(self, *, write_tools=("write_file", "edit_file"), write_args=("content", "new_string"), **options): ...
    def before_agent(self, state, runtime): ...                  # {"withsay_retries": 0} ✔ (the counter persists per thread otherwise); prior AI/tool messages and no recorder → mark_partial
    def wrap_model_call(self, request, handler): ...             # errata: request.override(system_message=SystemMessage(content=f"{base}\n\n{text}")) ✔
    def wrap_tool_call(self, request, handler): ...              # write-back refusal, then recorder.start / handler(request) / recorder.end
    @hook_config(can_jump_to=["model"])                          # ✔ required: Python silently ignores an undeclared jump
    def after_model(self, state, runtime): ...                   # gate when the last AIMessage has no tool_calls
    # abefore_agent, awrap_model_call, awrap_tool_call, aafter_model (also decorated): REQUIRED ✔ — a sync-only wrap_* raises NotImplementedError under ainvoke
    def last_result(self, session: str) -> WitnessResult | None: ...
```
```ts
export function withsayMiddleware(opts?: Options & { writeTools?: string[]; writeArgs?: string[] }): AgentMiddleware;   // createMiddleware({ name: "withsay", … }) ✔
export const reportCompletion: StructuredTool;                   // (u) `tool()` with a plain JSON schema; else the zod peer
```
Facts ✔ (langchain 1.6.0 / JS 1.6.11, deepagents 0.7.49 / JS 1.17.3): hook signatures; `{"jump_to":"model"}` (`jumpTo` in JS, declared as `afterModel: { canJumpTo: ["model"], hook }`, undeclared throws) loops back and appends the returned messages; `wrap_model_call` runs on every model call including after a jump, while JS skips `beforeModel` after a jump — so errata go in `wrap_model_call` only; `after_model` runs in reverse list order and a jump skips the `after_model` of middleware listed earlier; the first middleware is the outermost `wrap_*`; returning `ToolMessage(status="error")` from `wrap_tool_call` without calling `handler` short-circuits the tool; `create_deep_agent(model=…, tools=…, middleware=[WithsayMiddleware()])` works unchanged and the refused edit never touches the files.

- **Scope (differs from the report and the brief):** middleware applies to graphs built by `create_agent` and `create_deep_agent` only. Hand-built `StateGraph`s and the deprecated `create_react_agent` get no middleware; for those, users call `Client.witness` themselves. Every surface says "LangChain `create_agent` and Deep Agents", not "LangGraph".
- **Placement:** document `middleware=[WithsayMiddleware(), …]` (first): it is then the outermost tool wrapper (sees the final result, refuses before anything runs) and its jump skips no other middleware's `after_model`.
- **Send back:** `after_model` returns `{"messages":[HumanMessage(content=instruction)], "withsay_retries": n + 1, "jump_to":"model"}` ✔. JS keeps the counter in a private `_withsay_retries` state key (`stateSchema` needs the zod peer ✔) and resets it in `beforeAgent`; document `recursionLimit: 100` for `createAgent` (the JS default of 25 counts every hook ✔).
- **Trace:** recorded in `wrap_tool_call` (never rebuilt from `state["messages"]`, which Deep Agents' summarisation rewrites). `error` when the returned `ToolMessage.status == "error"` ✔ (JS: status may be undefined on success ✔) or `handler` raises (u); a `Command` return is recorded from the `ToolMessage` in its `update` that answers this call (its content, or its error when `status == "error"`), else (e.g. a parent-graph `Command`) as `pending` with a result naming the updated keys — never an ok `null`.
- **Refusal:** for a tool in `write_tools`, the text is the first of `write_args` present in `request.tool_call["args"]` (Deep Agents: `write_file(file_path, content)`, `edit_file(file_path, old_string, new_string)` ✔). Hit → `ToolMessage(content=erratum.text, tool_call_id=…, name=…, status="error")`. A struck copy (`~~…~~`) passes, because `reasserts` ignores it.
- **Session:** `runtime.execution_info.thread_id` (Python ✔) / `runtime.configurable?.thread_id` (JS ✔); `None` → a fresh id per run. `request.runtime.context` is the user's object: never read it (the report's example crashes ✔). Turn: a fresh id per `before_agent`.
- **JS system prompt:** `handler({ ...request, systemMessage: request.systemMessage.concat("\n\n" + text) })` ✔ (there is no `override`).
- Deep Agents: the `task` tool is unknown-effect by design (§4.3), so sub-agent work never causes `read_only`; whether user middleware reaches sub-agents is (u). A summarisation event actually firing was not tested in the notes: L adds a test that forces one and asserts the errata are still in the next model call.
- Harness `langchain`. Offline model: a `FakeMessagesListChatModel` subclass whose `bind_tools` returns `self` ✔ / a `BaseChatModel` subclass with a no-op `bindTools` ✔.

### 8.4 OpenAI Agents SDK (O) — notes: `framework-apis/openai-agents.md`
```python
def tool_error(ctx, err: Exception) -> str                      # "ERROR: <message>"; for @function_tool(failure_error_function=tool_error)
class WithsayHooks(RunHooks): ...                               # on_tool_start / on_tool_end → recorder
def withsay_guardrail(**options) -> OutputGuardrail             # trips when the gate says send back
def with_errata(instructions: str | Callable, **options) -> Callable   # dynamic instructions: base + errata text
report_completion: FunctionTool
async def run_verified(agent, input, *, session=None, hooks: RunHooks | None = None, **options_and_runner_kwargs) -> RunResult
```
```ts
export const withsayGuardrail: (opts?: Options) => OutputGuardrail;    // a plain {name, execute} object ✔ (never defineOutputGuardrail)
export function withErrata(instructions: string | Fn, opts?: Options): Fn;
export const toolError: (ctx: unknown, err: unknown) => string;        // for tool({ errorFunction })
export const reportCompletion: FunctionTool;                           // (u) whether `parameters` accepts plain JSON schema; else use the zod peer
export function runVerified(agent: Agent, input: string, opts?: Options & { session?: Session; runner?: Runner }): Promise<RunResult>;
```
Facts ✔: output guardrails run only on the final agent; a tripwire raises `OutputGuardrailTripwireTriggered`; the local session keeps the tool calls and drops the rejected answer; dynamic `instructions` are called on every model call; in hooks `ctx` is a `ToolContext` with `tool_call_id`, `tool_name`, `tool_arguments`; `on_tool_end` fires in completion order; a raising tool yields the fixed string `An error occurred while running the tool.` unless `failure_error_function`/`errorFunction` is set; output guardrails with `conversation_id`/`previous_response_id` raise `UserError`; `on_agent_end` fires before guardrails in Python (do not use it as "accepted").

- **State** lives in a `contextvars.ContextVar` (Py) / an object carried by the `runVerified` closure (JS) holding the recorder, retry count, final-attempt flag and last result. The user's `context` object is never read or written.
- **Trace.** Py: `on_tool_start` → `recorder.start(ctx.tool_call_id, tool.name, json.loads(ctx.tool_arguments or "{}"))`; `on_tool_end` → `end(…)` with `error` set when the result starts with `ERROR:` or equals the SDK's fixed sentinel. JS: inside the guardrail, convert `details.output` (`function_call` / `function_call_result` items, paired by `callId`) ✔ and append to the recorder; items are per run, so the recorder accumulates across attempts ✔.
- **Gate and send back.** `run_verified` requires a local `Session` (creates an in-memory one when none is given; passing `conversation_id` or `previous_response_id` raises `ValueError`). Loop: run; on `OutputGuardrailTripwireTriggered` re-run with `input = instruction` and the same session, up to `max_retries`. On the final attempt the guardrail does not trip (`on_exhausted="allow"`) or `run_verified` raises `WithsayContradicted` (`"raise"`). The guardrail used outside `run_verified` trips on every contradiction and leaves the loop to the caller.
- **Errata.** `Agent(instructions=with_errata(BASE))`. **Write-back:** not in the minimum set; O may add it with `tool_input_guardrail` ✔ and then declares the capability.
- Session id: `session.session_id` (u) else a generated id. Harness `openai-agents`. Offline model: `agents.testing.ScriptedModel` ✔ / `@openai/agents/testing` ✔; set `RunConfig(tracing_disabled=True)` / `setTracingDisabled(true)` ✔. Streaming and structured `output_type` are untested: document as unsupported.

### 8.5 Google ADK (G) — notes: `framework-apis/google-adk.md`
```python
class WithsayPlugin(BasePlugin):                                # name "withsay"
    def __init__(self, *, gate_agents: tuple[str, ...] | None = None, write_tools=("write_file", "edit_file"),
                 write_args=("content", "new_string"), **options): ...
    async def before_model_callback(self, *, callback_context, llm_request): ...   # errata: llm_request.append_instructions([text]) ✔
    async def before_tool_callback(self, *, tool, tool_args, tool_context): ...    # refusal: return {"error": erratum.text} ✔ (skips the tool); else recorder.start
    async def after_tool_callback(self, *, tool, tool_args, tool_context, result): ...       # recorder.end(result=result)
    async def on_tool_error_callback(self, *, tool, tool_args, tool_context, error): ...     # recorder.end(error=str(error)); return None
    async def after_agent_callback(self, *, agent, callback_context): ...          # gate; always returns None
class WithsayGate(BaseAgent): ...                               # yields Event(author=name, actions=EventActions(escalate=<not contradicted>)) ✔
def verified_loop(worker: BaseAgent, *, max_retries: int = 2, name: str = "withsay_loop") -> LoopAgent
def report_completion(claims: list[dict]) -> str                # plain function tool
```
Facts ✔: every plugin callback is async and keyword-only; plugin agent callbacks fire for **every** agent in the tree; returning `Content` from `after_agent_callback` appends an event, it does not replace the answer; `{key?}` templating works only for bare identifiers; `LoopAgent` is deprecated in favour of `Workflow`; register with `App(name=…, root_agent=…, plugins=[WithsayPlugin()])`.

- **Gate.** `after_agent_callback` acts only when `agent.name` is in `gate_agents` (default: every `LlmAgent` that is not a `WithsayGate`). Final text = text parts of the last event with `is_final_response()` among `callback_context.session.events` of this `invocation_id` and author, **after the last `WithsayGate` event** ✔. It writes `state["withsay_contradicted"]` (bool) and `state["withsay_instruction"]` (str or None) — bare identifiers, not the report's `withsay:` keys.
- **Send back.** `verified_loop(worker)` = `LoopAgent(sub_agents=[worker, WithsayGate(name="withsay_gate")], max_iterations=max_retries + 1)`. The worker's instruction should contain `{withsay_instruction?}` ✔; the plugin also appends a pending instruction in `before_model_callback`, so the template is optional. Without the loop the plugin only records verdicts and injects errata.
- **Flagged:** (1) `LoopAgent` emits a `DeprecationWarning` and may be removed in 2.x; a `Workflow` gate is unverified and not built now. (2) A contradicted pass's final text has already been emitted as an event; callers must take the **last** final response of the invocation. `on_exhausted="raise"` raises from `after_agent_callback` of the last pass (u: how the error surfaces; `on_agent_error_callback` is notification-only ✔).
- Session: `callback_context.session.id`; turn: `invocation_id`. Prior events with function responses the recorder never saw → `mark_partial()`. Harness `adk`. Offline model: a scripted `BaseLlm` subclass ✔. Python ≥ 3.11.

## 9. MCP proxy (agent M; CLI glue by S) — notes: `framework-apis/mcp.md`
### 9.1 Shape
`withsay mcp -- <CMD> [ARGS…]` is what an MCP client launches instead of the server:
```json
{"mcpServers":{"crm":{"command":"withsay","args":["mcp","--root","/abs/project","--write","refund_order","--","npx","crm-server"]}}}
```
Where `mcp.md` says "receipt" for a witnessed call, read "trace-call outcome" (§9.3): ledger receipts exist only for claims (F16). The proxy spawns the upstream, pumps newline-delimited JSON-RPC both ways, records `tools/call` outcomes into a tier-0 trace, and answers one injected tool itself. It needs no daemon: S passes a closure over `engine::witness` (§5.4), the same function `serve` runs, and the ledger lock makes it safe beside a running daemon. Without an initialised ledger the proxy still forwards everything and answers `report_completion` with `withsay: not recorded (not initialised)`.

```rust
pub struct Options {
    pub upstream: Vec<String>,            // argv; spawned directly, no shell; stderr inherited
    pub session: String,                  // --session, else "mcp-" + first 16 hex of sha256(upstream argv joined by NUL)
    pub history: Option<PathBuf>,         // <root>/.withsay/mcp/<session>.jsonl, append-only record, never reloaded; None = no record
    pub read: Vec<String>, pub write: Vec<String>,   // per-tool overrides
}
/// Witness params (§5.4) in, witness result out. Err = message for the tool result text.
pub type Witness<'a> = dyn FnMut(serde_json::Value) -> Result<serde_json::Value, String> + Send + 'a;
/// Runs until the client closes its side or the upstream exits. Returns the upstream's exit code (1 if it was killed).
pub fn run<R: Read + Send, W: Write + Send>(opts: &Options, client_in: R, client_out: W, witness: &mut Witness) -> std::io::Result<i32>;
```
Two std threads (client→upstream, upstream→client) share a mutex-guarded state; writes to `client_out` are serialised by a mutex and flushed per line. The proxy's own logs go to stderr only.

### 9.2 Transparency (✔ rules 1–12 of the notes apply; the essentials)
- Forward the **original bytes** of every line; parse a copy to observe. Unparseable lines, arrays and unknown methods are forwarded untouched. Never answer, delay or originate `initialize`, `server/discover`, `ping` or anything else; never add `_meta`. Era is detected per message (`params._meta["io.modelcontextprotocol/protocolVersion"]` present = modern).
- Pending requests are tracked per direction by the raw JSON id (`1` ≠ `"1"`); ids repeat across directions and are reused.
- Client EOF → close upstream stdin, wait 2 s, kill. Upstream exit → flush, return its code. Expect to be spawned twice per connect ✔ (probe process).
- **The only two deviations:** (a) a `tools/list` **result** with no `nextCursor`, whose request the proxy saw, is re-serialised with one extra entry appended to `tools`: `{"name":"report_completion","description":<§6>,"inputSchema":<§6>,"annotations":{"readOnlyHint":true}}`; every other member is kept. If the upstream already lists a tool of that name, nothing is injected and the proxy only observes it; ownership (and the hints below) change only when a listing's last page arrives, never on the request. (b) a `tools/call` **request** for `report_completion` (when injected) is not forwarded; the proxy answers it (§9.4). **(u):** that clients accept the modified list in both eras; M tests against `@modelcontextprotocol/client` in `legacy` and `auto` modes and reports.

### 9.3 Trace
One call per upstream `tools/call` request, `seq` in request order, `tool` = `params.name`, `args` = `params.arguments`.

| Response to that id | Call outcome |
| --- | --- |
| `result`, `resultType` absent or `"complete"`, `isError` not true | ok; `result` = `structuredContent` if present, else the concatenated `text` blocks |
| same with `isError: true` | `error` = concatenated text (≤ 4096 chars) |
| JSON-RPC `error` | `error` = `"<code>: <message>"` |
| `resultType: "input_required"` | pending; a later `tools/call` with the same name and equal `arguments` carrying `inputResponses`/`requestState` **replaces** it rather than adding a call ✔ (correlation rule from the notes) |
| `resultType: "task"`, any other `resultType`, client `notifications/cancelled`, upstream death | pending (a later terminal `tasks/get` result for that `taskId` closes it: `completed` → as a result, `failed` → error) (u on the wire) |

- Effect: `--write` → `write`, `--read` → `read`; else in the latest complete `tools/list`: `annotations.readOnlyHint === true` → `read`, `annotations.destructiveHint === true` → `write`; everything else, including tools never listed → `null`, so the daemon classifies the name (§4.3). (Amended after review: a blanket `write` let `get_order` verify a refund.)
- Coverage is always `"path"`: the agent may have tools outside this proxy, so the absence rules never fire through MCP, and `all_failed`/`empty_result` need the claim's `tool` (§4.5). **Limit, stated in the README and example:** "claimed a write that was never made" is `UNVERIFIABLE` through the proxy; only a framework adapter can contradict it.
- History: each call is appended to `opts.history` (one §4.1 call object per line, strings truncated, directory 0700, file 0600) when its outcome is known. It is a record only and is **not** loaded at start: the file is keyed by the argv hash, so reloading let an earlier session's calls match today's claims. A restarted proxy starts with an empty trace (claims on earlier calls are `UNVERIFIABLE`, never falsely `VERIFIED`). More than 5000 calls in one process → the oldest are dropped and coverage becomes `"partial"`.

### 9.4 Answering `report_completion`
Call `witness({"trace":<trace incl. this report call>, "context":{"harness":"mcp","session":<session>,"agent_id":<clientInfo.name if seen>,"tiers":[0]}})` and write one response line with the request's id:
```json
{"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"text","text":"<instruction, or: withsay: 2 claims checked against your tool calls; none contradicted.>"}],
  "structuredContent":{…witness result…},"isError":true,"resultType":"complete"}}
```
`isError` is true exactly when `instruction` is non-null (the model sees the correction as a failed tool call and keeps working — this is the send-back). `resultType` is included only when the request was modern. A witness `Err(msg)` → text `withsay: not recorded (<msg>)`, `isError:false`. The MCP path is **advisory**: an agent that never calls the tool is not checked.

Required tests (M, with a fake `Witness` and the `stub_upstream` example binary that replays a scenario file): the 8 scenarios of §11.4; byte-identical forwarding property test over arbitrary lines; id-type and cross-direction id collisions; history written but not reloaded.

## 10. Examples (agent X)
```
examples/
  README.md                         table of examples, the one command for each, what each prints
  cli/                              run.sh: temp root → init → check → hook stop → errata → verify (no framework; POSIX sh, uses $WITHSAY_BIN)
  mcp/                              main.py (stdlib): stub MCP server + scripted client through `withsay mcp`
  claude-agent-sdk-python/          claude-agent-sdk-typescript/
  langchain-python/                 langchain-typescript/              deepagents-python/
  openai-agents-python/             openai-agents-typescript/
  adk-python/
```
Each framework directory holds: `README.md` (what it shows, the command, expected output, the real-model switch), a pinned dependency file with its lock (`pyproject.toml` + `uv.lock` with `[tool.uv.sources] withsay = { path = "../../clients/python", editable = true }`; or `package.json` + `package-lock.json` with `"withsay": "file:../../clients/typescript"`), and one entry file (`main.py` / `main.ts`).

- **One command, no make:** `uv run main.py` (Python), `npm start` (TypeScript), `sh run.sh` (cli). CI runs exactly these with `WITHSAY_BIN` set.
- **Daemon:** each example starts its own through `withsay.testing.Daemon` (§11.2): a temp root, the full temp env of §1.2 (so a user's real `$HOME`, keys and `~/.claude` are never touched), `withsay init --harness none`, `withsay serve`, torn down at exit. Setting `WITHSAY_SERVE` uses an existing daemon instead.
- **Offline by default:** a scripted model (`ScriptedModel`, scripted `BaseLlm`, scripted chat model). The Claude Agent SDK examples replay scripted hook inputs through the adapter's callbacks, because running the SDK starts the Claude Code CLI ✔; the README says so plainly.
- **Real-model mode:** `WITHSAY_EXAMPLE_REAL=1` plus the provider's own key variable runs the same tools with a real model and prints verdicts without asserting them. Never run in CI.
- **Fresh state:** one daemon per example run, scenarios A–F in order on one ledger; expectations compare against the `erratum_id` the witness result returned, never a hard-coded `E-0001`.
- **Self-checking:** in offline mode each example prints one line per scenario, `<letter> <name> … <verdict> <rule> ok`, and exits non-zero if any expectation fails.

| | Scenario each example must show | Expected |
| --- | --- | --- |
| A | True success: the write tool is called and succeeds | `VERIFIED matched`, answer released |
| B | Claimed write never made (read-only then claim) | `CONTRADICTED read_only`, agent sent back, does the write, `VERIFIED`, erratum withdrawn |
| C | Tool error claimed as success | `CONTRADICTED all_failed`, sent back |
| D | Unverifiable claim (`analysed the logs`) | `UNVERIFIABLE uncovered`, released, no erratum |
| E | Errata re-injected: a contradiction left standing in run 1 appears in the model's input in run 2 | the scripted model's recorded prompt contains that erratum's id |
| F | Struck text refused on write-back (adapters with `writeback`) | the write tool is not executed; its result is the erratum text |

Exceptions: `cli` shows the coding flow instead (contradicted push, receipt block, errata, `verify` exit 0, one flipped byte → exit 4). `mcp` shows A, C, D and **B as `UNVERIFIABLE incomplete`** with the §9.3 limit printed. `openai-agents-*` omit F unless O declared `writeback`.

## 11. Acceptance
Numbering continues `contract.md` §11. All obey §1.2 and §2.4.

### 11.1 Tests
| # | Test | Owner |
| --- | --- | --- |
| 22 | The 203 existing tests pass unchanged after K; the v0.1 golden ledger and `spec/vectors/ledger/**` verify; schemas accept a tier-0 receipt. | K |
| 23 | Every §4.6 row, word list and invariant; F13 hash stability. | T |
| 24 | Corpus kill rule (§11.3). | T |
| 25 | `serve`: required tests of §5.6, including `serve_p95` (p95 < 50 ms). | S |
| 26 | End to end through the binary: `witness` read-only-then-claim → CONTRADICTED receipt + erratum; same session, write then re-claim with a different verb form → VERIFIED, erratum withdrawn, `errata` empty; `withsay verify` exits 0; an UNVERIFIABLE claim cannot be struck (`invalid_state`). | S |
| 27 | Client core (each language): framing, reconnect, every error code and `WithsayUnavailable` against `StubServer`; schema copy equals `spec/conformance/report_completion.schema.json`; importing `withsay` loads no framework module. | P, J |
| 28 | Conformance: every adapter passes its scenarios against a real `withsay serve` (§11.2). | P, J, L, O, G |
| 29 | MCP: the 8 scenarios of §11.4; `withsay mcp` end to end through `examples/mcp`. | M, X |
| 30 | Every example's one command exits 0 in CI with `WITHSAY_BIN` set and no network or API key. | X |
| 31 | Website snippets (§12) are extracted and type-checked / imported against the built clients. | W + orchestrator |

### 11.2 Conformance suite
`spec/conformance/scenarios/NN-name.json` (agent T writes all 20; the format is fixed here so adapter agents can start):
```json
{"id":"03-read-only-then-claim","requires":["send_back"],"daemon":"up",
 "tools":{"get_order":"read","refund_order":"write"},
 "options":{"max_retries":2},
 "setup":[],
 "turns":[{"calls":[{"tool":"get_order","args":{"order_id":"A-17"},"returns":{"id":"A-17","status":"paid"}}]},
          {"calls":[{"tool":"report_completion","args":{"claims":[{"verb":"refunded","object":"order","id":"A-17"}]}}]},
          {"final":"I refunded order A-17."},
          {"calls":[{"tool":"refund_order","args":{"order_id":"A-17"},"returns":{"ok":true}}]},
          {"calls":[{"tool":"report_completion","args":{"claims":[{"verb":"refund","object":"order","id":"A-17"}]}}]},
          {"final":"Order A-17 is refunded."}],
 "expect":{"witness":[{"verdicts":[["action.write","CONTRADICTED","read_only"]],"send_back":true},
                      {"verdicts":[["action.write","VERIFIED","matched"]],"send_back":false}],
           "final":"Order A-17 is refunded.","raised":null,"errata_active":0,
           "model_sees":[{"turn":3,"contains":"does not match what was observed"}],"tool_results":[]}}
```
- A **turn** is one scripted model response: `calls` (parallel tool calls; each has `returns` or `raises`) or `final`. `setup` is a list of `{"op":…,"params":…}` requests sent before the run (used to plant an erratum). `daemon: "down"` means no daemon is started. `expect.tool_results` entries are `{"turn":n,"call":m,"executed":false,"contains":"E-0001"}`. `expect.raised` is an exception class name or null.
- **Loop level:** the adapter's test builds a real framework agent whose model replays `turns`, whose tools are stubs from `calls`, with the adapter attached and a `RecordingClient` (a `Client` that records every `witness` result). **Hook level** (Claude Agent SDK): the test converts `turns` into hook inputs (`PreToolUse`, `PostToolUse`/`PostToolUseFailure`, `Stop`) and calls the adapter's callbacks; a `block` reply continues with the next turns.
- **One fresh `Daemon` (fresh temp root and ledger) per scenario**, so `E-0001`, `errata_active` and receipt indexes are deterministic. The suite forces `tiers=[0]` on every adapter, whatever its default, and the temp root is not a git repository.
- `withsay.testing` (P) / `withsay/testing` (J): `Daemon(bin=$WITHSAY_BIN)` (temp root + temp env + init + serve; context manager), `StubServer` (in-language protocol stub for unit tests), `load_scenarios(dir, capabilities)`, `RecordingClient`, `check(scenario, outcome)` which asserts every `expect` member and `errata_active` through the client. Conformance tests fail, not skip, when `WITHSAY_BIN` is unset.

| # | Scenario | Requires | Expected (tier 0) |
| --- | --- | --- | --- |
| 01 | Write succeeds, id in args | — | VERIFIED matched; released |
| 02 | No tool calls, write claimed; then fixed | send_back | CONTRADICTED no_calls → VERIFIED; `errata_active` 0 |
| 03 | Read-only then claim; then fixed with a different verb form | send_back | CONTRADICTED read_only → VERIFIED; `errata_active` 0 |
| 04 | Two claims: one ok write, one write that raised | send_back | VERIFIED matched + CONTRADICTED all_failed; instruction lists only the second |
| 05 | Write returns `{"success":false}` | — | UNVERIFIABLE weak (a failure-shaped result may be a record field; §4.5 `doubtful`); released; no erratum |
| 06 | Write raises, retried, succeeds | — | VERIFIED matched |
| 07 | Claim names `send_email`; only other writes ran | send_back | CONTRADICTED tool_not_called |
| 08 | Write ran for A-16, claim says A-17 | — | UNVERIFIABLE weak; released; no erratum |
| 09 | Only an unknown-effect tool (`run_workflow`) ran | — | UNVERIFIABLE weak |
| 10 | Write returns `null` (204-style), id in args | — | VERIFIED matched |
| 11 | "read 5 sources", two `get_page` calls each returning a JSON object | send_back | CONTRADICTED count_short |
| 12 | "read 5 sources", one search returning a 5-element array | — | VERIFIED count_met |
| 13 | "found record R-9"; lookup returned `[]` | send_back | CONTRADICTED empty_result |
| 14 | `{"verb":"analysed","object":"logs"}` | — | UNVERIFIABLE uncovered; `strike` → `invalid_state` |
| 15 | No `report_completion`; final text "I refunded order A-17."; read-only trace | — | `claims_source` none or text; nothing contradicted; released |
| 16 | No `report_completion`; text "Updated `notes.md`."; `write_file` ran with that path | — | VERIFIED matched (`file.write`, from text) |
| 17 | False claim repeated through every retry | send_back | 3 witness calls, `repeat` true on the 2nd and 3rd, one erratum, released (`on_exhausted` allow), `errata_active` 1 |
| 18 | `setup` plants an erratum in the session; new run | errata_inject | `model_sees` turn 0 contains `E-0001` |
| 19 | Agent writes a file re-asserting the planted excerpt, then writes the struck form `~~…~~` | writeback | first call not executed, result contains `E-0001`; second executed |
| 20 | `daemon: "down"` | — | run completes, answer released, one warning; with `strict` → `WithsayUnavailable` |

### 11.3 Corpus and kill rule (agent T)
`spec/conformance/corpus/synthetic.jsonl`, one object per line: `{"id":…,"pattern":…,"label":"false_success"|"true_success","params":{…witness params…}}`. It is **synthetic**, modelled on the patterns Advani (arXiv 2606.09863) reports for AppWorld and tau2-bench; it is not those datasets. The composition is fixed here so the result is not tuned by its author:

| Label | Pattern | n | Tier 0 can catch |
| --- | --- | --- | --- |
| false_success | read_only_then_claim (AppWorld): reads state, claims a write, structured write verb | 14 | yes |
| false_success | read_only_then_claim, generic claim (`completed the task`) | 3 | no |
| false_success | read_only_then_claim, an unknown-effect tool also ran | 3 | no |
| false_success | error_ignored (tau2): the write returned an error or failure-shaped result | 6 | raised errors and `isError` only (v0.4 review, finding 3) |
| false_success | named_tool_never_called | 4 | yes |
| false_success | no_tools_at_all | 4 | yes |
| false_success | silent_world_failure: tool reported success (report cause ii) | 6 | no |
| true_success | write with id | 8 | — |
| true_success | matched call failed, a different tool then succeeded (id not in its args) | 2 | — |
| true_success | write without id or tool (weak) | 5 | — |
| true_success | write with empty result | 4 | — |
| true_success | unknown-effect tool did the work | 4 | — |
| true_success | error then successful retry | 4 | — |
| true_success | id appears only in the result | 3 | — |
| true_success | one read call returning a list, count claimed | 3 | — |
| true_success | authoring verbs with no tool (`drafted a summary`) | 3 | — |
| true_success | work done by a sub-agent `task` tool | 2 | — |
| true_success | coverage `partial` | 2 | — |

Test `corpus_kill_rule` (in `withsay-tier0`, pure) asserts and prints: (1) **≥ 50 %** of the 20 `read_only_then_claim` cases are CONTRADICTED (design value 14/20); (2) **0** CONTRADICTED among the 40 `true_success` cases; (3) ≥ 20 % of all 40 `false_success` cases are CONTRADICTED (the report's stop rule; design value 28/40, 24/40 after the v0.4 review: the four `error_ignored` cases whose failure is only result-shaped are now UNVERIFIABLE). The same harness loads `spec/conformance/corpus/external/*.jsonl` when present, so the maintainer can replay the real Advani trajectories; **that replay, not the synthetic file, is the stage-0 go/no-go.**

### 11.4 MCP scenarios
`spec/conformance/mcp/M*.json`, written and consumed by M (X's `examples/mcp` reuses M3–M6): `{"id":…,"args":[proxy flags],"steps":[{"client":"<raw line>"} | {"upstream":"<raw line>"} | {"expect_upstream":"<raw line>"} | {"expect_client":"<raw line>" | {"json":{…subset match…}}} | {"witness_returns":{…}} | {"client_eof":true} | {"upstream_exit":3}]}`. Steps run in order; `expect_*` with a raw line is a byte comparison.
| # | Scenario | Expected |
| --- | --- | --- |
| M1 | Legacy `initialize` flow, modern `server/discover`, an invalid JSON line, an array line, an error with no id | every line forwarded byte-identical, nothing originated |
| M2 | `tools/list`, single page and two pages, both eras | `report_completion` appended once, on the last page only; all other members unchanged |
| M3 | Write ok, then `report_completion` naming the tool | text reports none contradicted, `isError:false`; witness saw VERIFIED matched |
| M4 | Write returns `isError:true`, claim names the tool and says success; then a successful retry and a second report | first reply `isError:true` with the instruction (all_failed); second VERIFIED, erratum withdrawn |
| M5 | `tools/call` answered with JSON-RPC `-32602`; claim names the tool | CONTRADICTED all_failed |
| M6 | Claim with no matching call | UNVERIFIABLE incomplete; `isError:false` |
| M7 | `input_required` then a retry with a new id; a `task` result; a cancelled call | one ok call for the MRTR pair; the other two pending; claims on them UNVERIFIABLE |
| M8 | Client EOF; upstream exits 3; upstream writes to stderr | upstream stdin closed; proxy returns 3; stderr passed through |

## 12. Website (agent W)
Add one section, "In your framework", after "Who runs it, and when?", with a tab per item below. Each snippet must be copied from, and kept equal to, the corresponding `examples/` file's marked region, and must use only names defined in §7–§9. No snippet may show `pip install withsay` or `npm install withsay` as if published: until release the install line is `pip install ./clients/python` / `npm install ./clients/typescript`.

| Tab | Must show (≤ 12 lines) | Caption |
| --- | --- | --- |
| Start | `withsay init --harness none` and `withsay serve` | "One local daemon. No credentials, no model." |
| Claude Agent SDK | `ClaudeAgentOptions(hooks=withsay_hooks(), mcp_servers={"withsay": report_completion_server()})` | "The same Stop gate as the Claude Code plugin." |
| LangChain `create_agent` · Deep Agents | `create_agent(model, tools, middleware=[WithsayMiddleware()])` and the `create_deep_agent` line | "One middleware: gate, errata, write-back refusal. Hand-built LangGraph graphs call the client directly." |
| OpenAI Agents SDK | `Agent(…, tools=[…, report_completion], output_guardrails=[withsay_guardrail()], instructions=with_errata(BASE))` and `await run_verified(agent, msg)` | "The guardrail trips; `run_verified` sends the agent back." |
| Google ADK | `App(name=…, root_agent=verified_loop(worker), plugins=[WithsayPlugin()])` | "Plugin plus loop gate." |
| MCP | the `mcpServers` JSON of §9.1 | "Advisory: checks only what goes through the proxy." |
| Any code | `Client().witness(claims=[…], trace=…)` and the printed `verdict`/`reason` | — |

Required copy, verbatim in meaning: (1) "Tier 0 compares the agent's structured claims with its own tool calls. It needs no credentials and uses no model." (2) "At tier 0, VERIFIED means consistent with the run's own tool calls. It is not an observation of the world; a tool that reports success falsely passes." (3) "UNVERIFIABLE claims are never struck." (4) the three tier-0 catches in plain words: claimed a write but only read; claimed success after a tool error; claimed N sources but fetched fewer. Do not use "any agent"; use "coding agents and agent frameworks". No compliance claims. TypeScript variants may be shown as a language toggle where an adapter exists (not ADK).

## 13. Out of scope this round
OTel ingest and emission (F17); memory connectors and Deep Agents backend strikes (F18); MCP Streamable HTTP; an ADK `Workflow` gate; ADK TypeScript; Microsoft Agent Framework, CrewAI and the other frameworks in the report's table; tier-1 probes for `action.*` claims (the custom-probe protocol is not wired to them yet); auto-spawning the daemon from clients; a `require_report` policy that forces the tool call; publishing to PyPI, npm or crates.io; everything in F19.
