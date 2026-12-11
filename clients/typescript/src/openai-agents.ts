/**
 * withsay adapter for the OpenAI Agents SDK (frameworks.md §8.4).
 *
 *   const agent = new Agent({ name: 'ops', instructions: withErrata(BASE), tools: [refund, reportCompletion] });
 *   const result = await runVerified(agent, 'Refund order A-17', { session: new MemorySession({ sessionId: 'user-42' }) });
 *
 * `runVerified` adds the withsay output guardrail (run-level on its own Runner; on a Runner you pass, to a clone of
 * the starting agent, so give handoff targets `withsayGuardrail()` yourself) and, on a contradiction, re-runs with the
 * instruction as the next user message on the same local session, at most `maxRetries` times. Outside `runVerified`
 * the guardrail trips on every contradiction and the loop is yours; pass the same `session` label to it and to
 * `withErrata` (and `resumed: true` if it has earlier history); without a label the trace is pooled and partial.
 *
 * Tool errors: the SDK replaces a throwing tool's error with a fixed sentinel string. The trace still marks that call
 * as failed, but only `tool({ errorFunction: toolError })` records the real message. A custom errorFunction must keep
 * the `ERROR:` prefix, or failed calls look successful.
 *
 * Checked against @openai/agents 0.23.2 (offline, `@openai/agents/testing` ScriptedModel), see TESTED_WITH:
 * - The trace comes from the guardrail's `details.output` (this run's `function_call` / `function_call_result` items,
 *   paired by `callId`; a result's `output` is `{type: 'text', text}` with objects JSON-encoded); the recorder
 *   accumulates it across runs of the session. No runner hooks are needed.
 * - `tool({ parameters: <plain JSON schema>, strict: false })` works without zod (reportCompletion).
 * - Agent `outputGuardrails` take plain `{name, execute}` objects (the runner wraps them itself).
 * - A throw inside a guardrail arrives wrapped in `GuardrailExecutionError` (`.error`); runVerified unwraps a
 *   `WithsayError` so `strict` raises it as is. A throw inside dynamic `instructions` propagates unwrapped.
 * - `AsyncLocalStorage` (the state runVerified binds) is visible in instructions, tools and guardrails.
 * - After a tripwire the session keeps the tool calls and drops the rejected answer; `getSessionId()` is the label.
 * Unsupported (untested): streaming (`stream: true`) and structured `outputType` agents.
 */
import { AsyncLocalStorage } from 'node:async_hooks';
import { randomUUID } from 'node:crypto';
import type { Agent, AgentInputItem, OutputGuardrail, RunContext, Runner, RunResult, Session } from '@openai/agents';
import {
  Client,
  failOpen,
  REPORT_COMPLETION_DESCRIPTION,
  REPORT_COMPLETION_NAME,
  REPORT_COMPLETION_SCHEMA,
  reportCompletionAck,
  TraceRecorder,
  WithsayContradicted,
  WithsayError,
  WitnessResult,
} from './index.js';

const sdk = await import('@openai/agents').catch((e: unknown): never => {
  throw new Error('withsay/openai-agents needs the optional peer dependency @openai/agents: npm install @openai/agents', { cause: e });
});

export const TESTED_WITH = '@openai/agents 0.23.2';
export const CAPABILITIES = Object.freeze(['send_back', 'errata_inject'] as const);
export const HARNESS = 'openai-agents';
/** What the SDK's default tool error handler returns instead of the error. */
export const SDK_TOOL_ERROR = 'An error occurred while running the tool.';

export interface Options {
  client?: Client;
  /** withsay session label for use outside runVerified (default `"default"`); runVerified uses the session's id. */
  session?: string;
  tiers?: readonly number[];
  maxRetries?: number;
  onExhausted?: 'allow' | 'raise';
  strict?: boolean;
  errataScope?: 'session' | 'all';
  tools?: Record<string, 'read' | 'write'>;
  /** Outside runVerified: the session has history from before withsay was attached (the trace is partial). */
  resumed?: boolean;
}

