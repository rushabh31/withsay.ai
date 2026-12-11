// Mem0 connector (frameworks.md §14.5, §15.3): strike memories that repeat an active erratum, undo, refuse write-back.
//
// Duck-typed: works with `Memory` (`mem0ai/oss`) and `MemoryClient` (`mem0ai`); tested against fakes of mem0ai 3.3.1
// (read from source), never the real package. Never imports `mem0ai` (its instances write `~/.mem0`, and telemetry is
// on by default). A memory matches when the daemon's `reasserts` finds an active erratum in its text. Every method
// is async, as the SDK is.
//
// Limits:
// 1. The match is `reasserts` (exact or near-exact). With `infer: true` Mem0's LLM rewrites facts before storing them,
//    so a paraphrase is caught neither by `add` nor by `strike`.
// 2. Mem0's own consolidation may rewrite a struck memory. Re-run `strike`; it is idempotent.
// 3. Struck memories stay retrievable on purpose: the model sees the marker next to the erratum.
// 4. `memory.update(...)` called directly is not guarded; only `Mem0Connector.add` is.
// 5. A strike here is not a ledger receipt (F32). The trail is Mem0's own `history()` plus the `withsay_*` metadata
//    keys; `policy.strike` is not consulted, and `apply: true` is the caller's consent.
// 6. Errata whose excerpt is stored hashed (a hashing privacy setting) are never matched by `reasserts`.
// 7. A memory restating two errata is struck under one; withdrawing it lets `undo` restore text that still restates
//    the other, until the next `strike`.
import { Client } from './index.js';
import { intact, META, refuse, restoredMeta, struckMeta, struckText, type Change, type Report } from './strike.js';

export { META, WithsayStruck, type Change, type Report } from './strike.js';

export const TESTED_WITH = 'fakes of mem0ai 3.3.1 (read from source)';
const PAGE_SIZE = 100; // platform getAll page size

export interface Mem0Options {
  /** Passed to `getAll` unchanged; snake-case identity keys (`{ user_id: 'u1' }`). Bounds what a strike can touch. */
  filters: Record<string, unknown>;
  /** The withsay session whose errata apply; `null` = every active erratum of the ledger root. */
  session: string | null;
  client?: Client;
  /** Default: `typeof memory.batchUpdate === 'function'` (`MemoryClient` has it, OSS `Memory` does not). */
  platform?: boolean;
  /** At most this many memories are scanned (default 10000). */
  limit?: number;
  /** `add` rejects on a daemon failure instead of failing open. */
  strict?: boolean;
}

interface Item {
  id: string;
  text: string;
  meta: Record<string, unknown>;
}

/** Strike, undo and write-back refusal for one Mem0 scope (`filters`) and one withsay `session`. */
export class Mem0Connector {
  readonly memory: any;
  readonly filters: Record<string, unknown>;
  readonly session: string | null;
  readonly client: Client;
  readonly platform: boolean;
  readonly limit: number;
  readonly strict: boolean;

  constructor(memory: any, opts: Mem0Options) {
    const limit = opts.limit ?? 10_000;
    if (!(limit >= 1)) throw new Error('withsay: limit must be at least 1');
    // Required as in Python: an omitted session must not silently mean every erratum of the root.
    if (opts.session === undefined) throw new Error('withsay: session is required (a session id, or null for every active erratum)');
    this.memory = memory;
    this.filters = opts.filters;
    this.session = opts.session;
    this.client = opts.client ?? new Client();
    this.platform = opts.platform ?? typeof memory?.batchUpdate === 'function';
    this.limit = limit;
    this.strict = opts.strict ?? false;
  }

  /** Marks every memory that repeats an active erratum; a dry run (the default) only reports. Never deletes. */
  async strike(opts: { apply?: boolean } = {}): Promise<Report> {
    const apply = opts.apply ?? false;
    const { items, scanned, complete } = await this.#scan();
    const changes: Change[] = [];
    for (const it of items) {
      if (intact(it.text, it.meta)) continue; // already struck; a struck memory Mem0 rewrote since is checked again
      const e = await this.client.reasserts(it.text, this.session);
      if (e === null) continue;
      const after = struckText(it.text, e);
      const skipped = apply ? await this.#update(it.id, after, struckMeta(it.meta, it.text, e)) : null;
      changes.push({ id: it.id, erratumId: e.erratumId, receipt: e.receipt, before: it.text, after, applied: apply && skipped === null, skipped });
    }
    return { changes, scanned, complete };
  }

