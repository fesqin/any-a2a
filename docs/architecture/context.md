# C4 Level 1: System Context

Who uses `any-a2a` and which external systems it depends on.

```mermaid
C4Context
    title System Context diagram for any-a2a

    Person(operator, "Operator", "Runs any-a2a to expose an agent")
    Person(client, "A2A client", "Discovers the agent card and sends A2A messages")
    System(any_a2a, "any-a2a", "Rust binary and library exposing local agents and HTTP services as A2A 1.0 servers")

    System_Ext(agent_cli, "Agent CLIs", "claude, codex, agy, pi, omp, openclaw, dsh")
    System_Ext(http_service, "HTTP services", "n8n webhooks and Ollama /api/chat")
    System_Ext(push_target, "Push webhook", "Client-registered URL receiving task updates")
    System_Ext(github, "GitHub", "Hosts the repository and runs CI workflows")

    Rel(operator, any_a2a, "Starts serve with config or a CLI subcommand")
    Rel(client, any_a2a, "Fetches the Agent Card and calls JSON-RPC or HTTP+JSON")
    Rel(any_a2a, agent_cli, "Spawns and streams subprocess I/O")
    Rel(any_a2a, http_service, "POSTs requests and reads NDJSON/JSON responses")
    Rel(any_a2a, push_target, "POSTs task update notifications")
    Rel(github, any_a2a, "Builds, lints, tests, and scans")
```

## Notes

- `any-a2a` is the system boundary. Agent CLIs and HTTP services are external backends behind adapters.
- There is no database: tasks are kept in memory, bounded to 1000 finished tasks.
