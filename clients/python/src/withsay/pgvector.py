"""pgvector connector (frameworks.md §15.6, F40): strike rows whose text repeats an active erratum, undo, refuse.

The connector owns the connection's transaction state: give it a dedicated connection with nothing uncommitted on it.

Works over a PEP 249 connection whose placeholder is `%s` and whose rows are sequences (psycopg 3, psycopg2 by their
docs; not run against PostgreSQL) and a caller-given column mapping. Never imports `psycopg`, `psycopg2`, `pgvector`
or `langchain_postgres`, and never names the vector column. A row matches when the daemon's `reasserts` finds an
active erratum in its text.

The only SQL is three statements built from allow-listed, double-quoted identifiers and `%s` parameters:

    SELECT "id", "text", "meta" FROM T [WHERE "k" = %s AND … AND "id" > %s] ORDER BY "id" LIMIT %s
    UPDATE T SET "text" = %s, "meta" = %s WHERE "id" = %s AND "text" = %s [AND "k" = %s …]
    INSERT INTO T ("c1", …) VALUES (%s, …)

Mapping for LangChain's `PGVector` table: `table="langchain_pg_embedding", id_column="id", text_column="document",
metadata_column="cmetadata", where={"collection_id": <uuid>}`.

Limits:
1. Tested only on the standard library's sqlite3 behind a strict shim: that proves statement shape and binding, not
   PostgreSQL typing (`jsonb` coercion of a string parameter, a `uuid` id, `rowcount` under a given driver).
2. The vector column is untouched: similarity search still finds a struck row (the model then reads the marker),
   and a row is not re-embedded on undo either. The stored vector encodes the original text throughout.
3. The metadata column is written whole: a concurrent change to other metadata keys between scan and write is
   overwritten (the compare-and-set covers the text only).
4. Rows inserted by any path other than `insert`, or without `check`, are not guarded.
5. `asyncpg` and other non-`%s` drivers, dict row factories, composite keys and non-orderable id types are not
   supported; tables without a JSON metadata column are out of scope (`ALTER TABLE … ADD COLUMN withsay jsonb`).
   The id column must be unique and NOT NULL (a primary key): keyset paging skips a row whose id repeats the last id
   of a page. A NULL id or two equal ids within one page raise `ValueError`, in `undo` too: fix the rows, then undo;
   a repeat split exactly at a page boundary cannot be seen with `"id" > %s` and goes unreported.
6. A strike is not a ledger receipt (F32): the trail is the `withsay_*` metadata keys, `policy.strike` is not
   consulted and `apply=True` is the caller's consent. Errata stored hashed are never matched. A row restating two
   errata is struck under one. `undo()` against a daemon for another ledger root restores everything.
7. Metadata is round-tripped through Python's `json`: a float is written back as Python's shortest repr of the
   parsed double, so a number with more digits than a double holds loses them. `NaN` / `Infinity` literals make the
   row `skipped: "metadata"`; a number out of double range (`1e400`) cannot be written back and the row is skipped.
"""

from __future__ import annotations

import functools
import itertools
import json
import re
from collections.abc import Callable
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

TESTED_WITH = "DB-API 2.0, %s placeholders (psycopg 3, psycopg2); not run against PostgreSQL"
PAGE_SIZE = 500
_DUMPS = functools.partial(json.dumps, allow_nan=False)  # NaN / Infinity would be invalid JSON
_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]{0,62}")


def _q(name: Any) -> str:
    """The identifier double-quoted, or `ValueError`: only `[A-Za-z_][A-Za-z0-9_]{0,62}` is accepted."""
    if not isinstance(name, str) or not _IDENT.fullmatch(name):
        raise ValueError(f"not an accepted SQL identifier: {name!r}")
    return f'"{name}"'


@dataclass(frozen=True)
class _Row:
    raw_id: Any  # what goes back as a parameter
    text: str
    meta: dict[str, Any] | None  # None: the metadata is not a JSON object, so the row can only be reported


