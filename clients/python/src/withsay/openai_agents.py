"""OpenAI Agents SDK adapter (frameworks.md §8.4): output guardrail gate, hook trace, bounded send-back loop.

    agent = Agent(name="ops", instructions=with_errata(BASE), tools=[refund, report_completion])
    result = await run_verified(agent, "Refund order A-17", session=SQLiteSession("user-42"))

`run_verified` adds the withsay output guardrail at run level (so it also covers handoff targets), records
every tool call through `WithsayHooks` (wrapping any `hooks=` you pass), and on a contradiction re-runs with
the instruction as the next user message on the same local session, at most `max_retries` times. Outside
`run_verified`, attach `withsay_guardrail()` and `WithsayHooks()` yourself with the same `session=` label:
the guardrail then trips on every contradiction and the loop is yours. Pass `resumed=True` when that session
has history from before withsay was attached; without a `session=` label the trace is pooled and partial.

Tool errors: the SDK replaces a raising tool's exception with a fixed sentinel string. The trace still marks
that call as failed, but only `@function_tool(failure_error_function=tool_error)` records the real message.
A custom error function must keep the `ERROR:` prefix, or failed calls look successful.

Checked against openai-agents 0.27.0 (offline, `agents.testing.ScriptedModel`):
- Hook `ctx` is a `ToolContext` (`tool_call_id`, `tool_arguments` JSON) for function tools; `on_tool_start`
  fires in call order, `on_tool_end` in completion order; `on_tool_end` gets the tool's Python value.
- Output guardrails run in `asyncio.create_task`, so a `ContextVar` set before `Runner.run` is visible in
  guardrails, hooks, tools and dynamic instructions; exceptions raised there propagate unwrapped.
- After a tripwire the session keeps the tool calls and drops the rejected answer; dynamic `instructions`
  are called on every model call; `Session.session_id` is the session label.
- Output guardrails with `conversation_id`/`previous_response_id`/`auto_previous_response_id` raise
  `UserError` on Responses models, so `run_verified` refuses them up front.
Unsupported (untested): streaming (`Runner.run_streamed`) and structured `output_type` agents.
"""

from __future__ import annotations

import asyncio
import copy
import dataclasses
import inspect
import json
import uuid
from collections.abc import Awaitable, Callable
from contextvars import ContextVar
from typing import Any

try:
    from agents import (
        Agent,
        FunctionTool,
        GuardrailFunctionOutput,
        OutputGuardrail,
        OutputGuardrailTripwireTriggered,
        RunConfig,
        RunContextWrapper,
        RunHooks,
        Runner,
        RunResult,
        SQLiteSession,
        Tool,
    )
    from agents.memory import Session
except ImportError as e:  # pragma: no cover
    raise ImportError(
        "withsay.openai_agents needs the openai-agents extra: pip install 'withsay[openai-agents]'"
    ) from e

from ._proto import WithsayContradicted, WithsayError, WitnessResult
from .claims import (
    REPORT_COMPLETION_DESCRIPTION,
    REPORT_COMPLETION_NAME,
    REPORT_COMPLETION_SCHEMA,
    report_completion_ack,
)
from .client import AsyncClient, Client, fail_open
from .trace import TraceRecorder

TESTED_WITH = "openai-agents 0.27.0"
CAPABILITIES = frozenset({"send_back", "errata_inject"})
HARNESS = "openai-agents"
SDK_TOOL_ERROR = "An error occurred while running the tool."  # agents.tool.default_tool_error_function
_SERVER_MANAGED = ("conversation_id", "previous_response_id", "auto_previous_response_id")

Instructions = Callable[[RunContextWrapper[Any], Agent[Any]], Any]

_recorders: dict[str, TraceRecorder] = {}  # per session label, accumulated across runs in this process
_last: dict[str, WitnessResult] = {}


def last_result(session: str) -> WitnessResult | None:
    """The most recent gate result for a session label (the SDK `session.session_id` under `run_verified`)."""
    return _last.get(session)


def tool_error(ctx: RunContextWrapper[Any], err: Exception) -> str:
    """`@function_tool(failure_error_function=tool_error)`: the model and the trace see the real error."""
    return f"ERROR: {err}"


@dataclasses.dataclass
class _State:
    client: Client | AsyncClient
    session: str
    tiers: tuple[int, ...] = (0,)
    tools: dict[str, str] | None = None
    strict: bool = False
    errata_scope: str = "session"
    on_exhausted: str = "allow"
    turn: str | None = None
    final: bool = False  # last attempt of run_verified: the guardrail releases unless on_exhausted="raise"
    gated: bool = False  # this attempt was already witnessed (agent- and run-level guardrails may both run)

    @property
    def recorder(self) -> TraceRecorder:
        return _recorders.setdefault(self.session, TraceRecorder())


_current: ContextVar[_State | None] = ContextVar("withsay_openai_agents", default=None)


