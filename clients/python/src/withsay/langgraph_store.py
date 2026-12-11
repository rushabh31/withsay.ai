"""LangGraph Store connector (frameworks.md §15.5, F39): strike stored items that repeat an active erratum, undo,
refuse write-back.

Duck-typed over any `langgraph.store.base.BaseStore` through its sync methods (tested with langgraph-checkpoint
4.3.2) and never imports `langgraph`. An item's value is a free-form dict, so the caller names where the memory text
is (`text_key`: a top-level key, or a dotted path through nested dicts); the four `withsay_*` flags are written at
the top level of the value. An item matches when the daemon's `reasserts` finds an active erratum in its text.

Limits:
0. While an item is struck, its value carries the original claim under `withsay_original` (F39 d): render
   `text_key` to the model, not the whole value, and give an indexed store an explicit field list so the flags
   are not embedded. On a store with an index, each connector `put` re-embeds the item through the store's own
   embedder; withsay calls no model.
1. Only `LangGraphStoreConnector.put` is guarded: `store.put` / `aput` / `batch` called directly, and the store
   handed to a graph (`compile(store=...)`), are not (F39 c).
2. A re-`put` cannot reproduce the `index` an item was first stored with: every connector write uses the
   connector's `index` (F39 b). Every connector `put` omits `ttl`, which means the store's default TTL: on a store
   with a default TTL, an item stored with `ttl=None` (never expires) gets that default on a strike or undo, and the
   store may later delete it. Do not strike on a store configured with a TTL until you have checked this for it.
3. Sync only: `asearch` / `aput` are not used; calling this from inside a running event loop on an async-only store
   is untested. With `index=False`, `InMemoryStore` keeps the item's earlier vectors (read in its source).
4. The flags are ordinary value keys: they show up in `filter` matches and to anything that reads the value.
5. One `text_key` per connector; make one connector per value shape.
6. Struck items stay retrievable on purpose; a strike is not a ledger receipt (F32); errata with hashed excerpts
   never match; an item restating two errata is struck under one (§14.5 limits 3, 5, 6, 7).
7. Each write first re-reads the item with `store.get` and skips it as `"changed"` if it is gone or its value
   differs from the scan. `get` then `put` is not atomic: a write landing between the two is still overwritten.
"""

from __future__ import annotations

import copy
from collections.abc import Mapping
from dataclasses import dataclass
from typing import Any

from ._strike import (
    META_ERRATUM,
    META_ORIGINAL,
    META_RECEIPT,
    META_STRUCK,
    Change,
    Report,
    WithsayStruck,
    intact,
    refuse,
    restored_meta,
    struck_meta,
    struck_text,
)
from .client import Client

TESTED_WITH = "langgraph-checkpoint 4.3.2"
PAGE_SIZE = 100  # search page size; the store's default (10) is never relied on


@dataclass(frozen=True)
class _Item:
    namespace: tuple[str, ...]
    key: str
    value: dict[str, Any]
    text: str

    @property
    def id(self) -> str:
        return ".".join(self.namespace) + "/" + self.key


