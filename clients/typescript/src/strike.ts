// Shared strike core of the memory connectors (frameworks.md §15.2): marker text, flags, write-back refusal.
// Imports only the client core. Byte-identical with Python's `withsay._strike` (spec/conformance/strike/marker.json).
import { failOpen, WithsayError, type Client, type Erratum } from './index.js';

export const META = {
  struck: 'withsay_struck',
  erratum: 'withsay_erratum',
  receipt: 'withsay_receipt',
  original: 'withsay_original',
} as const;

/** Raised by a connector's guarded write when the text re-asserts an active erratum; nothing was written. */
export class WithsayStruck extends WithsayError {
  constructor(readonly erratum: Erratum) {
    super('struck', erratum.text);
  }
}

export interface Change {
  readonly id: string;
  readonly erratumId: string;
  readonly receipt: string;
  readonly before: string;
  readonly after: string;
  readonly applied: boolean;
  /** Why the item was left as it was; null when applied or in a dry run. */
  readonly skipped: string | null;
}

export interface Report {
  readonly changes: readonly Change[];
  readonly scanned: number;
  /** False when `limit` cut the scan. */
  readonly complete: boolean;
}

// Python's str.splitlines() terminators; a trailing one adds no empty line.
const LINE_BREAK = /\r\n|[\n\r\v\f\x1c\x1d\x1e\x85\u2028\u2029]/;
function splitlines(s: string): string[] {
  const parts = s.split(LINE_BREAK);
  if (parts.at(-1) === '') parts.pop();
  return parts;
}

/** `contract.md` §9.1 marker form on every line, so the matcher no longer sees the claim. */
export function struckText(text: string, e: Erratum): string {
  const hex12 = (e.receipt.startsWith('sha256:') ? e.receipt.slice(7) : e.receipt).slice(0, 12);
  const reason = splitlines(e.reason).join(' ');
  const lines = splitlines(text).map((line) => `STRUCK ${e.erratumId}: ${line}`);
  return [...lines, `ERRATUM ${e.erratumId}: ${reason}; receipt sha256:${hex12}…`].join('\n');
}

/** Struck by withsay, and the marker is still where the strike put it. */
export function intact(text: string, meta: Record<string, unknown>): boolean {
  return meta[META.struck] === true && text.startsWith(`STRUCK ${String(meta[META.erratum])}: `);
}

export function struckMeta(meta: Record<string, unknown>, original: string, e: Erratum): Record<string, unknown> {
  return { ...meta, [META.struck]: true, [META.erratum]: e.erratumId, [META.receipt]: e.receipt, [META.original]: original };
}

/** The flags stay as the trail; only the copy of the claim is cleared. */
export function restoredMeta(meta: Record<string, unknown>): Record<string, unknown> {
  return { ...meta, [META.struck]: false, [META.original]: '' };
}

/**
 * Rejects with `WithsayStruck` for the first text that re-asserts an active erratum. A daemon failure fails open
 * (one warning per process) unless `strict`.
 */
export async function refuse(client: Client, texts: Iterable<string>, session: string | null, strict: boolean): Promise<void> {
  let hit: Erratum | null = null;
  try {
    for (const text of texts) {
      if ((hit = await client.reasserts(text, session)) !== null) break;
    }
  } catch (e) {
    failOpen(e, strict);
  }
  if (hit !== null) throw new WithsayStruck(hit);
}