def _state(
    *,
    client: Client | AsyncClient | None = None,
    session: str | None = None,
    tiers: tuple[int, ...] = (0,),
    tools: dict[str, str] | None = None,
    strict: bool = False,
    errata_scope: str = "session",
    on_exhausted: str = "allow",
    max_retries: int = 2,
    resumed: bool = False,
) -> _State:
    """Validated §7.3 options. `max_retries` only matters to run_verified; `resumed` and `session` to unbound use."""
    if errata_scope not in ("session", "all"):
        raise ValueError('errata_scope must be "session" or "all"')
    if on_exhausted not in ("allow", "raise"):
        raise ValueError('on_exhausted must be "allow" or "raise"')
    st = _State(client or Client(), session or "default", tiers, tools, strict, errata_scope, on_exhausted)
    if resumed or session is None:  # earlier calls unseen, or every unlabelled conversation pooled in one trace
        st.recorder.mark_partial()
    return st


def _check_hosted(rec: TraceRecorder, agent: Agent[Any]) -> None:
    """Hosted tools (WebSearchTool, FileSearchTool, CodeInterpreterTool, HostedMCPTool, ...) run server-side and
    never reach the hooks: an agent that has one cannot have a full trace."""
    if any(not isinstance(t, FunctionTool) for t in agent.tools):
        rec.mark_partial()


async def _call(client: Client | AsyncClient, method: str, *args: Any, **kwargs: Any) -> Any:
    fn = getattr(client, method)
    if inspect.iscoroutinefunction(fn):
        return await fn(*args, **kwargs)
    return await asyncio.to_thread(fn, *args, **kwargs)


class WithsayHooks(RunHooks[Any]):
    """Records every function-tool call into the session trace, then forwards each event to `inner`."""

    def __init__(self, inner: RunHooks[Any] | None = None, **options: Any) -> None:
        self.inner = inner
        self._own = _state(**options)

    def _rec(self) -> TraceRecorder:
        return (_current.get() or self._own).recorder

    async def on_tool_start(self, context: RunContextWrapper[Any], agent: Agent[Any], tool: Tool) -> None:
        call_id = getattr(context, "tool_call_id", None)
        if call_id is None:  # hosted/computer tools carry no call id: the trace is incomplete
            self._rec().mark_partial()
        else:
            self._rec().start(call_id, tool.name, getattr(context, "tool_arguments", None) or "{}")
        if self.inner:
            await self.inner.on_tool_start(context, agent, tool)

    async def on_tool_end(self, context: RunContextWrapper[Any], agent: Agent[Any], tool: Tool, result: Any) -> None:
        call_id = getattr(context, "tool_call_id", None)
        if call_id is not None:
            if isinstance(result, str) and (result.startswith("ERROR:") or result == SDK_TOOL_ERROR):
                self._rec().end(call_id, error=result)
            else:
                self._rec().end(call_id, result=result)
        if self.inner:
            await self.inner.on_tool_end(context, agent, tool, result)

    async def on_llm_start(
        self, context: RunContextWrapper[Any], agent: Agent[Any], system_prompt: str | None, input_items: list[Any]
    ) -> None:
        if self.inner:
            await self.inner.on_llm_start(context, agent, system_prompt, input_items)

    async def on_llm_end(self, context: RunContextWrapper[Any], agent: Agent[Any], response: Any) -> None:
        if self.inner:
            await self.inner.on_llm_end(context, agent, response)

    async def on_agent_start(self, context: Any, agent: Agent[Any]) -> None:
        _check_hosted(self._rec(), agent)
        if self.inner:
            await self.inner.on_agent_start(context, agent)

    async def on_agent_end(self, context: Any, agent: Agent[Any], output: Any) -> None:
        if self.inner:  # Python fires this before the output guardrails: it does not mean "accepted"
            await self.inner.on_agent_end(context, agent, output)

    async def on_handoff(self, context: RunContextWrapper[Any], from_agent: Agent[Any], to_agent: Agent[Any]) -> None:
        if self.inner:
            await self.inner.on_handoff(context, from_agent, to_agent)


async def _gate(st: _State, output: Any) -> GuardrailFunctionOutput:
    if st.gated:
        return GuardrailFunctionOutput(output_info=None, tripwire_triggered=False)
    st.gated = True  # set before the first await: sibling guardrails of this attempt then pass
    try:
        result: WitnessResult = await _call(
            st.client, "witness", text=output if isinstance(output, str) else str(output),
            trace=st.recorder.snapshot(), tools=st.tools, harness=HARNESS, session=st.session, turn=st.turn,
            tiers=st.tiers,
        )  # fmt: skip
    except WithsayError as e:
        fail_open(e, strict=st.strict)
        return GuardrailFunctionOutput(output_info=None, tripwire_triggered=False)
    _last[st.session] = result
    trip = result.instruction is not None and (not st.final or st.on_exhausted == "raise")
    return GuardrailFunctionOutput(output_info=result, tripwire_triggered=trip)


