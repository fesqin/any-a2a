# any-a2a

Expose local coding agents and HTTP services as [A2A 1.0](https://a2a-protocol.org/) servers. `any-a2a` is a Rust rewrite of [hybroai/a2a-adapter](https://github.com/hybroai/a2a-adapter) v0.4.9: it serves an Agent Card, JSON-RPC 2.0 and HTTP+JSON (REST) bindings, streaming over SSE, bearer auth, push notifications, image input and task lifecycle semantics from one binary.

## Requirements

- Rust 1.100.1 or newer, pinned in `.rust-toolchain.toml`
- `just` 1.60.0 or newer (for the development recipes)

Dev tools (`cargo-audit` v0.23.0, `cargo-llvm-cov` v0.9.4) are installed under `bin/` on demand and all together by `just tools`. Every version is pinned in the `justfile`. `bin/` is git-ignored, so no global install is required.

## Install and build

```sh
cargo build --release --bin any-a2a      # target/release/any-a2a
just build                               # also copies to bin/any-a2a
```

No OpenSSL and no native-tls: HTTP and TLS use a pure-Rust stack (`rustls` with bundled `webpki-roots`; `ring` supplies the low-level crypto).

### Prebuilt binaries

Pushing a tag `vX.Y.Z` (matching `Cargo.toml` version) publishes `any-a2a-vX.Y.Z-<target>.tar.gz` archives and `SHA256SUMS` to GitHub Releases for:

- `x86_64-unknown-linux-musl`
- `aarch64-unknown-linux-musl`
- `armv7-unknown-linux-gnueabihf`
- `x86_64-apple-darwin`
- `aarch64-apple-darwin`
- `x86_64-pc-windows-msvc`

Each archive contains the `any-a2a` binary at its root (`any-a2a.exe` on Windows). Verify downloads with `sha256sum -c SHA256SUMS`.

### Raspberry Pi (aarch64 / armv7, gnu or musl)

```sh
# Native build on the Pi (Rust via rustup or your distro package):
cargo build --release --bin any-a2a

# Cross-compile from a workstation with cross (Docker required):
cargo install cross --locked
cross build --release --locked --target aarch64-unknown-linux-musl --bin any-a2a
cross build --release --locked --target armv7-unknown-linux-gnueabihf --bin any-a2a
```

CI runs the two `cross` builds above on every push and pull request.

### Termux (Android aarch64)

```sh
pkg install rust clang
cargo build --release --locked --bin any-a2a
./target/release/any-a2a --help
```

`any-a2a` uses `rustls` with bundled roots, so no system TLS library is needed. Process-group handling uses POSIX process groups, which Termux supports.

## Quick start

Serve a generic command (prompt on stdin, stdout is the reply):

```sh
cat > any-a2a.toml <<'TOML'
[server]
host = "127.0.0.1"
port = 9000
auth_token_env = "A2A_AUTH_TOKEN"

[agent]
name = "Echo"
description = "Echoes the prompt"
working_dir = "."

[adapter]
type = "command"
executable = "cat"
TOML

export A2A_AUTH_TOKEN=change-me
any-a2a serve --config any-a2a.toml
```

Or serve a coding-agent CLI directly (native agent flags go after `--`):

```sh
any-a2a claude --cwd . --port 9010
any-a2a codex  --cwd . --port 9011 -- --model gpt-5
any-a2a omp    --cwd . --port 9012 --model provider/model --approval-mode write
any-a2a pi     --cwd . --port 9013 --session-id my-session
any-a2a openclaw --cwd . --port 9014 --thinking low
any-a2a dsh    --cwd . --port 9015
```

Discovery:

```sh
curl -s http://127.0.0.1:9000/.well-known/agent-card.json
curl -s http://127.0.0.1:9000/.well-known/agent.json
```

JSON-RPC request (A2A 1.0 method names):

```sh
curl -s -X POST http://127.0.0.1:9000/ \
  -H 'Content-Type: application/json' \
  -H 'A2A-Version: 1.0' \
  -H 'Authorization: Bearer change-me' \
  -d '{"jsonrpc":"2.0","id":1,"method":"SendMessage","params":{"message":{"role":"ROLE_USER","messageId":"m1","parts":[{"text":"hello"}]}}}'
```

Supported JSON-RPC methods: `SendMessage`, `SendStreamingMessage`, `GetTask`, `ListTasks`, `CancelTask`, `SubscribeToTask`, `CreateTaskPushNotificationConfig`, `GetTaskPushNotificationConfig`, `ListTaskPushNotificationConfigs`, `DeleteTaskPushNotificationConfig`, `GetExtendedAgentCard`. The HTTP+JSON binding (`POST /message:send`, `POST /message:stream`, `GET /tasks`, `GET /tasks/{id}`, `POST /tasks/{id}:cancel`, `GET|POST /tasks/{id}:subscribe`, push config routes, `GET /extendedAgentCard`) is served on the same port.

`A2A-Version: 1.0` (or the `A2A-Version` query parameter) is required on data-plane requests; a missing or unsupported version is rejected with `VersionNotSupported`. The public agent card needs no version header or token.

## CLI reference

Every agent subcommand accepts:

| Option | Description |
| --- | --- |
| `--cwd <DIR>` | Working directory for the agent (default `.`) |
| `--host <HOST>` | Bind host (default `127.0.0.1`) |
| `--port <PORT>` | Bind port, 1..65535 (default `9000`) |
| `--auth-token <TOKEN>` | Bearer token; overrides `A2A_AUTH_TOKEN` |
| `--push-notifications` / `--no-push-notifications` | Enable push notification support (default off) |
| `--allow-private-push-urls` / `--no-allow-private-push-urls` | Allow private webhook URLs (default off) |
| `--expose-error-details` | Include internal error details in client messages |
| `--timeout <SECONDS>` | Per-run timeout (default `600`) |
| `--name <NAME>`, `--description <TEXT>` | Agent Card identity; defaults are `<Product> (<folder>)` and `<Product> agent working in <folder>` |
| `--skill <JSON>` | Repeatable skill object with `id`, `name`, `description`, `tags`, optional `examples` |
| `--log-level <LEVEL>` | Server log level (default `warning`) |
| `-q/--quiet`, `-v/--verbose`, `--debug` | Terminal activity verbosity |
| `--executable <PATH>` | Agent CLI executable |

Agent-specific options: `pi` (`--session-id`, `--session-dir`), `omp` (`--model`, `--approval-mode`, `--session-dir`), `openclaw` (`--session-id`, `--agent-id`, `--thinking`, `--media-output`), `dsh` (`--profile`, `--provider`, `--model`, `--reasoning-effort`, `--max-tokens`, `--dsh-home`, `--startup-timeout`). Image input (`--image-input`, `--image-mime-type`) is available on `claude`, `codex`, `pi` and `omp`.

Native agent arguments after `--` are validated against each CLI's managed flags (a second `--`, managed options, glued short options for codex/claude/antigravity/openclaw, codex subcommands `resume`/`review`, omp bare subcommands, and any argument for `dsh` are rejected).

`any-a2a serve --config <FILE>` loads a TOML configuration file; CLI flags override file values. See [docs/configuration.md](docs/configuration.md) for the complete schema and example.

## Configuration

See [docs/configuration.md](docs/configuration.md). Unknown fields are rejected, port and timeout ranges are validated, the working directory must exist, and tokens must be printable ASCII.

## Server behavior

- **Agent Card**: `/.well-known/agent-card.json` and legacy `/.well-known/agent.json`, A2A 1.0 shape plus legacy top-level `url`, `preferredTransport`, `protocolVersion`, and always-present `skills`.
- **Auth**: `Authorization: Bearer <token>` with constant-time comparison; the card stays public. The token is removed from child processes' environment.
- **Tasks**: in-memory store bounded to the 1000 newest finished tasks; active tasks are never evicted. Cancel kills the running agent's process tree (Unix process group, Windows job object) and emits `canceled` (or `failed` when cancel cannot settle).
- **Streaming**: SSE events for `SendStreamingMessage` and `SubscribeToTask`.
- **Push notifications**: off by default; enabled configs reject non-http(s) and private/loopback/link-local/metadata URLs unless `allow_private_push_urls` is set. URLs are checked at config time and at connection time with pinned resolved addresses.
- **acceptedOutputModes**: exact match, `type/*`, `*/*`, bare `text` means `text/*`, MIME parameters ignored; untyped parts pass only for `*/*` (data without a media type is `application/json`). If every part is filtered the task fails with `The agent's response has no parts in the accepted output modes.`
- **Error details**: hidden by default (`Agent execution failed (task <id>). Details are in the server log.`); user-facing errors and timeouts are always shown.
- **Image input**: inline base64 image parts only, MIME allowlist (default png/jpeg/webp/gif), static images only, max 10 images, 3 MiB each, 16 MiB total, 8000 px per side, 16M pixels. Validation is header/trailer based (no full decode). Enabled types are advertised in the Agent Card.

## Adapters

| Type | Backend | Streaming | Images |
| --- | --- | --- | --- |
| `claude` | Claude Code CLI (`stream-json`, resume per context, stale-session recovery) | yes | yes |
| `codex` | `codex exec` JSONL (resume, images, nonblank text rule) | no | yes |
| `antigravity` | `agy` CLI (`stream-json`, conversations) | yes | no |
| `pi` | `pi --mode rpc` JSONL (persistent session, abort/cancel, images) | yes | yes |
| `omp` | `omp --mode rpc` JSONL (persistent session, abort/settle, cost cap, images) | yes | yes |
| `openclaw` | `openclaw agent --local --json` (thinking, agent id, session, media output) | no | no |
| `dsh-headless` | `dsh --profile headless` with task on stdin | no | no |
| `n8n` | webhook HTTP with payload template, retries and output mapping | no | no |
| `ollama` | HTTP `/api/chat` with NDJSON streaming | yes | no |
| `command` | Generic subprocess: argv, prompt on stdin, stdout response | no | no |

Rust callers can implement the public `Agent` trait (`invoke`, `stream`, `cancel`) and serve it with `any_a2a::server::serve` / `bind`, analogous to the Python `serve_agent` / `to_a2a`.

### Not ported

- Python in-process framework adapters: LangChain, LangGraph, CrewAI, Hermes Python `AIAgent`, DeepSeek Harness Python SDK and the Python callable adapter. Use `command` for external programs or implement the Rust `Agent` trait.
- Deprecated v0.1 API (`client.py` / `adapter.py`).
- n8n `fetch_file_urls` and `encode_files_base64=false` URL-only forwarding: multimodal n8n sends inline image bytes as base64; URL fetching is not performed.
- pi/omp full extension-UI handling beyond answering blocking prompts as cancelled, and per-adapter startup polling beyond the documented ready/open checks (abort and settle are implemented; grace kill after cancel is time-bounded).
- A2A v0.3 JSON-RPC method names (`message/send`, `tasks/get`, ...) and v0.3 part/state encodings. The server speaks A2A 1.0; v0.3 clients must migrate. (Legacy top-level card fields `url`/`preferredTransport`/`protocolVersion` are still emitted.)

## Layout

```txt
src/main.rs            entry point (wiring only)
src/lib.rs             library crate root and public re-exports
src/cli.rs             clap CLI, config loading, argument validation
src/config.rs          TOML schema, validation, CLI overrides
src/server.rs          server bind/serve, card routes, handler wiring
src/executor.rs        AgentExecutor bridging Agent trait and A2A events
src/card.rs            Agent Card construction and legacy fields
src/auth.rs            bearer auth interceptor
src/push.rs            push URL validation and safe push sender/store
src/task_store.rs      bounded in-memory task store (1000 finished tasks)
src/agent.rs           public Agent trait and request/result types
src/process.rs         process-group subprocess runtime (timeout/cancel/env)
src/image_input.rs     image input policy and static header validation
src/output_modes.rs    acceptedOutputModes normalization and filtering
src/display.rs         terminal activity display and redaction
src/adapters/          claude, codex, antigravity, pi, omp, openclaw, dsh, n8n, ollama, command
tests/                 localhost server and adapter integration tests
docs/architecture/     C4 diagrams as Mermaid source
docs/configuration.md  configuration reference and complete example
```

## Commands

| Command | Purpose |
| --- | --- |
| `just build` | Build `bin/any-a2a` |
| `just run` | Run the application |
| `just test` | Run unit, integration, and doc tests |
| `just coverage` | Generate a code coverage report |
| `just coverage-check` | Enforce the coverage floor (`COVERAGE_MIN`, default 80) |
| `just tools` | Install pinned `cargo-audit` and `cargo-llvm-cov` into `bin/` |
| `just lint` | Check `justfile` formatting, `cargo fmt --check`, and Clippy (warnings denied) |
| `just lint-fix` | Apply formatting and Clippy autofixes |
| `just vuln` | `cargo audit` |
| `just pre-commit` | Lint, test, and coverage floor; what the git hook runs |
| `just clean` | Remove `bin/` and coverage output |

## CI

- `.github/workflows/ci.yaml` — lint, test matrix (Ubuntu, macOS, Windows with coverage floor on Linux), vulnerability check, and cross-compile checks for `aarch64-unknown-linux-musl` and `armv7-unknown-linux-gnueabihf`.
- `.github/workflows/release.yml` — builds and publishes prebuilt binaries on `v*` tags.
- `.github/workflows/codeql.yaml` — CodeQL for Rust.
- `.github/workflows/pages.yaml` — renders `docs/architecture/*.md` Mermaid diagrams to GitHub Pages.
- `.github/workflows/dependabot-automerge.yaml` — auto-merges Dependabot pull requests after required checks.

Contributor rules live in [AGENTS.md](AGENTS.md).