interface State {
  client: Client;
  session: string;
  tiers: readonly number[];
  tools: Record<string, 'read' | 'write'> | undefined;
  strict: boolean;
  errataScope: 'session' | 'all';
  onExhausted: 'allow' | 'raise';
  turn: string | null;
  /** Last attempt of runVerified: the guardrail releases unless onExhausted is "raise". */
  final: boolean;
  /** This attempt was already witnessed (an agent-level and the run-level guardrail may both run). */
  gated: boolean;
}

const bound = new AsyncLocalStorage<State>();
const recorders = new Map<string, TraceRecorder>(); // per session label, accumulated across runs in this process
const results = new Map<string, WitnessResult>();

const recorderFor = (session: string): TraceRecorder => {
  let r = recorders.get(session);
  if (!r) recorders.set(session, (r = new TraceRecorder()));
  return r;
};

/** The most recent gate result for a session label (the session's `getSessionId()` under runVerified). */
export function lastResult(session: string): WitnessResult | undefined {
  return results.get(session);
}

/** `tool({ errorFunction: toolError })`: the model and the trace see the real error. */
export const toolError = (_ctx: unknown, err: unknown): string => `ERROR: ${err instanceof Error ? err.message : String(err)}`;

function state(opts: Options): State {
  if (opts.errataScope !== undefined && !['session', 'all'].includes(opts.errataScope)) throw new Error('withsay: errataScope must be "session" or "all"');
  if (opts.onExhausted !== undefined && !['allow', 'raise'].includes(opts.onExhausted)) throw new Error('withsay: onExhausted must be "allow" or "raise"');
  // Earlier calls unseen, or every unlabelled conversation pooled in one trace: never claim full coverage.
  if (opts.resumed || opts.session === undefined) recorderFor(opts.session ?? 'default').markPartial();
  return {
    client: opts.client ?? new Client(),
    session: opts.session ?? 'default',
    tiers: opts.tiers ?? [0],
    tools: opts.tools,
    strict: opts.strict ?? false,
    errataScope: opts.errataScope ?? 'session',
    onExhausted: opts.onExhausted ?? 'allow',
    turn: null,
    final: false,
    gated: false,
  };
}

/** Appends one run's generated items to the recorder. */
function record(rec: TraceRecorder, items: readonly unknown[]): void {
  for (const raw of items) {
    const i = raw as Record<string, any>;
    if (i.type === 'function_call') {
      rec.start(i.callId, i.name, i.arguments);
    } else if (i.type === 'function_call_result') {
      const text = typeof i.output === 'string' ? i.output : i.output?.type === 'text' ? i.output.text : undefined;
      const failed = typeof text === 'string' && (text.startsWith('ERROR:') || text === SDK_TOOL_ERROR);
      rec.end(i.callId, failed ? { error: text, tool: i.name } : { result: text ?? i.output, tool: i.name });
    } else if (typeof i.type === 'string' && i.type.endsWith('_call')) {
      rec.markPartial(); // hosted, computer and shell calls are not traced
    }
  }
}

const PASS = { tripwireTriggered: false, outputInfo: null };

async function gate(st: State, output: unknown, items: readonly unknown[]): Promise<{ tripwireTriggered: boolean; outputInfo: unknown }> {
  if (st.gated) return PASS;
  st.gated = true; // set before the first await: sibling guardrails of this attempt then pass
  const rec = recorderFor(st.session);
  record(rec, items);
  let result: WitnessResult;
  try {
    result = await st.client.witness({
      text: typeof output === 'string' ? output : JSON.stringify(output),
      trace: rec.snapshot(),
      tools: st.tools,
      harness: HARNESS,
      session: st.session,
      turn: st.turn,
      tiers: st.tiers,
    });
  } catch (e) {
    failOpen(e, st.strict);
    return PASS;
  }
  results.set(st.session, result);
  return { tripwireTriggered: result.instruction !== null && (!st.final || st.onExhausted === 'raise'), outputInfo: result };
}

/**
 * Output guardrail (a plain `{name, execute}`, never `defineOutputGuardrail`) that witnesses the final answer; its
 * `outputInfo` is the WitnessResult. Under runVerified the run's options apply, otherwise these.
 */
