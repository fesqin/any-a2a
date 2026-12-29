# any-a2a

![any-a2a](docs/assets/banner.svg)

Expose local coding agents and HTTP services as [A2A 1.0](https://a2a-protocol.org/) servers from one Rust binary. A Rust rewrite of [hybroai/a2a-adapter](https://github.com/hybroai/a2a-adapter).

![How it works](docs/assets/flow.svg)

## Quick start

```sh
cargo build --release --bin any-a2a   # or grab a binary from Releases
./target/release/any-a2a omp --cwd . --port 9000
```

The Agent Card is served at `/.well-known/agent-card.json`. Adapters: `claude`, `codex`, `antigravity`, `pi`, `omp`, `openclaw`, `dsh`, `n8n`, `ollama`, `command`.

## Example

```toml
# any-a2a.toml
[server]
allowed_hosts = ["agent.example.com"]

[adapter]
type = "omp"
```

```sh
export A2A_AUTH_TOKEN=change-me
any-a2a serve --config any-a2a.toml
```

Point a reverse proxy at `http://127.0.0.1:9000` and call `https://agent.example.com/` with `A2A-Version: 1.0` and `Authorization: Bearer ***

## Agent install prompt

```text
Install any-a2a from https://github.com/fesqin/any-a2a: build `cargo build --release --bin any-a2a` (Rust 1.100.1+) or download a release binary, then run `any-a2a omp --cwd . --port 9000` and verify `/.well-known/agent-card.json` responds.
```

Docs: [Configuration](docs/configuration.md) · [Architecture](docs/architecture) · `any-a2a --help`

License: AGPL-3.0