class PgvectorConnector:
    """The connector owns the connection's transaction state: give it a dedicated connection with nothing
    uncommitted on it. It commits after each scan page and after each written row, and rolls back on a failed scan
    or write. The id column must be unique and NOT NULL (a primary key): keyset paging by id relies on it.

    Strike, undo and write-back refusal for one table scope (`where`) and one withsay `session`. `where` is a required
    keyword: `None` is the whole table, the caller's explicit choice; else equality on those columns. `session` is the
    withsay session whose errata apply; `None` means every active erratum of the ledger root. `to_json` turns the
    metadata dict into the metadata parameter (pass `psycopg.types.json.Jsonb` or `psycopg2.extras.Json` if the
    driver refuses a string); the default `json.dumps(…, allow_nan=False)` refuses NaN / Infinity, so such a row is
    skipped, never written. `limit` bounds a scan; `strict` makes `check` / `insert` raise instead of failing open.
    """

    def __init__(
        self,
        conn: Any,
        *,
        table: str,
        id_column: str,
        text_column: str,
        metadata_column: str,
        where: dict[str, Any] | None,
        session: str | None,
        client: Client | None = None,
        schema: str | None = None,
        to_json: Callable[[dict[str, Any]], Any] = _DUMPS,
        limit: int = 10_000,
        strict: bool = False,
    ) -> None:
        if limit < 1:
            raise ValueError("limit must be at least 1")
        if where is not None and not where:
            raise ValueError("where={} would mean the whole table: pass where=None to say so")
        where = dict(where or {})
        if any(v is None for v in where.values()):
            raise ValueError("a where value may not be None (equality never matches NULL)")
        self._table = (f"{_q(schema)}." if schema is not None else "") + _q(table)
        self._id, self._text, self._meta = _q(id_column), _q(text_column), _q(metadata_column)
        self._where = [f"{_q(k)} = %s" for k in where]
        self.conn = conn
        self.text_column = text_column
        self.where = where
        self.session = session
        self.client = client or Client()
        self.to_json = to_json
        self.limit = limit
        self.strict = strict

    def strike(self, *, apply: bool = False) -> Report:
        """Find rows whose text re-asserts an active erratum of `session`; with `apply`, rewrite them in place.

        Every row of the scope is read before the first write. A row already struck (marker intact) is skipped without
        asking the daemon. Raises on a daemon failure or a failed scan; a failed row write is reported as `skipped`.
        `skipped` is None in a dry run, except `"metadata"`: a row whose metadata is not a JSON object is reported
        so in a dry run too, since that is known without writing.
        """
        rows, scanned, complete = self._scan()
        changes: list[Change] = []
        for r in rows:
            if r.meta is not None and intact(r.text, r.meta):
                continue
            e = self.client.reasserts(r.text, self.session)
            if e is None:
                continue
            after = struck_text(r.text, e)
            if r.meta is None:  # known before any write, so reported in a dry run too
                skipped: str | None = "metadata"
            else:
                skipped = self._update(r.raw_id, r.text, after, struck_meta(r.meta, r.text, e)) if apply else None
            changes.append(Change(str(r.raw_id), e.erratum_id, e.receipt, r.text, after, apply and skipped is None,
                                  skipped))  # fmt: skip
        return Report(tuple(changes), scanned, complete)

    def undo(self, erratum_id: str | None = None) -> Report:
        """Restore struck rows byte-identical and set the flag false.

        With `erratum_id`, those struck under it; without, those whose erratum is no longer active. A row changed
        since the strike, or whose erratum flag is not a string, is skipped as `"changed"`. Raises on a daemon
        failure or a failed scan.
        """
        rows, scanned, complete = self._scan()
        struck = [r for r in rows if r.meta is not None and r.meta.get(META_STRUCK) is True]
        if erratum_id is not None:
            struck = [r for r in struck if r.meta is not None and r.meta.get(META_ERRATUM) == erratum_id]
        else:
            active = {e.erratum_id for e in self.client.errata(None).items}
            # a non-str flag (a list is unhashable) is kept here and reported "changed" below, never raised
            struck = [r for r in struck if r.meta is not None and not _str_in(r.meta.get(META_ERRATUM), active)]
        changes: list[Change] = []
        for r in struck:
            meta = r.meta or {}
            eid, original, receipt = (
                str(meta.get(META_ERRATUM)),
                meta.get(META_ORIGINAL),
                str(meta.get(META_RECEIPT) or ""),
            )
            if not isinstance(original, str) or not intact(r.text, meta):
                changes.append(Change(str(r.raw_id), eid, receipt, r.text, r.text, False, "changed"))
                continue
            skipped = self._update(r.raw_id, r.text, original, restored_meta(meta))
            changes.append(Change(str(r.raw_id), eid, receipt, r.text, original, skipped is None, skipped))
        return Report(tuple(changes), scanned, complete)

    def check(self, text: str) -> None:
        """Raise `WithsayStruck` if `text` re-asserts an active erratum; for write paths the connector does not own
        (an ORM, `PGVector.add_texts`). A daemon failure logs one warning per process and passes, unless `strict`."""
        refuse(self.client, [text], self.session, strict=self.strict)

    def insert(self, values: dict[str, Any]) -> None:
        """`INSERT INTO T (<keys>) VALUES (%s, …)` and commit, refused with `WithsayStruck` when the text column's value
        re-asserts an erratum. The vector value is whatever the driver adapts; the connector does not look at it."""
        if not values:
            raise ValueError("insert needs at least one column")
        cols = ", ".join(_q(k) for k in values)
        text = values.get(self.text_column)
        if isinstance(text, str):
            self.check(text)
        sql = f"INSERT INTO {self._table} ({cols}) VALUES ({', '.join(['%s'] * len(values))})"
        try:
            self.conn.cursor().execute(sql, list(values.values()))
            self.conn.commit()
        except Exception:
            self.conn.rollback()
            raise

    def _scan(self) -> tuple[list[_Row], int, bool]:
        """Keyset pages by id over the scope: the rows with text, the row count, and whether that was all of them."""
        rows: list[_Row] = []
        seen, last, first = 0, None, True
        while True:
            n = min(PAGE_SIZE, self.limit - seen)
            conds = self._where + ([] if first else [f"{self._id} > %s"])
            sql = f"SELECT {self._id}, {self._text}, {self._meta} FROM {self._table}"
            sql += (" WHERE " + " AND ".join(conds) if conds else "") + f" ORDER BY {self._id} LIMIT %s"
            try:
                cur = self.conn.cursor()
                cur.execute(sql, [*self.where.values(), *([] if first else [last]), n])
                page = list(cur.fetchall())
                self.conn.commit()  # end the read transaction
            except Exception:
                self.conn.rollback()
                raise
            ids = [r[0] for r in page]
            if None in ids or any(a == b for a, b in itertools.pairwise(ids)):
                # raise, not complete=False: the keyset cannot be trusted, and nothing has been written yet
                raise ValueError("the id column must be unique and NOT NULL: the scan read a NULL or repeated id")
            seen += len(page)
            rows += [r for r in map(_row, page) if r is not None]
            if len(page) < n:
                return rows, seen, True
            if seen >= self.limit:
                return rows, seen, False
            last, first = page[-1][0], False

    def _update(self, raw_id: Any, old: str, new: str, meta: dict[str, Any]) -> str | None:
        """Compare-and-set on the text that was read, one commit per row; why it was not written, or None."""
        sql = (
            f"UPDATE {self._table} SET {self._text} = %s, {self._meta} = %s WHERE {self._id} = %s AND {self._text} = %s"
        )
        sql += "".join(f" AND {c}" for c in self._where)
        try:
            cur = self.conn.cursor()
            cur.execute(sql, [new, self.to_json(meta), raw_id, old, *self.where.values()])
            if cur.rowcount != 1:  # 0: edited, deleted or moved out of scope since the scan; >1: id not unique
                self.conn.rollback()
                if cur.rowcount == 0:
                    return "changed"
                if cur.rowcount < 0:
                    return "the driver did not report rowcount; rolled back, not written"
                return f"{cur.rowcount} rows matched the id; rolled back, not written"
            self.conn.commit()
        except Exception as e:
            self.conn.rollback()
            return (str(e) or type(e).__name__)[:200]
        return None


def _row(raw: Any) -> _Row | None:
    raw_id, text, meta = raw[0], raw[1], raw[2]
    if not isinstance(text, str) or not text:
        return None
    if meta is None:  # SQL NULL only; a JSON null is not an object
        return _Row(raw_id, text, {})
    if isinstance(meta, str):
        try:
            meta = json.loads(meta, parse_constant=_reject_constant)
        except ValueError:
            return _Row(raw_id, text, None)
    return _Row(raw_id, text, dict(meta) if isinstance(meta, dict) else None)


def _reject_constant(name: str) -> Any:
    raise ValueError(f"{name} is not JSON")


def _str_in(value: Any, ids: set[str]) -> bool:
    return isinstance(value, str) and value in ids


__all__ = [
    "META_ERRATUM",
    "META_ORIGINAL",
    "META_RECEIPT",
    "META_STRUCK",
    "TESTED_WITH",
    "Change",
    "PgvectorConnector",
    "Report",
    "WithsayStruck",
]