  /**
   * Restores struck memories byte-identical with the flag false: those struck under `erratumId`, or without it those
   * whose erratum is no longer active. A memory changed since the strike is skipped as `"changed"`.
   */
  async undo(erratumId?: string): Promise<Report> {
    const { items, scanned, complete } = await this.#scan();
    let struck = items.filter((it) => it.meta[META.struck] === true);
    if (erratumId !== undefined) {
      struck = struck.filter((it) => it.meta[META.erratum] === erratumId);
    } else {
      const active = new Set((await this.client.errata(null)).items.map((e) => e.erratumId));
      // A non-string erratum is a candidate and is reported "changed" below, as intact() fails.
      struck = struck.filter((it) => {
        const eid = it.meta[META.erratum];
        return typeof eid !== 'string' || !active.has(eid);
      });
    }
    const changes: Change[] = [];
    for (const it of struck) {
      const id = it.id;
      const eid = String(it.meta[META.erratum]);
      const receipt = String(it.meta[META.receipt] || '');
      const original = it.meta[META.original];
      if (typeof original !== 'string' || !intact(it.text, it.meta)) {
        changes.push({ id, erratumId: eid, receipt, before: it.text, after: it.text, applied: false, skipped: 'changed' });
        continue;
      }
      const skipped = await this.#update(id, original, restoredMeta(it.meta));
      changes.push({ id, erratumId: eid, receipt, before: it.text, after: original, applied: skipped === null, skipped });
    }
    return { changes, scanned, complete };
  }

  /** `memory.add(messages, options)`, rejected with `WithsayStruck` when a message re-asserts an active erratum. */
  async add(messages: unknown, options?: Record<string, unknown>): Promise<unknown> {
    await refuse(this.client, texts(messages), this.session, this.strict);
    return this.memory.add(messages, options);
  }

  /** The memories with text among up to `limit` items of the scope, the item count, and whether that was all. */
  async #scan(): Promise<{ items: Item[]; scanned: number; complete: boolean }> {
    if (!this.platform) {
      const raw = results(await this.memory.getAll({ filters: this.filters, topK: this.limit }));
      return { items: toItems(raw), scanned: raw.length, complete: raw.length < this.limit };
    }
    const raw: unknown[] = [];
    for (let page = 1; ; page++) {
      const res = await this.memory.getAll({ filters: this.filters, page, pageSize: PAGE_SIZE });
      const got = results(res);
      raw.push(...got);
      if (raw.length >= this.limit) return { items: toItems(raw.slice(0, this.limit)), scanned: this.limit, complete: false };
      if (got.length === 0 || !res.next) return { items: toItems(raw), scanned: raw.length, complete: true };
    }
  }

  /** `memory.update(id, { text, metadata })`; the thrown value's message (≤ 200 chars) when it fails. */
  async #update(id: string, text: string, metadata: Record<string, unknown>): Promise<string | null> {
    try {
      await this.memory.update(id, { text, metadata });
      return null;
    } catch (e) {
      const m = (e as { message?: unknown } | null)?.message;
      return [...(typeof m === 'string' && m ? m : String(e))].slice(0, 200).join('');
    }
  }
}

/** `res.results`, or a thrown error: an unexpected response must not pass for an empty, complete scope. */
function results(res: any): unknown[] {
  if (!Array.isArray(res?.results)) throw new Error('withsay: unexpected Mem0 getAll response (no results array)');
  return res.results;
}

function toItems(raw: unknown[]): Item[] {
  const out: Item[] = [];
  for (const item of raw as any[]) {
    if (typeof item?.memory === 'string' && item.memory) out.push({ id: String(item.id), text: item.memory, meta: { ...(item.metadata ?? {}) } });
  }
  return out;
}

/** What Mem0 would store: a string, or the string `content` of each non-system message (one object or an array). */
function* texts(messages: unknown): Generator<string> {
  if (typeof messages === 'string') {
    yield messages;
    return;
  }
  const list = Array.isArray(messages) ? messages : messages !== null && typeof messages === 'object' ? [messages] : [];
  for (const m of list) {
    if (m !== null && typeof m === 'object' && m.role !== 'system' && typeof m.content === 'string') yield m.content;
  }
}
