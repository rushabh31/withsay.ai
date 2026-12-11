"""Mem0 connector (frameworks.md §14.5): strike memories that repeat an active erratum, undo, refuse write-back.

Duck-typed: works with `mem0.Memory` and `mem0.MemoryClient` (sync, tested with mem0ai 2.2.1) and never imports
`mem0` (importing it writes `~/.mem0` and turns telemetry on). A memory matches when the daemon's `reasserts`
finds an active erratum in its text.

Limits:
1. The match is `reasserts` (exact or near-exact). With `infer=True` Mem0's LLM rewrites facts before storing them,
   so a paraphrase is caught neither by `add` nor by `strike`.
2. Mem0's own consolidation may rewrite a struck memory. Re-run `strike`; it is idempotent.
3. Struck memories stay retrievable on purpose: the model sees the marker next to the erratum.
4. `memory.update(...)` called directly is not guarded; only `Mem0Connector.add` is.
5. A strike here is not a ledger receipt (F32). The trail is Mem0's own `history()` plus the `withsay_*` metadata
   keys; `policy.strike` is not consulted, and `apply=True` is the caller's consent.
6. Errata whose excerpt is stored hashed (a hashing privacy setting) are never matched by `reasserts`.
7. A memory restating two errata is struck under one; withdrawing it lets `undo` restore text that still restates
   the other, until the next `strike`.
"""

from __future__ import annotations

from collections.abc import Iterator
from dataclasses import dataclass
from typing import Any

from ._proto import Erratum, WithsayError
from .client import Client, fail_open

TESTED_WITH = "mem0ai 2.2.1"
META_STRUCK, META_ERRATUM, META_RECEIPT, META_ORIGINAL = (
    "withsay_struck",
    "withsay_erratum",
    "withsay_receipt",
    "withsay_original",
)
PAGE_SIZE = 100  # platform get_all page size


class WithsayStruck(WithsayError):
    """Raised by `Mem0Connector.add` when the messages re-assert an active erratum; nothing was added."""

    def __init__(self, erratum: Erratum) -> None:
        super().__init__("struck", erratum.text)
        self.erratum = erratum


@dataclass(frozen=True)
class Mem0Change:
    memory_id: str
    erratum_id: str
    receipt: str
    before: str
    after: str
    applied: bool
    skipped: str | None  # why the memory was left as it was; None when applied or in a dry run


@dataclass(frozen=True)
class Mem0Report:
    changes: tuple[Mem0Change, ...]
    scanned: int
    complete: bool  # False when `limit` cut the scan


@dataclass(frozen=True)
class _Item:
    id: str
    text: str
    meta: dict[str, Any]


