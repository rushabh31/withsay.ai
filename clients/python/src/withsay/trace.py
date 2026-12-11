"""Session tool-trace recorder producing the normalised trace of frameworks.md §4.1."""

from __future__ import annotations

import contextlib
import json
import math
import threading
from typing import Any

MAX_STR = 4096
MAX_CALLS = 5000
# Leaves room under the 8 MiB request line for the final text and claims.
MAX_TRACE_BYTES = 6 * 1024 * 1024


class TraceRecorder:
    """Thread-safe recorder of one session's tool calls. `seq` follows start order."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._calls: dict[str, dict[str, Any]] = {}
        self._seq = 0
        self._partial = False

    def start(self, call_id: str, tool: str, args: Any, *, agent: str | None = None, effect: str | None = None) -> None:
        """Record a call as started. A repeated `call_id` is ignored."""
        if isinstance(args, (str, bytes)):
            with contextlib.suppress(ValueError):
                args = json.loads(args)
        args, cut = clean(args)
        with self._lock:
            if call_id in self._calls:
                return
            self._calls[call_id] = {
                "seq": self._seq, "tool": tool, "args": args, "result": None, "error": None, "effect": effect,
                "pending": True, "truncated": cut, "agent": agent, "id": call_id,
            }  # fmt: skip
            self._seq += 1

    def end(self, call_id: str, *, result: Any = None, error: str | None = None, pending: bool = False) -> None:
        """Record a call's outcome. An id never started means calls were missed: the trace becomes partial."""
        result, cut = clean(result)
        if error is not None and len(error) > MAX_STR:
            error, cut = error[:MAX_STR], True
        with self._lock:
            call = self._calls.get(call_id)
            if call is None:
                self._partial = True
                return
            call.update(result=result, error=error, pending=pending, truncated=call["truncated"] or cut)

    def mark_partial(self) -> None:
        with self._lock:
            self._partial = True

    def snapshot(self) -> dict[str, Any]:
        """The §4.1 trace. Calls never ended are pending; the oldest calls are dropped past the size limits."""
        with self._lock:
            calls = [dict(c) for c in self._calls.values()]
            partial = self._partial
        kept: list[dict[str, Any]] = []
        size = 0
        for c in reversed(calls[-MAX_CALLS:]):
            size += len(json.dumps(c, ensure_ascii=False).encode())
            if size > MAX_TRACE_BYTES:
                break
            kept.append(c)
        partial = partial or len(kept) < len(calls)
        return {"coverage": "partial" if partial else "full", "calls": kept[::-1]}


def clean(value: Any) -> tuple[Any, bool]:
    """A JSON-safe copy of `value` with every string cut to 4096 chars, and whether anything was cut."""
    cut = False

    def walk(x: Any) -> Any:
        nonlocal cut
        if isinstance(x, str):
            if len(x) > MAX_STR:
                cut = True
                return x[:MAX_STR]
            return x
        if x is None or isinstance(x, (bool, int)):
            return x
        if isinstance(x, float):
            return x if math.isfinite(x) else str(x)
        if isinstance(x, dict):
            return {str(k): walk(v) for k, v in x.items()}
        if isinstance(x, (list, tuple)):
            return [walk(v) for v in x]
        if isinstance(x, bytes):
            return walk(x.decode("utf-8", "replace"))
        if callable(getattr(x, "model_dump", None)):  # pydantic objects from framework tool results
            return walk(x.model_dump(mode="json"))
        return walk(str(x))

    return walk(value), cut
