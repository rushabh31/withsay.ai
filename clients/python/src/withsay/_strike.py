"""Shared strike core of the memory connectors (frameworks.md §15.2): marker text, flags, write-back refusal.

Imports only the client core. Every connector strikes, undoes and refuses with these, so the marker is the same
byte for byte in every store and in both clients (`spec/conformance/strike/marker.json`).
"""

from __future__ import annotations

from collections.abc import Iterable, Mapping
from dataclasses import dataclass
from typing import Any

from ._proto import Erratum, WithsayError
from .client import Client, fail_open

META_STRUCK, META_ERRATUM, META_RECEIPT, META_ORIGINAL = (
    "withsay_struck",
    "withsay_erratum",
    "withsay_receipt",
    "withsay_original",
)


class WithsayStruck(WithsayError):
    """Raised by a connector's guarded write when the text re-asserts an active erratum; nothing was written."""

    def __init__(self, erratum: Erratum) -> None:
        super().__init__("struck", erratum.text)
        self.erratum = erratum


@dataclass(frozen=True)
class Change:
    id: str
    erratum_id: str
    receipt: str
    before: str
    after: str
    applied: bool
    skipped: str | None  # why the item was left as it was; None when applied or in a dry run


@dataclass(frozen=True)
class Report:
    changes: tuple[Change, ...]
    scanned: int
    complete: bool  # False when `limit` cut the scan


def struck_text(text: str, e: Erratum) -> str:
    """`contract.md` §9.1 marker form on every line, so the matcher no longer sees the claim."""
    hex12 = e.receipt.removeprefix("sha256:")[:12]
    reason = " ".join(e.reason.splitlines())
    lines = [f"STRUCK {e.erratum_id}: {line}" for line in text.splitlines()]
    return "\n".join([*lines, f"ERRATUM {e.erratum_id}: {reason}; receipt sha256:{hex12}…"])


def intact(text: str, meta: Mapping[str, Any]) -> bool:
    """Struck by withsay and unchanged since: exactly the marker lines of the stored original, then the erratum line.
    Anything added, removed or edited after the strike makes it False, so undo reports it as changed."""
    eid, original, receipt = meta.get(META_ERRATUM), meta.get(META_ORIGINAL), meta.get(META_RECEIPT)
    if meta.get(META_STRUCK) is not True or not all(isinstance(v, str) for v in (eid, original, receipt)):
        return False
    *body, last = text.split("\n")
    hex12 = str(receipt).removeprefix("sha256:")[:12]
    return (
        body == [f"STRUCK {eid}: {line}" for line in str(original).splitlines()]
        and last.startswith(f"ERRATUM {eid}: ")
        and last.endswith(f"; receipt sha256:{hex12}…")
    )


def struck_meta(meta: Mapping[str, Any], original: str, e: Erratum) -> dict[str, Any]:
    return {**meta, META_STRUCK: True, META_ERRATUM: e.erratum_id, META_RECEIPT: e.receipt, META_ORIGINAL: original}


def restored_meta(meta: Mapping[str, Any]) -> dict[str, Any]:
    """The flags stay as the trail; only the copy of the claim is cleared."""
    return {**meta, META_STRUCK: False, META_ORIGINAL: ""}


def refuse(client: Client, texts: Iterable[str], session: str | None, *, strict: bool) -> None:
    """Raise `WithsayStruck` for the first text that re-asserts an active erratum. A daemon failure fails open
    (one warning per process) unless `strict`."""
    hit = None
    try:
        for text in texts:
            if (hit := client.reasserts(text, session)) is not None:
                break
    except WithsayError as e:
        fail_open(e, strict=strict)
    if hit is not None:
        raise WithsayStruck(hit)


__all__ = [
    "META_ERRATUM",
    "META_ORIGINAL",
    "META_RECEIPT",
    "META_STRUCK",
    "Change",
    "Report",
    "WithsayStruck",
    "intact",
    "refuse",
    "restored_meta",
    "struck_meta",
    "struck_text",
]
