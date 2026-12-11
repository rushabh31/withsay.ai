"""Graphiti connector (frameworks.md §15.4): strike facts that repeat an active erratum, undo, refuse write-back.

Duck-typed and async: written for `graphiti_core.Graphiti` 0.32.1 as read in its source (Neo4j and FalkorDB save
paths; tested against fakes only) and never imports `graphiti_core`. A fact (`EntityEdge.fact`) matches when the
daemon's `reasserts` finds an active erratum in its text. The text is rewritten in place on the same edge; nothing
is deleted or invalidated.

Each write is `edge.generate_embedding(graphiti.embedder)` then `edge.save(graphiti.driver)`: the namespace's
`graphiti.edges.entity.save` drops `reference_time`, and a bare `edge.save` on a listed edge stores a null embedding.

Limits:
1. Episodes and entity / community summaries are not struck: an episode has no persisted slot to keep the original
   in. `retrieve_episodes` and episode search still return the claim.
2. `add_episode` lets an LLM rewrite the text into facts, so a stored fact is often a paraphrase that `reasserts`
   does not match. The strike catches facts that kept the claim's wording, such as those given to `add_triplet`.
3. Every struck or restored edge costs one call to the caller's embedder (withsay itself calls no model). The
   embedding is recomputed on undo, equal to the old one only if the embedder is deterministic.
4. A later `add_episode` may resolve against a struck edge and rewrite it or drop its attributes: re-run `strike`.
   An edge whose flags were dropped is no longer seen by `undo`.
5. `graphiti.edges.entity.save` and `graphiti.add_*` called directly are not guarded; only the connector's are.
6. Temporal fields (`valid_at`, `invalid_at`, `expired_at`, `reference_time`) are left as read: a struck fact is not
   expired, so search keeps returning it with the marker. Filter on the `withsay_struck` attribute to hide it.
7. A strike is not a ledger receipt and `policy.strike` is not consulted (`apply=True` is the caller's consent);
   errata with hashed excerpts never match; a fact restating two errata is struck under one, so withdrawing it lets
   `undo` restore text that still restates the other until the next `strike`; struck facts stay retrievable.
8. Not atomic. Just before each save the edge is read again (`graphiti.edges.entity.get_by_uuids`) and skipped as
   `"changed"` if any field the save writes back differs from the scan; a write landing between that read and the
   save (`SET e = $edge_data` replaces the whole map) is still lost.
"""

from __future__ import annotations

from collections.abc import Iterable
from typing import Any

from ._proto import WithsayError
from ._strike import (
    META_ERRATUM,
    META_ORIGINAL,
    META_RECEIPT,
    META_STRUCK,
    Change,
    Report,
    WithsayStruck,
    intact,
    restored_meta,
    struck_meta,
    struck_text,
)
from .client import AsyncClient, fail_open

TESTED_WITH = "fakes of graphiti-core 0.32.1 (read from source)"
PAGE_SIZE = 100  # get_by_group_ids page size
WATCHED = ("fact", "episodes", "valid_at", "invalid_at", "expired_at", "reference_time", "name")  # + attributes