def withsay_guardrail(**options: Any) -> OutputGuardrail[Any]:
    """Output guardrail that witnesses the final answer; its `output_info` is the `WitnessResult`.

    Under `run_verified` the run's options apply; otherwise these options do, and it trips on every
    contradiction (catch `OutputGuardrailTripwireTriggered` and send `output_info.instruction` back).
    """
    own = _state(**options)

    async def withsay(ctx: RunContextWrapper[Any], agent: Agent[Any], output: Any) -> GuardrailFunctionOutput:
        st = _current.get()
        if st is None:
            own.gated = False  # unbound: every run is its own attempt
            st = own
        _check_hosted(st.recorder, agent)
        return await _gate(st, output)

    return OutputGuardrail(guardrail_function=withsay, name="withsay")


def with_errata(instructions: str | Instructions | None, **options: Any) -> Callable[..., Awaitable[str]]:
    """Dynamic `instructions`: the base prompt plus the active errata, fetched before every model call."""
    own = _state(**options)

    async def build(ctx: RunContextWrapper[Any], agent: Agent[Any]) -> str:
        base = instructions(ctx, agent) if callable(instructions) else instructions
        if inspect.isawaitable(base):
            base = await base
        base = base or ""
        st = _current.get() or own
        try:
            errata = await _call(st.client, "errata", st.session if st.errata_scope == "session" else None)
        except WithsayError as e:
            fail_open(e, strict=st.strict)
            return str(base)
        return f"{base}\n\n{errata.text}" if errata.text else str(base)

    return build


async def _ack(ctx: Any, args: str) -> str:
    # Only acknowledges: the guardrail reads this call's arguments from the trace.
    try:
        return report_completion_ack(json.loads(args))
    except ValueError:
        return report_completion_ack(None)


report_completion = FunctionTool(
    name=REPORT_COMPLETION_NAME,
    description=REPORT_COMPLETION_DESCRIPTION,
    params_json_schema=copy.deepcopy(REPORT_COMPLETION_SCHEMA),
    on_invoke_tool=_ack,
    strict_json_schema=False,  # optional properties (id, count, ...) are not allowed in strict mode
)

_RUN_GUARD = withsay_guardrail()  # run-level instance used by run_verified; it always reads the bound state


async def run_verified(
    agent: Agent[Any],
    input: str | list[Any],
    *,
    session: Session | None = None,
    hooks: RunHooks[Any] | None = None,
    run_config: RunConfig | None = None,
    client: Client | AsyncClient | None = None,
    tiers: tuple[int, ...] = (0,),
    max_retries: int = 2,
    on_exhausted: str = "allow",
    strict: bool = False,
    errata_scope: str = "session",
    tools: dict[str, str] | None = None,
    **runner_kwargs: Any,
) -> RunResult:
    """`Runner.run` with the withsay gate and a bounded send-back loop (§7.3).

    `session` must be a local `Session` (an in-memory `SQLiteSession` is created when omitted); its
    `session_id` is the withsay session. Remaining keyword arguments go to `Runner.run`. On exhaustion the
    last answer is released (`on_exhausted="allow"`, the erratum stays active) or `WithsayContradicted` is
    raised (`"raise"`). The last result is `last_result(session.session_id)`.
    """
    if bad := [k for k in _SERVER_MANAGED if runner_kwargs.get(k)]:
        raise ValueError(f"run_verified needs a local Session; {bad[0]} keeps rejected answers server-side")
    if session is None:
        session = SQLiteSession(uuid.uuid4().hex)
    st = _state(client=client, session=session.session_id, tiers=tiers, tools=tools, strict=strict,
                errata_scope=errata_scope, on_exhausted=on_exhausted)  # fmt: skip
    st.turn = uuid.uuid4().hex
    if st.session not in _recorders:
        _recorders[st.session] = rec = TraceRecorder()
        if await session.get_items(limit=1):
            rec.mark_partial()  # history from before withsay was attached
    cfg = run_config or RunConfig()
    cfg = dataclasses.replace(cfg, output_guardrails=[*(cfg.output_guardrails or []), _RUN_GUARD])
    run_hooks = hooks if isinstance(hooks, WithsayHooks) else WithsayHooks(hooks)
    token = _current.set(st)
    try:
        for attempt in range(max_retries + 1):
            st.final, st.gated = attempt == max_retries, False
            try:
                return await Runner.run(agent, input, session=session, hooks=run_hooks, run_config=cfg,
                                        **runner_kwargs)  # fmt: skip
            except OutputGuardrailTripwireTriggered as e:
                result = e.guardrail_result.output.output_info
                if not isinstance(result, WitnessResult) or result.instruction is None:
                    raise  # another guardrail tripped
                if st.final:
                    raise WithsayContradicted(result) from e
                input = result.instruction  # the session already holds this attempt's tool calls
    finally:
        _current.reset(token)
    raise AssertionError("unreachable")  # pragma: no cover


__all__ = [
    "CAPABILITIES",
    "HARNESS",
    "SDK_TOOL_ERROR",
    "TESTED_WITH",
    "WithsayHooks",
    "last_result",
    "report_completion",
    "run_verified",
    "tool_error",
    "with_errata",
    "withsay_guardrail",
]
