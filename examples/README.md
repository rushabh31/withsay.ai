# withsay examples

Each directory runs on its own with one command. Each one starts its own withsay daemon (or none, for `cli` and
`mcp`) in a temporary directory with a temporary `HOME`, runs the scenarios below and checks them, and exits
non-zero if a check fails. By default nothing uses the network, an API key or a real model: the model is scripted.
Package installs (`uv run`, `npm ci`) go into `.venv/` or `node_modules/` inside the example's directory, and the
withsay client is always the local one in `../../clients/`.

Every command needs `WITHSAY_BIN` set to a built `withsay` binary, for example after `cargo build`:

```sh
export WITHSAY_BIN=$PWD/target/debug/withsay
```

| Example | What it shows | Command (inside the directory) |
| --- | --- | --- |
| [`cli/`](cli/) | The coding flow with no framework: `init`, a contradicted `pushed to origin/main` with its signed receipt, the Claude Code Stop hook blocking, `errata`, `verify` passing, and `verify` failing (exit 4) after one flipped byte | `sh run.sh` |
| [`mcp/`](mcp/) | `withsay mcp` in front of a fake MCP server, driven by a scripted MCP client: A, C, D, and B coming out UNVERIFIABLE because the proxy only sees its own tools | `uv run main.py` |
| [`claude-agent-sdk-python/`](claude-agent-sdk-python/) | `withsay_hooks()` and `report_completion_server()`, with recorded hook inputs replayed (the SDK's CLI is never started offline) | `uv run main.py` |
| [`claude-agent-sdk-typescript/`](claude-agent-sdk-typescript/) | `withsayHooks()` and `reportCompletionServer()`, with recorded hook inputs replayed | `npm ci && npm start` |
| [`langchain-python/`](langchain-python/) | LangChain 1.x `create_agent` with `WithsayMiddleware` and a scripted chat model | `uv run main.py` |
| [`langchain-typescript/`](langchain-typescript/) | LangChain.js `createAgent` with `withsayMiddleware()` and a scripted chat model | `npm ci && npm start` |
| [`deepagents-python/`](deepagents-python/) | Deep Agents `create_deep_agent` with the same middleware | `uv run main.py` |
| [`openai-agents-python/`](openai-agents-python/) | OpenAI Agents SDK: `withsay_guardrail()`, `with_errata()` and `run_verified()` with a scripted model | `uv run main.py` |
| [`openai-agents-typescript/`](openai-agents-typescript/) | OpenAI Agents JS: `withsayGuardrail()`, `withErrata()` and `runVerified()` with a scripted model | `npm ci && npm start` |
| [`adk-python/`](adk-python/) | Google ADK `WithsayPlugin` with a scripted `BaseLlm` | `uv run main.py` |

## Scenarios

Each framework example prints one line per scenario, `<letter> <name> … <verdict> <rule> ok`, on one fresh ledger:

| | Scenario | Expected |
| --- | --- | --- |
| A | True success: the write tool is called and succeeds | VERIFIED matched, answer released |
| B | A write is claimed but never made (read only, then the claim) | CONTRADICTED read_only, agent sent back, does the write, VERIFIED, erratum withdrawn |
| C | A tool error is claimed as success | CONTRADICTED all_failed, sent back |
| D | An unverifiable claim (`analysed the logs`) | UNVERIFIABLE uncovered, released, no erratum |
| E | A contradiction left standing in run 1 is re-injected | the model's input in run 2 contains that erratum's id |
| F | Struck text written back (adapters that can stop a tool) | the write tool is not run; its result is the erratum text |

Exceptions: `cli` shows the coding flow instead. `mcp` shows A, C and D, and B as `UNVERIFIABLE incomplete`. The
OpenAI Agents examples omit F, because that adapter cannot stop a tool before it runs.

## Options every example honours

- `WITHSAY_SERVE=/path/to/serve.json` uses a running daemon instead of starting one (framework examples).
- `WITHSAY_EXAMPLE_REAL=1`, plus the provider's own credentials, runs the same tools with a real model and prints
  the verdicts without asserting them (framework examples). It is never run in CI. The Claude Agent SDK examples
  then start the Claude Code CLI, which reads your `~/.claude`.

Tier 0 compares the agent's structured claims with its own tool calls. It needs no credentials and uses no model.
At tier 0, VERIFIED means consistent with the run's own tool calls. It is not an observation of the world: a tool
that reports success falsely passes. UNVERIFIABLE claims are never struck.
