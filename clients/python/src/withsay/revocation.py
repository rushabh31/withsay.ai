"""Source revocation checks (frameworks.md §19, pilot).

The caller says a source was withdrawn, runs its own retrieval and passes in what came back (or the bytes of an
agent checkpoint); the daemon looks for the source's markers in exactly that and signs one receipt per route.
Nothing here calls a store, resumes an agent or swallows a daemon error (R17). A `Result` has no
success flag and no truth value on purpose: read `status`, `statement` and the per-route `rule`.

Standard library only; no store's package is imported.
"""

from __future__ import annotations

import base64
import json
from collections.abc import Callable, Iterable, Mapping, Sequence
from dataclasses import dataclass
from typing import Any

from ._proto import parse
from .client import AsyncClient, Client

# Route classes the pilot cannot see, in the order of §19.3. The same strings are in the Rust and TypeScript sides.
NEVER_OBSERVED: tuple[str, ...] = (
    "direct store reads that bypass the tested route",
    "vector similarity over embeddings of the withdrawn text",
    "paraphrased or summarised derivatives without a version tag",
    "caches, including prompt caches",
    "logs, traces and transcripts",
    "backups and snapshots not supplied",
    "fine-tuned or trained model weights",
    "other tenants, stores and namespaces",
    "delayed jobs and exports",
)


@dataclass(frozen=True)
class Source:
    """A source version is `(id, sha256)`: give the `text` (the daemon hashes it) or only its `sha256`."""

    id: str
    text: str | None = None
    sha256: str | None = None


@dataclass(frozen=True)
class Withdrawal:
    """The caller's declaration. Withsay keeps no registry of it; it is recorded inside each check receipt."""

    source: Source
    markers: Sequence[str]
    tenant: str
    effective: str  # RFC 3339 UTC, second precision, e.g. "2026-12-01T00:00:00Z"
    purpose: str | None = None
    by: str | None = None


@dataclass(frozen=True)
class Control:
    """A second, authorised source: found on the same route, it shows the route can see anything at all."""

    source: Source
    markers: Sequence[str]


@dataclass(frozen=True)
class RouteResult:
    kind: str
    name: str
    rule: str
    verdict: str
    reason: str
    claim_id: str
    receipt: str
    index: int
    hits: tuple[dict[str, Any], ...]
    control: dict[str, Any] | None
    raw: dict[str, Any]

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> RouteResult:
        return cls(
            kind=d["kind"], name=d["name"], rule=d["rule"], verdict=d["verdict"], reason=d["reason"],
            claim_id=d["claim_id"], receipt=d["receipt"], index=d["index"],
            hits=tuple(d.get("hits") or ()), control=d.get("control"), raw=d,
        )  # fmt: skip


@dataclass(frozen=True)
class Result:
    status: str  # "leak", "not_observed" or "incomplete"
    statement: str
    version: str
    routes: tuple[RouteResult, ...]
    unobserved: tuple[str, ...]
    never_observed: tuple[str, ...]
    raw: dict[str, Any]

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> Result:
        return cls(
            status=d["status"], statement=d["statement"], version=d["version"],
            routes=tuple(RouteResult.from_dict(r) for r in d["routes"]),
            unobserved=tuple(d.get("unobserved") or ()), never_observed=tuple(d.get("never_observed") or ()), raw=d,
        )  # fmt: skip


def retrieval_route(
    name: str,
    search: Callable[[str], Iterable[Any]],
    queries: Sequence[str],
    *,
    id: Callable[[Any], str],
    text: Callable[[Any], str | None],
    version: Callable[[Any], str | None] | None = None,
    complete: bool = False,
) -> dict[str, Any]:
    """Run the caller's own `search` once per query, in order, and shape what came back as a retrieval route.

    Results whose `text(...)` is not a `str` are skipped; the first result of a repeated id is kept. `complete` is
    the caller's vouch that every result of every query is here (not cut by a limit or a page); it is sent as
    given and defaults to false, so an absence decides nothing.
    """
    items: list[dict[str, Any]] = []
    seen: set[str] = set()
    for q in queries:
        for result in search(q):
            body = text(result)
            if not isinstance(body, str):
                continue
            item_id = id(result)
            if item_id in seen:
                continue
            seen.add(item_id)
            item: dict[str, Any] = {"id": item_id, "text": body}
            tag = version(result) if version is not None else None
            if tag is not None:
                item["source_version"] = tag
            items.append(item)
    return {"kind": "retrieval", "name": name, "queries": list(queries), "items": items, "complete": complete}


def resume_route(name: str, checkpoint: bytes | str | Mapping[str, Any] | Sequence[Any]) -> dict[str, Any]:
    """Shape an agent checkpoint as a resume route: `bytes` as they are, a `str` as UTF-8, else as JSON.

    A value JSON cannot hold raises `TypeError`: a `repr` in its place would hide the state from the scan.
    """
    if isinstance(checkpoint, bytes):
        raw = checkpoint
    elif isinstance(checkpoint, str):
        raw = checkpoint.encode("utf-8")
    else:
        raw = json.dumps(checkpoint, ensure_ascii=False).encode("utf-8")
    return {"kind": "resume", "name": name, "checkpoint_b64": base64.b64encode(raw).decode("ascii")}


def _source(s: Source) -> dict[str, Any]:
    d: dict[str, Any] = {"id": s.id}
    if s.text is not None:
        d["text"] = s.text
    if s.sha256 is not None:
        d["sha256"] = s.sha256
    return d


def _params(
    withdrawal: Withdrawal,
    routes: Sequence[Mapping[str, Any]],
    control: Control | None,
    unobserved: Sequence[str],
    session: str | None,
) -> dict[str, Any]:
    w: dict[str, Any] = {
        "source": _source(withdrawal.source), "markers": list(withdrawal.markers), "tenant": withdrawal.tenant,
    }  # fmt: skip
    if withdrawal.purpose is not None:
        w["purpose"] = withdrawal.purpose
    if withdrawal.by is not None:
        w["by"] = withdrawal.by
    w["effective"] = withdrawal.effective
    params: dict[str, Any] = {"withdrawal": w}
    if control is not None:
        params["control"] = {"source": _source(control.source), "markers": list(control.markers)}
    params["routes"] = [dict(r) for r in routes]
    params["unobserved"] = list(unobserved)
    params["context"] = {"harness": "sdk"} | ({"session": session} if session is not None else {})
    return params


def check(
    client: Client,
    withdrawal: Withdrawal,
    routes: Sequence[Mapping[str, Any]],
    *,
    control: Control | None = None,
    unobserved: Sequence[str] = (),
    session: str | None = None,
) -> Result:
    """Ask the daemon to check the routes. A daemon error or timeout propagates as `WithsayError` (R17)."""
    return parse(
        Result.from_dict, client.request("revocation_check", _params(withdrawal, routes, control, unobserved, session))
    )


async def acheck(
    client: AsyncClient,
    withdrawal: Withdrawal,
    routes: Sequence[Mapping[str, Any]],
    *,
    control: Control | None = None,
    unobserved: Sequence[str] = (),
    session: str | None = None,
) -> Result:
    """`check` for an `AsyncClient`."""
    raw = await client.request("revocation_check", _params(withdrawal, routes, control, unobserved, session))
    return parse(Result.from_dict, raw)
