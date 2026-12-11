# Mem0: verified API notes for the withsay memory connector

Checked on 2026-12-11 against the installed source of **`mem0ai` 2.2.1** (PyPI; `Requires-Python >=3.10,<4.0`; CPython 3.12; env `target/py-mem0`) and the docs page https://docs.mem0.ai/core-concepts/memory-operations/update (fetched the same day). Signatures were read with `inspect.signature`; bodies were read in the source. **No `Memory` or `MemoryClient` was instantiated, no API key was used, no call was made** (the only network traffic was the package install), so every behaviour below is "read in source", not "ran". Marks:

- **VERIFIED**: confirmed in the installed source (path given) or the cited docs page.
- **DIFFERS-FROM-REPORT**: corrects `docs/source/expansion-report.md`.
- **(u)**: not verified; the implementing agent must check it and record the result here (`frameworks.md` §8.1).

Source paths are relative to `target/py-mem0/lib/python3.12/site-packages/mem0/`.

## Safety: importing `mem0` has side effects (VERIFIED)

- `memory/setup.py:11-12` and `configs/base.py:13` run at import: `mem0_dir = os.environ.get("MEM0_DIR") or ~/.mem0`, then `os.makedirs(mem0_dir)`; a `config.json` holding a `user_id` is written there (observed on 2026-12-11). **`import mem0` alone creates `~/.mem0/config.json` in the real HOME.**
- `memory/telemetry.py:14`: telemetry is on unless `MEM0_TELEMETRY` is `false`/`0`/`no`. Every method calls `capture_event(...)`.
- `Memory()` with the default config needs an OpenAI key (LLM + embedder) and a local Qdrant path (`/tmp/qdrant`), and opens `~/.mem0/history.db`.
- Rule for anyone verifying a (u) below: set `MEM0_DIR=<tempdir>` and `MEM0_TELEMETRY=false` **before** the interpreter imports `mem0`. The withsay connector itself never imports `mem0` (it duck-types the object it is given), and its tests use fakes.

## Classes

`from mem0 import Memory, MemoryClient, AsyncMemory, AsyncMemoryClient` all import. `Memory` = open-source, in-process (`memory/main.py`). `MemoryClient` = hosted platform over HTTP (`client/main.py`; needs `api_key`).

## `Memory` (OSS), VERIFIED signatures

```python
add(self, messages, *, user_id=None, agent_id=None, run_id=None, metadata=None, timestamp=None,
    expiration_date=None, infer=True, memory_type=None, prompt=None)
search(self, query, *, top_k=20, filters=None, threshold=0.1, rerank=False, explain=False,
       reference_date=None, show_expired=False, **kwargs)
get(self, memory_id)
get_all(self, *, filters=None, top_k=20, show_expired=False, **kwargs)
update(self, memory_id, text=None, metadata=None, expiration_date=<unset>, data=None)
delete(self, memory_id)
delete_all(self, user_id=None, agent_id=None, run_id=None)
history(self, memory_id)
reset(self)
```