export function withsayGuardrail(opts: Options = {}): OutputGuardrail<any, any> {
  const own = state(opts);
  return {
    name: 'withsay',
    execute: ({ agentOutput, details }) => gate(bound.getStore() ?? { ...own }, agentOutput, details?.output ?? []),
  };
}

type Instructions = (runContext: RunContext<any>, agent: Agent<any, any>) => string | Promise<string>;

/** Dynamic `instructions`: the base prompt plus the active errata, fetched before every model call. */
export function withErrata(instructions: string | Instructions, opts: Options = {}): (runContext: RunContext<any>, agent: Agent<any, any>) => Promise<string> {
  const own = state(opts);
  return async (runContext, agent) => {
    const base = typeof instructions === 'function' ? await instructions(runContext, agent) : instructions;
    const st = bound.getStore() ?? own;
    try {
      const errata = await st.client.errata(st.errataScope === 'session' ? st.session : null);
      return errata.text ? `${base}\n\n${errata.text}` : base;
    } catch (e) {
      failOpen(e, st.strict);
      return base;
    }
  };
}

/** The `report_completion` tool. It only acknowledges: the guardrail reads its arguments from the trace. */
export const reportCompletion = sdk.tool({
  name: REPORT_COMPLETION_NAME,
  description: REPORT_COMPLETION_DESCRIPTION,
  parameters: structuredClone(REPORT_COMPLETION_SCHEMA) as any,
  strict: false, // optional properties (id, count, ...) are not allowed in strict mode
  execute: async (args: unknown) => {
    const claims = (args as { claims?: unknown } | null)?.claims;
    return reportCompletionAck(Array.isArray(claims) ? claims.length : 0);
  },
});

const RUN_GUARD = withsayGuardrail(); // reads the state runVerified binds

/**
 * `runner.run` with the withsay gate and a bounded send-back loop (§7.3). `session` must be a local Session (a
 * MemorySession is created when omitted). On exhaustion the last answer is released (`onExhausted: "allow"`, the
 * erratum stays active) or WithsayContradicted is thrown (`"raise"`). The last result is `lastResult(sessionId)`.
 */
export async function runVerified(
  agent: Agent<any, any>,
  input: string | AgentInputItem[],
  opts: Omit<Options, 'session'> & { session?: Session; runner?: Runner; context?: unknown; maxTurns?: number } = {},
): Promise<RunResult<any, any>> {
  const session = opts.session ?? new sdk.MemorySession();
  const st = state({ ...opts, session: await session.getSessionId() });
  st.turn = randomUUID();
  if (!recorders.has(st.session) && (await session.getItems(1)).length > 0) recorderFor(st.session).markPartial(); // earlier history
  const runner = opts.runner ?? new sdk.Runner({ outputGuardrails: [RUN_GUARD] });
  const start = opts.runner ? agent.clone({ outputGuardrails: [...agent.outputGuardrails, RUN_GUARD] }) : agent;
  const runOpts: Record<string, unknown> = { session };
  if (opts.context !== undefined) runOpts.context = opts.context;
  if (opts.maxTurns !== undefined) runOpts.maxTurns = opts.maxTurns;
  const maxRetries = opts.maxRetries ?? 2;
  return bound.run(st, async () => {
    for (let attempt = 0; ; attempt++) {
      st.final = attempt >= maxRetries;
      st.gated = false;
      try {
        return await runner.run(start, input, runOpts);
      } catch (e) {
        if (e instanceof sdk.GuardrailExecutionError && e.error instanceof WithsayError) throw e.error;
        const info = e instanceof sdk.OutputGuardrailTripwireTriggered ? e.result.output.outputInfo : undefined;
        if (!(info instanceof WitnessResult) || info.instruction === null) {
          recorderFor(st.session).markPartial(); // the guardrail never saw this run's tool calls
          throw e;
        }
        if (st.final) throw new WithsayContradicted(info);
        input = info.instruction; // the session already holds this attempt's tool calls
      }
    }
  });
}
