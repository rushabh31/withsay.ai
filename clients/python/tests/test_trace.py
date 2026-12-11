from __future__ import annotations

import json
import threading
from typing import Any

from withsay import TraceRecorder
from withsay import trace as trace_mod


def test_seq_follows_start_order_and_outcomes() -> None:
    r = TraceRecorder()
    r.start("c1", "get_order", '{"order_id": "A-17"}')
    r.start("c2", "refund_order", {"order_id": "A-17"}, agent="billing", effect="write")
    r.start("c3", "send_email", {})
    r.end("c2", error="payment API 503")
    r.end("c1", result={"id": "A-17", "status": "paid"})
    snap = r.snapshot()
    assert snap["coverage"] == "full"
    c1, c2, c3 = snap["calls"]
    assert (c1["seq"], c2["seq"], c3["seq"]) == (0, 1, 2)
    assert c1 == {"seq": 0, "tool": "get_order", "args": {"order_id": "A-17"},
                  "result": {"id": "A-17", "status": "paid"}, "error": None, "effect": None, "pending": False,
                  "truncated": False, "agent": None, "id": "c1"}  # fmt: skip
    assert c2["error"] == "payment API 503" and c2["agent"] == "billing" and c2["effect"] == "write"
    assert c3["pending"] is True  # never ended
    r.start("c1", "other", {})  # repeated id ignored
    assert len(r.snapshot()["calls"]) == 3


def test_pending_end_and_unparseable_args() -> None:
    r = TraceRecorder()
    r.start("c1", "t", "not json")
    r.end("c1", pending=True)
    assert r.snapshot()["calls"][0]["args"] == "not json" and r.snapshot()["calls"][0]["pending"]


def test_unknown_end_and_mark_partial() -> None:
    r = TraceRecorder()
    r.end("never-started", result=1)
    assert r.snapshot() == {"coverage": "partial", "calls": []}
    r2 = TraceRecorder()
    r2.mark_partial()
    assert r2.snapshot()["coverage"] == "partial"


def test_truncation_and_json_safety() -> None:
    class Obj:
        def __str__(self) -> str:
            return "obj"

    class Model:
        def model_dump(self, mode: str) -> dict[str, Any]:
            return {"mode": mode}

    r = TraceRecorder()
    r.start("c1", "write_file", {"content": "x" * 5000, 3: (1, 2)})
    r.end("c1", result={"o": Obj(), "m": Model(), "nan": float("nan"), "b": b"hi"})
    r.start("c2", "t", {})
    r.end("c2", error="e" * 5000)
    c1, c2 = r.snapshot()["calls"]
    assert c1["truncated"] and len(c1["args"]["content"]) == 4096 and c1["args"]["3"] == [1, 2]
    assert c1["result"] == {"o": "obj", "m": {"mode": "json"}, "nan": "nan", "b": "hi"}
    assert c2["truncated"] and len(c2["error"]) == 4096
    json.dumps(r.snapshot(), allow_nan=False)


def test_limits_drop_oldest_and_mark_partial(monkeypatch: Any) -> None:
    monkeypatch.setattr(trace_mod, "MAX_CALLS", 3)
    r = TraceRecorder()
    for i in range(5):
        r.start(f"c{i}", "t", {})
    snap = r.snapshot()
    assert snap["coverage"] == "partial" and [c["seq"] for c in snap["calls"]] == [2, 3, 4]
    monkeypatch.setattr(trace_mod, "MAX_TRACE_BYTES", 400)
    snap = r.snapshot()
    assert snap["coverage"] == "partial" and 0 < len(snap["calls"]) < 3 and snap["calls"][-1]["seq"] == 4
    # the cap counts UTF-8 bytes, as the 8 MiB request limit does
    wide = TraceRecorder()
    wide.start("c0", "t", {"s": "\u00e9" * 150})
    monkeypatch.setattr(trace_mod, "MAX_TRACE_BYTES", 250)
    assert wide.snapshot() == {"coverage": "partial", "calls": []}


def test_thread_safe_unique_seq() -> None:
    r = TraceRecorder()

    def work(n: int) -> None:
        for i in range(200):
            r.start(f"{n}-{i}", "t", {})
            r.end(f"{n}-{i}", result=i)

    threads = [threading.Thread(target=work, args=(n,)) for n in range(8)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    seqs = [c["seq"] for c in r.snapshot()["calls"]]
    assert sorted(seqs) == list(range(1600)) and seqs == sorted(seqs)
