# C4 Level 2: Container

The runnable, buildable, and deployable units inside `any-a2a`.

```mermaid
C4Container
    title Container diagram for any-a2a

    Person(operator, "Operator", "Runs just recipes or the binary")
    Person(client, "A2A client", "Calls the server over HTTP")

    Container_Boundary(repo, "any-a2a") {
        Container(cmd, "src/main.rs", "Rust binary", "Entry point; calls any_a2a::cli::run")
        Container(lib, "src/lib.rs", "Rust library", "CLI, config, server, executor, adapters, image policy, task store")
        Container(server, "src/server.rs", "HTTP server", "Agent Card routes, JSON-RPC and HTTP+JSON dispatch, bearer auth, push")
        Container(adapters, "src/adapters", "Adapter modules", "Subprocess and HTTP backends behind the Agent trait")
        Container(store, "src/task_store.rs", "In-memory store", "Keeps the 1000 newest finished tasks")
        Container(justfile, "justfile", "just", "Build, test, lint, coverage, vuln, pre-commit")
        Container(dockerfile, "Dockerfile", "Container image", "Multi-stage build, distroless non-root runtime")
        Container(pagesworkflow, ".github/workflows/pages.yaml", "GitHub Actions", "Renders C4 Mermaid sources to GitHub Pages")
    }

    System_Ext(agent_cli, "Agent CLIs", "claude, codex, agy, pi, omp, openclaw, dsh")
    System_Ext(http_service, "HTTP services", "n8n, Ollama")
    System_Ext(actions, "GitHub Actions", "CI: lint, test, coverage, vuln, dockerlint, cross builds")

    Rel(operator, cmd, "Runs")
    Rel(operator, justfile, "Runs recipes")
    Rel(client, server, "HTTP requests")
    Rel(cmd, lib, "Calls cli::run")
    Rel(server, lib, "Uses executor and card modules")
    Rel(server, store, "Reads and writes tasks")
    Rel(lib, adapters, "Builds the configured adapter")
    Rel(adapters, agent_cli, "Spawns process groups")
    Rel(adapters, http_service, "HTTP POST")
    Rel(justfile, cmd, "Builds and tests")
    Rel(actions, justfile, "Runs just recipes")
    Rel(pagesworkflow, pagesworkflow, "Deploys rendered site")
    Rel(dockerfile, cmd, "Packages the binary")
```

## Notes

- `src/main.rs` stays wiring-only; reusable logic lives in `src/lib.rs` and its modules.
- The binary links `a2a-protocol-server`, `a2a-protocol-types`, `tokio`, `clap`, `serde`, `toml`, `reqwest` (rustls), and `command-group`.
