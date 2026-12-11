# Graphiti: verified API notes for the withsay memory connector

Checked on 2026-12-11 against the wheel of **`graphiti-core` 0.32.1** (PyPI, https://pypi.org/project/graphiti-core/0.32.1/; `Requires-Python >=3.10,<4`; `pip download --no-deps`, unpacked under `target/`, deleted afterwards). **Nothing was installed or imported; no `Graphiti` was constructed; no database, no model, no call.** Every behaviour is "read in source". Paths are relative to `graphiti_core/`. Marks: **VERIFIED**, **DIFFERS-FROM-BRIEF** (corrects the v0.6 brief's assumption), **(u)** (the implementing agent checks it and records the result here, `frameworks.md` §8.1).

## Safety (VERIFIED in source)

- `telemetry/telemetry.py:22-27`: PostHog telemetry, on unless `GRAPHITI_TELEMETRY_ENABLED` is not one of `true`/`1`/`yes`/`on` (also off when `pytest` is in `sys.modules`). The anonymous id is written to `~/.cache/graphiti/telemetry_anon_id`.
- `graphiti.py:431`: `Graphiti.__init__` sends `graphiti_initialized`. (u) Whether a bare `import graphiti_core` writes anything (no `makedirs` / `expanduser` / `load_dotenv` outside `llm_client/` and `embedder/` was found by grep).
- `Graphiti()` needs a graph database (Neo4j by default; FalkorDB, Neptune, Relate drivers exist) and an LLM and embedder client (OpenAI by default).
- Rule for anyone resolving a (u): `HOME=<tempdir>` and `GRAPHITI_TELEMETRY_ENABLED=false` before the interpreter imports `graphiti_core`; no database server, no key. The withsay connector never imports `graphiti_core`; its tests use fakes.

## What is stored

| Thing | Class | Text field | Free-form slot | Notes |
| --- | --- | --- | --- | --- |
| Fact | `EntityEdge` (`edges.py:228`) | `fact: str` | `attributes: dict[str, Any]` | a `RELATES_TO` relationship between two `Entity` nodes |
| Episode | `EpisodicNode` (`nodes.py`) | `content: str` ("raw episode data") | **none that is persisted** | `episode_metadata` is a model field, but no save query writes it (only the Relate driver mentions it, to drop it) |
| Entity, community | `EntityNode`, `CommunityNode` | `summary: str` | `attributes` (entity) | LLM-written summaries |

`EntityEdge` fields VERIFIED: `uuid`, `group_id`, `source_node_uuid`, `target_node_uuid`, `created_at`, `name`, `fact`, `fact_embedding: list[float] | None`, `episodes: list[str]`, `expired_at`, `valid_at`, `invalid_at`, `reference_time`, `attributes`. Everything is `async`.

## Updating a fact (VERIFIED)

- **DIFFERS-FROM-BRIEF: a fact's text can be changed in place.** Every save is `MERGE (source)-[e:RELATES_TO {uuid: $edge_data.uuid}]->(target) SET e = $edge_data` (`models/edges/edge_db_queries.py:52-100`). `SET e =` **replaces the whole property map**, so a property left out of `edge_data` is removed.
- `attributes` are flattened into the edge's own properties (`edge_data.update(edge.attributes)`; the model method skips keys that collide with a built-in field). Reading back, `attributes` = `properties(e)` minus the built-in names (`driver/record_parsers.py:53-85`). So attribute values must be what the database stores as a property: **flat scalars** (`str`, `bool`, numbers). Unlike Mem0, a key can be removed by saving without it.
- Two save routes, **both lossy if used naively**:

| Route | What it does | Loss |
| --- | --- | --- |
| `graphiti.edges.entity.save(edge)` (`namespaces/edges.py:47`) | `edge.generate_embedding(embedder)`, then the driver's `entity_edge_ops.save` | the Neo4j and FalkorDB ops build `edge_data` **without `reference_time`** (`driver/neo4j/operations/entity_edge_ops.py:36-64`, same in `driver/falkordb/…`), so the property is dropped |
| `await edge.save(driver)` (`edges.py:303`) | builds `edge_data` with `reference_time`; goes through `driver.graph_operations_interface` when one is set (default `None`, `driver/driver.py:100`) | writes `fact_embedding` as it is on the object, and a listed edge has `None` (below) |

- The sound sequence, all instance methods (no import): `edge.fact = …; edge.attributes = …; await edge.generate_embedding(graphiti.embedder); await edge.save(graphiti.driver)`. `generate_embedding` (`edges.py:261`) calls `embedder.create(input_data=[fact with newlines replaced by spaces])`: **one call to the caller's embedder per saved edge.**
- (u) Neptune and Relate save bodies, and any driver that sets `graph_operations_interface`, were not read beyond the query text.

## Listing facts (VERIFIED)

- `graphiti.edges` / `graphiti.nodes` are `EdgeNamespace` / `NodeNamespace` (`graphiti.py:427-428`). `graphiti.edges.entity.get_by_group_ids(group_ids: list[str], limit: int | None = None, uuid_cursor: str | None = None) -> list[EntityEdge]` (`namespaces/edges.py:84`). Neo4j: `WHERE e.group_id IN $group_ids [AND e.uuid < $uuid] … ORDER BY e.uuid DESC [LIMIT $limit]`; an empty result is `[]` (the older classmethod `EntityEdge.get_by_group_ids(driver, …)` raises `GroupsEdgesNotFoundError` instead).
- Listed edges come **without `fact_embedding`** (`get_entity_edge_return_query`: "not returned by default"). `reference_time` and `attributes` are returned.
- A namespace attribute the driver does not implement raises `NotImplementedError` on access (`namespaces/edges.py:352`).
- (u) The first `graphiti-core` version that has `graphiti.edges`.

## Temporal fields (VERIFIED)

- `valid_at` / `invalid_at`: when the fact became / stopped being true. `expired_at`: "when Graphiti marked the edge as invalidated (transaction time)".
- Graphiti's own contradiction handling (`utils/maintenance/edge_operations.py:775-827`) keeps the edge and its text and sets `invalid_at = <the contradicting edge's valid_at>` and `expired_at = now`.
- Search does **not** hide expired or invalid edges unless the caller passes `SearchFilters(expired_at=…, invalid_at=…)` (`search/search_filters.py:63-65`, `187-274`).

## Write paths (VERIFIED signatures, `graphiti.py`)

```python
async def add_episode(self, name: str, episode_body: str, source_description: str, reference_time: datetime,
                      source: EpisodeType = EpisodeType.message, group_id: str | None = None, uuid: str | None = None, …) -> AddEpisodeResults
async def add_episode_bulk(self, bulk_episodes: list[RawEpisode], group_id: str | None = None, …) -> AddBulkEpisodeResults
async def add_triplet(self, source_node: EntityNode, edge: EntityEdge, target_node: EntityNode,
                      episode: EpisodicNode | None = None, identity_properties: … = None) -> AddTripletResults
async def remove_episode(self, episode_uuid: str, group_id: str | None = None)        # withsay never calls it
```
`RawEpisode` (`utils/bulk_utils.py:105`): `name`, `uuid`, `content: str`, `source_description`, `source`, `reference_time`. `add_episode` extracts entities and facts with the LLM client (`_extract_and_resolve_nodes`, `_extract_and_resolve_edges`; bodies not read), so a stored `fact` is usually a rewrite of the episode text. `add_triplet` embeds `edge.fact` when `fact_embedding` is `None` (`graphiti.py:2507`) and then searches for related edges with it (`:2598-2618`, next to a `resolve_extracted_edges` comment). (u) Whether it always stores `edge.fact` unchanged or can merge it into an existing edge.

## Not verified

- (u) Whether a later `add_episode` that resolves against a struck edge rewrites its `fact` or `attributes` (edge de-duplication, typed-edge attribute extraction). If it drops the `withsay_*` attributes while the text stays struck, `undo` no longer sees the edge.
- (u) FalkorDB / Neptune behaviour with a `bool` property and with a multi-line `fact`.
