"""Test 42 (frameworks.md §15.8): the shared strike core, against `spec/conformance/strike/marker.json` and a real
`withsay serve`."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

import withsay._strike as core
import withsay.mem0
from tests.mem0.conftest import SESSION, client, daemon, erratum  # noqa: F401  (fixtures)
from withsay import Client, Erratum, WithsayUnavailable
from withsay.testing import capture_warnings, find_conformance

SPEC = find_conformance(Path(__file__).parent)
assert SPEC is not None, "spec/conformance not found"
CASES: list[dict[str, Any]] = json.loads((SPEC / "strike" / "marker.json").read_text("utf-8"))


def test_mem0_reexports_the_shared_core() -> None:
    assert withsay.mem0.WithsayStruck is core.WithsayStruck
    assert withsay.mem0.META_ORIGINAL is core.META_ORIGINAL


@pytest.mark.parametrize("case", CASES, ids=[c["name"] for c in CASES])
def test_marker_conformance(case: dict[str, Any]) -> None:
    assert core.struck_text(case["text"], Erratum.from_dict(case["erratum"])) == case["struck"]


def test_struck_text_no_longer_reasserts(client: Client, erratum: Erratum) -> None:  # noqa: F811
    assert client.reasserts(erratum.excerpt, SESSION) is not None
    for text in (erratum.excerpt, f"Note.\n{erratum.excerpt}\r\nEnd.", erratum.excerpt + chr(0x2028) + "done"):
        assert client.reasserts(core.struck_text(text, erratum), SESSION) is None


def test_intact_and_meta(erratum: Erratum) -> None:  # noqa: F811
    text = core.struck_text("I refunded order A-17.", erratum)
    meta = core.struck_meta({"source": "chat", core.META_STRUCK: False}, "I refunded order A-17.", erratum)
    assert meta == {
        "source": "chat",
        core.META_STRUCK: True,
        core.META_ERRATUM: erratum.erratum_id,
        core.META_RECEIPT: erratum.receipt,
        core.META_ORIGINAL: "I refunded order A-17.",
    }
    assert core.intact(text, meta)
    assert not core.intact("edited since. " + text, meta)
    assert not core.intact(text, {**meta, core.META_STRUCK: "true"})  # the flag must be the bool True
    assert not core.intact(text, {**meta, core.META_ERRATUM: "01OTHER"})
    assert not core.intact(text + "\nUSER ADDED: phone 555", meta)  # an appended line is a change, not the marker
    assert not core.intact(f"{text}\nI refunded order A-17.", meta)
    assert not core.intact(text.replace("A-17", "A-18"), meta)
    assert not core.intact(text, {**meta, core.META_ORIGINAL: "Something else."})
    assert not core.intact(text, {**meta, core.META_ERRATUM: ["not", "a", "str"]})
    multi = "a\r\nb\u2028c"
    assert core.intact(core.struck_text(multi, erratum), core.struck_meta({}, multi, erratum))
    restored = core.restored_meta(meta)
    assert restored == {**meta, core.META_STRUCK: False, core.META_ORIGINAL: ""}
    assert not core.intact(text, restored)


def test_refuse(client: Client, erratum: Erratum, tmp_path: Path) -> None:  # noqa: F811
    with pytest.raises(core.WithsayStruck) as hit:
        core.refuse(client, ["unrelated", f"Done: {erratum.excerpt}"], SESSION, strict=False)
    assert hit.value.erratum == erratum and hit.value.code == "struck" and str(hit.value) == f"struck: {erratum.text}"
    core.refuse(client, ["unrelated", core.struck_text(erratum.excerpt, erratum)], SESSION, strict=False)
    core.refuse(client, [erratum.excerpt], "another-session", strict=False)

    down = Client(tmp_path / "absent" / "serve.json")
    with capture_warnings() as warnings:
        core.refuse(down, ["a"], None, strict=False)
        core.refuse(down, ["b"], None, strict=False)
    assert len(warnings) == 1 and "answers are not being checked" in warnings[0]
    with pytest.raises(WithsayUnavailable):
        core.refuse(down, ["a"], None, strict=True)