class LangGraphStoreConnector:
    """Strike, undo and write-back refusal for the items under one namespace prefix and one withsay `session`.

    `namespace` is a non-empty prefix and bounds what a strike can touch. `text_key` names the text in each value.
    `session` is the withsay session whose errata apply; `None` means every active erratum of the ledger root.
    `index` is passed as the fourth argument of every `put` the connector makes (`None` = the store's configured
    fields, `False` = not indexed, or a list of fields; with `False`, `InMemoryStore` keeps the item's earlier
    vectors, so a struck item is still found by a query matching the claim). `limit` bounds a scan; `strict` makes
    `put` raise instead of failing open.
    """

    def __init__(
        self,
        store: Any,
        *,
        namespace: tuple[str, ...],
        text_key: str,
        session: str | None,
        client: Client | None = None,
        index: Any = None,
        limit: int = 10_000,
        strict: bool = False,
    ) -> None:
        if not namespace:
            raise ValueError("namespace must be a non-empty prefix")
        if limit < 1:
            raise ValueError("limit must be at least 1")
        self.store = store
        self.namespace = tuple(namespace)
        self.text_key = text_key
        self.session = session
        self.client = client or Client()
        self.index = index
        self.limit = limit
        self.strict = strict
        self._path = text_key.split(".")

    def strike(self, *, apply: bool = False) -> Report:
        """Mark every item whose text repeats an active erratum. A dry run (`apply=False`) only reports.

        Never deletes. Raises on a daemon failure; an item whose write raises is reported as skipped, one changed
        since the scan as skipped `"changed"`.
        """
        items, scanned, complete = self._scan()
        changes: list[Change] = []
        for it in items:
            if intact(it.text, it.value):  # already struck; a struck item rewritten since is checked again
                continue
            e = self.client.reasserts(it.text, self.session)
            if e is None:
                continue
            after = struck_text(it.text, e)
            skipped = self._put(it, after, struck_meta({}, it.text, e)) if apply else None
            changes.append(Change(it.id, e.erratum_id, e.receipt, it.text, after, apply and skipped is None, skipped))
        return Report(tuple(changes), scanned, complete)

    def undo(self, erratum_id: str | None = None) -> Report:
        """Restore struck items' text byte-identical and set the flag false; the rest of the value is kept.

        With `erratum_id`, those struck under it; without, those whose erratum is no longer active. An item changed
        since the strike, or since the scan, is skipped as `"changed"`. Raises on a daemon failure.
        """
        items, scanned, complete = self._scan()
        struck = [it for it in items if it.value.get(META_STRUCK) is True]
        if erratum_id is not None:
            struck = [it for it in struck if it.value.get(META_ERRATUM) == erratum_id]
        else:
            active = {e.erratum_id for e in self.client.errata(None).items}
            # A non-str erratum (the value is agent-writable) is unhashable or foreign: kept, reported "changed" below.
            struck = [it for it in struck if not isinstance(e := it.value.get(META_ERRATUM), str) or e not in active]
        changes: list[Change] = []
        for it in struck:
            eid, original = str(it.value.get(META_ERRATUM)), it.value.get(META_ORIGINAL)
            receipt = str(it.value.get(META_RECEIPT) or "")
            if not isinstance(original, str) or not intact(it.text, it.value):
                changes.append(Change(it.id, eid, receipt, it.text, it.text, False, "changed"))
                continue
            skipped = self._put(it, original, restored_meta({}))
            changes.append(Change(it.id, eid, receipt, it.text, original, skipped is None, skipped))
        return Report(tuple(changes), scanned, complete)

    def put(self, namespace: tuple[str, ...], key: str, value: Any, *args: Any, **kwargs: Any) -> None:
        """`store.put(namespace, key, value, *args, **kwargs)`, refused with `WithsayStruck` when the text at
        `text_key` re-asserts an erratum. The connector's `namespace` and `index` do not apply here.

        A daemon failure logs one warning per process and writes anyway, unless `strict`.
        """
        text = self._text(value)
        refuse(self.client, [text] if text is not None else [], self.session, strict=self.strict)
        self.store.put(namespace, key, value, *args, **kwargs)

    def _scan(self) -> tuple[list[_Item], int, bool]:
        """Every item with text among up to `limit` items under the prefix, the item count, and whether that was
        all of them. All pages are read before any write: a store may order by update time, and a write would
        shift the pages."""
        raw: list[Any] = []
        while True:
            n = min(PAGE_SIZE, self.limit - len(raw))
            page = list(self.store.search(self.namespace, limit=n, offset=len(raw)))[:n]
            raw += page
            if len(page) < n:
                complete = True
                break
            if len(raw) >= self.limit:
                complete = False
                break
        items = []
        for item in raw:
            text = self._text(item.value)
            if text is not None:
                items.append(_Item(tuple(item.namespace), str(item.key), item.value, text))
        return items, len(raw), complete

    def _text(self, value: Any) -> str | None:
        """The non-empty `str` at `text_key`, else None."""
        for k in self._path:
            if not isinstance(value, Mapping):
                return None
            value = value.get(k)
        return value if isinstance(value, str) and value else None

    def _with_text(self, value: dict[str, Any], text: str) -> dict[str, Any]:
        """A deep copy of `value` with `text` at `text_key`."""
        out = copy.deepcopy(value)
        node = out
        for k in self._path[:-1]:
            node = node[k]
        node[self._path[-1]] = text
        return out

    def _put(self, it: _Item, text: str, flags: dict[str, Any]) -> str | None:
        """`store.put` of a copy of the value with `text` at `text_key` and `flags` at the top level, with the
        connector's `index` and never `ttl`, only if `store.get` still returns the value scanned (else `"changed"`);
        the error message (≤ 200 chars) if building, reading or writing raises."""
        try:
            value = {**self._with_text(it.value, text), **flags}
            now = self.store.get(it.namespace, it.key)
            if now is None or now.value != it.value:
                return "changed"
            self.store.put(it.namespace, it.key, value, self.index)
        except Exception as e:
            return (str(e) or type(e).__name__)[:200]
        return None


__all__ = [
    "META_ERRATUM",
    "META_ORIGINAL",
    "META_RECEIPT",
    "META_STRUCK",
    "TESTED_WITH",
    "Change",
    "LangGraphStoreConnector",
    "Report",
    "WithsayStruck",
]