class Mem0Connector:
    """Strike, undo and write-back refusal for one Mem0 scope (`filters`) and one withsay `session`.

    `filters` is passed to Mem0 unchanged (Mem0 requires one of `user_id`, `agent_id`, `run_id` in it) and bounds
    what a strike can touch. `session` is the withsay session whose errata apply; `None` means every active erratum
    of the ledger root. `limit` bounds a scan; `strict` makes `add` raise instead of failing open.
    """

    def __init__(
        self,
        memory: Any,
        *,
        filters: dict[str, Any],
        session: str | None,
        client: Client | None = None,
        platform: bool | None = None,
        limit: int = 10_000,
        strict: bool = False,
    ) -> None:
        if limit < 1:
            raise ValueError("limit must be at least 1")
        self.memory = memory
        self.filters = filters
        self.session = session
        self.client = client or Client()
        self.platform = type(memory).__module__.startswith("mem0.client") if platform is None else platform
        self.limit = limit
        self.strict = strict

    def strike(self, *, apply: bool = False) -> Mem0Report:
        """Mark every memory that repeats an active erratum. A dry run (`apply=False`) only reports.

        Never deletes. Raises on a daemon failure; a memory whose `update` raises is reported as skipped.
        """
        items, scanned, complete = self._scan()
        changes: list[Mem0Change] = []
        for it in items:
            if _intact(it):  # already struck; a struck memory Mem0 rewrote since is checked again
                continue
            e = self.client.reasserts(it.text, self.session)
            if e is None:
                continue
            after = _struck_text(it.text, e)
            skipped = None
            if apply:
                meta = {**it.meta, META_STRUCK: True, META_ERRATUM: e.erratum_id, META_RECEIPT: e.receipt,
                        META_ORIGINAL: it.text}  # fmt: skip
                skipped = self._update(it.id, after, meta)
            applied = apply and skipped is None
            changes.append(Mem0Change(it.id, e.erratum_id, e.receipt, it.text, after, applied, skipped))
        return Mem0Report(tuple(changes), scanned, complete)

    def undo(self, erratum_id: str | None = None) -> Mem0Report:
        """Restore struck memories byte-identical and set the flag false.

        With `erratum_id`, those struck under it; without, those whose erratum is no longer active. A memory changed
        since the strike is skipped as `"changed"`. Raises on a daemon failure.
        """
        items, scanned, complete = self._scan()
        struck = [it for it in items if it.meta.get(META_STRUCK) is True]
        if erratum_id is not None:
            struck = [it for it in struck if it.meta.get(META_ERRATUM) == erratum_id]
        else:
            active = {e.erratum_id for e in self.client.errata(None).items}
            struck = [it for it in struck if it.meta.get(META_ERRATUM) not in active]
        changes: list[Mem0Change] = []
        for it in struck:
            eid, original = str(it.meta.get(META_ERRATUM)), it.meta.get(META_ORIGINAL)
            receipt = str(it.meta.get(META_RECEIPT) or "")
            if not isinstance(original, str) or not _intact(it):
                changes.append(Mem0Change(it.id, eid, receipt, it.text, it.text, False, "changed"))
                continue
            skipped = self._update(it.id, original, {**it.meta, META_STRUCK: False, META_ORIGINAL: ""})
            changes.append(Mem0Change(it.id, eid, receipt, it.text, original, skipped is None, skipped))
        return Mem0Report(tuple(changes), scanned, complete)

    def add(self, messages: Any, **kwargs: Any) -> Any:
        """`memory.add(messages, **kwargs)`, refused with `WithsayStruck` when a message re-asserts an erratum.

        A daemon failure logs one warning per process and adds anyway, unless `strict`.
        """
        hit = None
        try:
            for text in _texts(messages):
                if (hit := self.client.reasserts(text, self.session)) is not None:
                    break
        except WithsayError as e:
            fail_open(e, strict=self.strict)
        if hit is not None:
            raise WithsayStruck(hit)
        return self.memory.add(messages, **kwargs)

    def _scan(self) -> tuple[list[_Item], int, bool]:
        """The memories with text among up to `limit` items of the scope, the item count, and whether that was all
        of them. Never a bare `get_all`."""
        raw: list[Any] = []
        if not self.platform:
            raw += self.memory.get_all(filters=self.filters, top_k=self.limit)["results"]
            return _items(raw), len(raw), len(raw) < self.limit
        page = 1
        while True:
            res = self.memory.get_all(filters=self.filters, page=page, page_size=PAGE_SIZE)
            results = list(res.get("results") or [])
            raw += results
            if len(raw) >= self.limit:
                return _items(raw[: self.limit]), self.limit, False
            if not results or not res.get("next"):
                return _items(raw), len(raw), True
            page += 1

    def _update(self, memory_id: str, text: str, metadata: dict[str, Any]) -> str | None:
        """`memory.update`; the error message (≤ 200 chars) when it raises (immutable, deleted, network)."""
        try:
            self.memory.update(memory_id, text=text, metadata=metadata)
        except Exception as e:
            return (str(e) or type(e).__name__)[:200]
        return None


def _struck_text(text: str, e: Erratum) -> str:
    """`contract.md` §9.1 marker form on every line, so the matcher no longer sees the claim."""
    hex12 = e.receipt.removeprefix("sha256:")[:12]
    reason = " ".join(e.reason.splitlines())
    lines = [f"STRUCK {e.erratum_id}: {line}" for line in text.splitlines()]
    return "\n".join([*lines, f"ERRATUM {e.erratum_id}: {reason}; receipt sha256:{hex12}…"])


def _intact(it: _Item) -> bool:
    """Struck by withsay, and the marker is still where the strike put it."""
    return it.meta.get(META_STRUCK) is True and it.text.startswith(f"STRUCK {it.meta.get(META_ERRATUM)}: ")


def _items(raw: list[Any]) -> list[_Item]:
    out: list[_Item] = []
    for item in raw:
        text, meta = item.get("memory"), item.get("metadata") or {}
        if isinstance(text, str) and text:
            out.append(_Item(str(item["id"]), text, dict(meta)))
    return out


def _texts(messages: Any) -> Iterator[str]:
    """What Mem0 would store: a `str`, or the `content` of each non-system message (a `dict` or a `list`)."""
    if isinstance(messages, str):
        yield messages
        return
    for m in [messages] if isinstance(messages, dict) else messages if isinstance(messages, list) else []:
        if isinstance(m, dict) and m.get("role") != "system" and isinstance(m.get("content"), str):
            yield m["content"]


__all__ = [
    "META_ERRATUM",
    "META_ORIGINAL",
    "META_RECEIPT",
    "META_STRUCK",
    "TESTED_WITH",
    "Mem0Change",
    "Mem0Connector",
    "Mem0Report",
    "WithsayStruck",
]