- **`add`**: `messages` may be a `str` (wrapped as one user message), a `dict`, or a `list[dict]` of `{"role","content"}`; anything else raises. One of `user_id`/`agent_id`/`run_id` is required. Returns `{"results":[{"id","memory","event":"ADD"}, …]}`. With `infer=True` (default) an LLM extracts and rewrites facts, so the stored text is not the input text; with `infer=False` each non-system message is stored verbatim.
- **`get_all`**: `filters` **must** contain at least one of `user_id`, `agent_id`, `run_id`, else `ValueError`; passing those as top-level kwargs is rejected. **`top_k` defaults to 20**: a bare `get_all` is not "all". `_validate_search_params` (`memory/main.py:212`) only requires a non-negative `int` (not `bool`); there is no upper bound in `Memory` itself. (u): whether a given vector store caps the limit below what is asked. Returns `{"results":[item, …]}`.
- **`search`**: same filter rule; returns `{"results":[…]}` (items also carry `score`).
- **Item shape** (`get`, `get_all`): `{"id","memory","hash","created_at","updated_at"}` plus the promoted keys present (`user_id`, `agent_id`, `run_id`, `actor_id`, `role`, `attributed_to`, `expiration_date`), plus **`"metadata": {…}` only when the payload has other keys** (the key is absent otherwise). `get` returns `None` for an unknown id.
- **`update`**: needs at least one of `text`, `metadata`, `expiration_date` (else `ValueError`); `data` is a deprecated alias of `text`. In `_update_memory` (`memory/main.py`): unknown id → `ValueError`; **metadata is merged**, not replaced (`new_metadata = deepcopy(existing.payload); new_metadata.update(clean)`), so a key can be overwritten but **cannot be removed**; identity keys in `metadata` are ignored; `created_at` is kept, `updated_at` set; the text is re-embedded; a history row `UPDATE` with `old_memory`/`new_memory` is written; entities are re-linked when the text changed. Returns `{"message": "Memory updated successfully!"}`. A metadata-only update keeps the text (docs page, and `data = prev_value` in source).
- **`delete`**: removes the vector and writes a `DELETE` history row; the memory disappears from `get_all`/`search`. **withsay never calls it.**
- **`history`**: list of `{"id","memory_id","old_memory","new_memory","event","created_at","updated_at","is_deleted","actor_id","role"}` (`memory/storage.py`), events `ADD`/`UPDATE`/`DELETE`.
- **DIFFERS-FROM-REPORT** (wording only): the report's "strike by UPDATE with a `withsay_struck` metadata flag" works as stated on OSS; note that the flag can later be set to `False` but never deleted.

## `MemoryClient` (platform), VERIFIED signatures

```python
add(self, messages, options: AddMemoryOptions | None = None, **kwargs) -> dict
search(self, query, options: SearchMemoryOptions | None = None, **kwargs) -> dict
get(self, memory_id) -> dict
get_all(self, options: GetAllMemoryOptions | None = None, **kwargs) -> dict
update(self, memory_id, options: UpdateMemoryOptions | None = None, **kwargs) -> dict
delete(self, memory_id, delete_linked=False) -> dict
history(self, memory_id) -> list[dict]
batch_update(self, memories: list[dict]) -> dict
```

- Options are pydantic models (`client/types.py`); every field may also be passed as a keyword. `UpdateMemoryOptions`: `text`, `metadata`, `timestamp`, `expiration_date`. So **`update(memory_id, text=…, metadata=…)` is valid on both classes.**
- Identity fields go inside `filters` ("the v3 API does not accept them at the top level"); `get_all`/`search` raise `ValueError` on top-level `user_id` etc. So **`get_all(filters={…})` is valid on both classes.**
- `get_all` is **paginated**: accepts `page`, `page_size`; docstring return shape `{"count", "next", "previous", "results":[…]}`. Endpoints: `POST /v3/memories/`, `PUT /v1/memories/{id}/`, `GET /v1/memories/{id}/history/`.
- Docs page: "Immutable memories must be deleted and re-added instead of updated." (So an update can be refused.)
- (u) Platform item shape (assumed `id`, `memory`, `metadata` as in OSS).
- (u) The platform's largest accepted `page_size` (the connector asks for 100) and that `next` is falsy on the last page.
- (u) Whether a platform `update(metadata=…)` merges or replaces metadata. The connector sends the full merged dict, which is right either way.
- (u) The error type a platform update raises for an immutable or deleted memory (the connector catches `Exception` and reports it).
- (u) Whether the platform accepts metadata values of `None`/`False` and nested values; the connector writes only flat string/bool keys.
- (u) "Dream" consolidation (report, citation 72–73): merges/supersessions do not appear in `history`. Not visible in the client source; if it rewrites a struck memory the marker can be lost. Re-running the strike is the mitigation.

## TypeScript (`mem0ai`, `mem0ai/oss`): not installed, (u)

Docs page only: `import { Memory } from "mem0ai/oss"`; `await memory.update(id, { text, metadata, expirationDate })`; a bare string is shorthand for `{ text }`. `getAll`/`add` shapes were not checked. No TypeScript connector this round.