class GraphitiConnector:
    """Strike, undo and write-back refusal for the facts of some Graphiti `group_ids` and one withsay `session`.

    `group_ids` (required, non-empty) bounds what a strike can touch. `session` is the withsay session whose errata
    apply; `None` means every active erratum of the ledger root. `limit` bounds a scan; `strict` makes the guarded
    `add_*` methods raise on a daemon failure instead of failing open.
    """

    def __init__(
        self,
        graphiti: Any,
        *,
        group_ids: list[str],
        session: str | None,
        client: AsyncClient | None = None,
        limit: int = 10_000,
        strict: bool = False,
    ) -> None:
        if not group_ids:
            raise ValueError("group_ids must name at least one group")
        if limit < 1:
            raise ValueError("limit must be at least 1")
        self.graphiti = graphiti
        self.group_ids = list(group_ids)
        self.session = session
        self.client = client or AsyncClient()
        self.limit = limit
        self.strict = strict

    async def strike(self, *, apply: bool = False) -> Report:
        """Mark every fact that repeats an active erratum. A dry run (`apply=False`) only reports.

        Never deletes or expires an edge. Raises on a daemon failure; an edge whose write raises is reported skipped.
        """
        edges, scanned, complete = await self._scan()
        changes: list[Change] = []
        for edge in edges:
            text, meta = edge.fact, dict(edge.attributes or {})
            if intact(text, meta):  # already struck; a struck fact rewritten since is checked again
                continue
            e = await self.client.reasserts(text, self.session)
            if e is None:
                continue
            after = struck_text(text, e)
            skipped = await self._write(edge, after, struck_meta(meta, text, e)) if apply else None
            changes.append(Change(str(edge.uuid), e.erratum_id, e.receipt, text, after, apply and skipped is None,
                                  skipped))  # fmt: skip
        return Report(tuple(changes), scanned, complete)

    async def undo(self, erratum_id: str | None = None) -> Report:
        """Restore struck facts byte-identical and set the flag false.

        With `erratum_id`, those struck under it; without, those whose erratum is no longer active. A fact changed
        since the strike is skipped as `"changed"`. Raises on a daemon failure.
        """
        edges, scanned, complete = await self._scan()
        struck = [(edge, dict(edge.attributes or {})) for edge in edges]
        struck = [(edge, meta) for edge, meta in struck if meta.get(META_STRUCK) is True]
        if erratum_id is not None:
            struck = [(edge, meta) for edge, meta in struck if meta.get(META_ERRATUM) == erratum_id]
        else:
            active = {e.erratum_id for e in (await self.client.errata(None)).items}
            # A non-str erratum (possibly unhashable) is a candidate and is reported "changed" below, as intact() fails.
            struck = [
                (ed, m) for ed, m in struck if not isinstance(m.get(META_ERRATUM), str) or m[META_ERRATUM] not in active
            ]
        changes: list[Change] = []
        for edge, meta in struck:
            text, eid, original = edge.fact, str(meta.get(META_ERRATUM)), meta.get(META_ORIGINAL)
            receipt = str(meta.get(META_RECEIPT) or "")
            if not isinstance(original, str) or not intact(text, meta):
                changes.append(Change(str(edge.uuid), eid, receipt, text, text, False, "changed"))
                continue
            skipped = await self._write(edge, original, restored_meta(meta))
            changes.append(Change(str(edge.uuid), eid, receipt, text, original, skipped is None, skipped))
        return Report(tuple(changes), scanned, complete)

    async def add_episode(self, *args: Any, **kwargs: Any) -> Any:
        """`graphiti.add_episode(...)`, refused with `WithsayStruck` when `episode_body` re-asserts an erratum."""
        body = kwargs["episode_body"] if "episode_body" in kwargs else args[1] if len(args) > 1 else None
        await self._refuse([body])
        return await self.graphiti.add_episode(*args, **kwargs)

    async def add_episode_bulk(self, bulk_episodes: Any, **kwargs: Any) -> Any:
        """`graphiti.add_episode_bulk(...)`, refused when any episode's `content` re-asserts an erratum."""
        await self._refuse([getattr(ep, "content", None) for ep in bulk_episodes])
        return await self.graphiti.add_episode_bulk(bulk_episodes, **kwargs)

    async def add_triplet(self, source_node: Any, edge: Any, target_node: Any, **kwargs: Any) -> Any:
        """`graphiti.add_triplet(...)`, refused when `edge.fact` re-asserts an erratum."""
        await self._refuse([getattr(edge, "fact", None)])
        return await self.graphiti.add_triplet(source_node, edge, target_node, **kwargs)

    async def _scan(self) -> tuple[list[Any], int, bool]:
        """Every edge with text among up to `limit` edges of the groups, the edge count, and whether that was all.

        All pages are read before the caller writes anything (§15.2)."""
        seen: list[Any] = []
        cursor: str | None = None
        while True:
            n = min(PAGE_SIZE, self.limit - len(seen))
            page = list(await self.graphiti.edges.entity.get_by_group_ids(self.group_ids, limit=n, uuid_cursor=cursor))
            seen += page[:n]
            if len(page) < n:
                complete = True
                break
            if len(seen) >= self.limit:
                complete = False
                break
            cursor = page[n - 1].uuid
        return [edge for edge in seen if isinstance(edge.fact, str) and edge.fact], len(seen), complete

    async def _write(self, edge: Any, text: str, meta: dict[str, Any]) -> str | None:
        """F38's route, nothing else assigned; `"changed"` when the edge moved since the scan; the error message
        (≤ 200 chars) when it raises."""
        try:
            read = _fields(edge)
            edge.fact = text
            edge.attributes = meta
            await edge.generate_embedding(self.graphiti.embedder)
            # Re-read after the embedder call: the save replaces the whole map and would revert a concurrent change.
            now = list(await self.graphiti.edges.entity.get_by_uuids([edge.uuid]))
            if len(now) != 1 or _fields(now[0]) != read:
                return "changed"
            await edge.save(self.graphiti.driver)
        except Exception as e:
            return (str(e) or type(e).__name__)[:200]
        return None

    async def _refuse(self, texts: Iterable[Any]) -> None:
        """§15.2's `refuse` over `AsyncClient`; non-`str` texts are not checked."""
        hit = None
        try:
            for text in texts:
                if isinstance(text, str) and (hit := await self.client.reasserts(text, self.session)) is not None:
                    break
        except WithsayError as e:
            fail_open(e, strict=self.strict)
        if hit is not None:
            raise WithsayStruck(hit)


def _fields(edge: Any) -> tuple[Any, ...]:
    """What a save writes back as read: the watched fields and the attributes."""
    return (*(getattr(edge, k) for k in WATCHED), dict(edge.attributes or {}))


__all__ = [
    "META_ERRATUM",
    "META_ORIGINAL",
    "META_RECEIPT",
    "META_STRUCK",
    "TESTED_WITH",
    "Change",
    "GraphitiConnector",
    "Report",
    "WithsayStruck",
]
