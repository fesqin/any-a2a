# C4 Level 3: Component

The modules of `src/lib.rs` and how they connect.

```mermaid
C4Component
    title Component diagram for any_a2a

    Container_Boundary(lib, "src/lib.rs") {
        Component(cli, "cli", "Rust module", "clap parsing, -- handling, config loading, agent construction")
        Component(config, "config", "Rust module", "TOML schema, validation, overrides, token rules")
        Component(server, "server", "Rust module", "Binds the HTTP server, card routes, handler wiring")
        Component(executor, "executor", "Rust module", "AgentExecutor: status/artifact events, output-mode filtering, errors, cancel")
        Component(agent, "agent", "Rust module", "Agent trait and invoke/stream/cancel types")
        Component(card, "card", "Rust module", "Agent Card construction and legacy fields")
        Component(auth, "auth", "Rust module", "Bearer token interceptor")
        Component(push, "push", "Rust module", "Push URL validation and safe sender/store")
        Component(store, "task_store", "Rust module", "Bounded in-memory task store")
        Component(process, "process", "Rust module", "Process-group subprocess runtime with timeout and cancel")
        Component(image, "image_input", "Rust module", "Image policy, extraction, header validation")
        Component(modes, "output_modes", "Rust module", "acceptedOutputModes normalization and filtering")
        Component(display, "display", "Rust module", "Terminal activity rows and payload redaction")
        Component(adapters, "adapters", "Rust modules", "claude, codex, antigravity, pi, omp, openclaw, dsh, n8n, ollama, command")
    }

    Container_Ext(protocol, "a2a-protocol-server", "Rust crate", "RequestHandler, dispatchers, SSE, push sender")
    Container_Ext(clis, "Agent CLIs", "Processes", "Spawned by CLI adapters")
    Container_Ext(http, "HTTP services", "HTTP", "n8n and Ollama")

    Rel(cli, config, "Loads and resolves")
    Rel(cli, adapters, "Builds the agent")
    Rel(cli, server, "Serves")
    Rel(server, executor, "Wires as AgentExecutor")
    Rel(server, card, "Builds card")
    Rel(server, auth, "Installs bearer interceptor")
    Rel(server, push, "Installs push store and sender")
    Rel(server, store, "Uses bounded task store")
    Rel(server, protocol, "Uses RequestHandler and CombinedDispatcher")
    Rel(executor, agent, "Calls invoke/stream/cancel")
    Rel(executor, image, "Validates attachments")
    Rel(executor, modes, "Filters parts")
    Rel(executor, display, "Reports activity")
    Rel(adapters, agent, "Implements")
    Rel(adapters, process, "Runs subprocess groups")
    Rel(adapters, display, "Reports activity")
    Rel(adapters, clis, "Spawns")
    Rel(adapters, http, "Calls")
```

## Notes

- `Agent` is the public extension point: Rust callers implement `invoke`/`stream`/`cancel` and pass it to `server::serve` or `server::bind`.
- CLI adapters share `adapters::cli_common` (session store, per-context locks, stale-session retry, streaming) and `adapters::rpc` (persistent JSONL RPC for pi/omp).
