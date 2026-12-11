// Normalised tool trace (frameworks.md §4.1) and the recorder every adapter feeds.

export type Coverage = 'full' | 'path' | 'partial';
export type Effect = 'read' | 'write';

export interface Call {
  seq: number;
  tool: string;
  args: unknown;
  result: unknown;
  error: string | null;
  effect: Effect | null;
  pending: boolean;
  truncated: boolean;
  agent: string | null;
  id: string | null;
}

export interface Trace {
  coverage: Coverage;
  calls: Call[];
}

const MAX_STRING = 4096;
const MAX_CALLS = 5000;
/** Trace byte budget, under the 8 MiB request line with room for text and claims. */
const MAX_BYTES = 6 * 1024 * 1024;

/** Parses a JSON-object/array string; anything else is returned unchanged. */
function parseArgs(v: unknown): unknown {
  if (typeof v !== 'string') return v;
  try {
    const p = JSON.parse(v);
    return p && typeof p === 'object' ? p : v;
  } catch {
    return v;
  }
}

/** Copies `v` as JSON, cutting every string longer than 4096 chars; `cut.hit` reports whether any was cut. */
function cut(v: unknown, hit: { hit: boolean }): unknown {
  if (typeof v === 'string') {
    if (v.length <= MAX_STRING) return v;
    hit.hit = true;
    return v.slice(0, MAX_STRING);
  }
  if (v === undefined) return null;
  if (!v || typeof v !== 'object') return v;
  if (Array.isArray(v)) return v.map((x) => cut(x, hit));
  if (typeof (v as { toJSON?: unknown }).toJSON === 'function') return cut((v as { toJSON(): unknown }).toJSON(), hit);
  return Object.fromEntries(Object.entries(v).filter(([, x]) => x !== undefined).map(([k, x]) => [k, cut(x, hit)]));
}

/** Records one session's tool calls in start order. Calls never ended are reported as pending. */
export class TraceRecorder {
  readonly #calls = new Map<string, Call>();
  #seq = 0;
  #partial = false;

  start(callId: string, tool: string, args: unknown, opts: { agent?: string | null; effect?: Effect | null } = {}): void {
    this.#calls.set(callId, {
      seq: this.#seq++,
      tool,
      args: parseArgs(args) ?? null,
      result: null,
      error: null,
      effect: opts.effect ?? null,
      pending: true,
      truncated: false,
      agent: opts.agent ?? null,
      id: callId,
    });
  }

  /** Ends a started call. An end without a start records the call at this point (its tool is unknown). */
  end(callId: string, opts: { result?: unknown; error?: string | null; pending?: boolean; tool?: string } = {}): void {
    let c = this.#calls.get(callId);
    if (!c) {
      this.start(callId, opts.tool ?? '', null);
      c = this.#calls.get(callId)!;
    }
    c.result = opts.result ?? null;
    c.error = opts.error ?? null;
    c.pending = opts.pending ?? false;
  }

  markPartial(): void {
    this.#partial = true;
  }

  get size(): number {
    return this.#calls.size;
  }

  /** The §4.1 trace. Keeps the newest calls within 5000 calls and 6 MiB; dropping any makes coverage `partial`. */
  snapshot(): Trace {
    const all = [...this.#calls.values()].sort((a, b) => b.seq - a.seq);
    const calls: Call[] = [];
    let bytes = 0;
    for (const c of all) {
      const hit = { hit: false };
      const call = { ...c, args: cut(c.args, hit), result: cut(c.result, hit), truncated: hit.hit };
      bytes += Buffer.byteLength(JSON.stringify(call)) + 1;
      if (calls.length === MAX_CALLS || bytes > MAX_BYTES) break;
      calls.push(call);
    }
    return { coverage: this.#partial || calls.length < all.length ? 'partial' : 'full', calls: calls.reverse() };
  }
}
