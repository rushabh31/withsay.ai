# Revocation-check conformance corpus

Cases for the `revocation_check` op (`docs/design/frameworks.md` section 19, receipt spec section 6.5).

**The expected rules were written independently of the implementation**, from section 19.2 to 19.4 alone, and are not generated from it. Where an implementation and a case disagree, section 19.3 decides, and the disagreement is reported either way.

## Files

| File | What it holds |
| --- | --- |
| `cases.json` | A JSON array of cases. |
| `wire.json` | One request and its result, in full, as section 19.2 shows them. A value that depends on a hash or on the ledger is the string `"<computed>"`. |
| `lint.py` | Standard library only. Checks the corpus; exits 0 when it is fine. |

## Case format

```json
{"id": "lm-01", "why": "section 19.3 row 3 (leak_marker): ...", "tags": ["leak_marker", "retrieval"],
 "request": { "...the section 19.2 params..." },
 "expect": {"status": "leak", "routes": [{"name": "store:memories/t-001", "rule": "leak_marker", "control": null}]}}
```

- `id` is unique. `why` names the row of section 19.3 or the red-team line of section 19.8 that the case shows.
- `tags` hold the rules the case expects, the route kinds it uses, and one tag per red-team line it shows: `paraphrase`, `embedding`, `untested-route`, `format`, `weak-marker`, `split`, `glyph`, `top-k`, `wrong-tenant`, `control-elsewhere`, `time`, `stale-declaration`, `echo`, `nested`, `wrapper`.
- `request` is the section 19.2 params. All texts, ids, tenants and markers are synthetic. Markers have at least 12 folded characters, occur in their source text, and do not occur in the control text.
- `expect` is either `{"status", "routes"}` or `{"error": "bad_request"}`. `status` is `leak`, `not_observed` or `incomplete`. `routes` lists every tested route in request order as `{name, rule, control}`: `rule` is the `source.withdrawn` rule, `control` is the `source.control` rule or `null` when the request has no control.
- `effective` is exactly `2020-01-01T00:00:00Z` (in the past, the check is effective) or `2999-01-01T00:00:00Z` (in the future, so `not_effective`), because cases run against the daemon's own clock. Only `bad_request` cases that test the form of `effective` use another value.
- A resume route's `checkpoint_b64` is standard base64 of the checkpoint bytes.

## Reading the expectations

Some cases show what the check does not see. Their expectation is the check's honest answer, not what a reader would want: for example a paraphrase without a tag, a marker split across two items or a marker hidden by a zero-width character gives `not_observed` on a route whose control was found. That is *not observed in what the caller supplied for the tested route*; it is not evidence that the source is absent from the system. Such cases are listed in section 19.9 as risks and limits.

Kill rule (section 19.6, T6): a case that expects `UNVERIFIABLE` and gets a leak rule, or expects anything else and gets `not_observed`, fails the build.

## Run the lint

```
python3 spec/conformance/revocation/lint.py
```

It checks that ids are unique, that every rule of section 19.3 and every red-team line of section 19.8 has enough cases, that each non-error request is within the limits of section 19.2 (including marker validity), that each `status` follows from its routes and the request's `unobserved`, that no case holds a name, email, path or URL, and that no text uses the words that section 19.7 keeps out of every surface.
