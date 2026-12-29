# Configuration

`any-a2a serve --config <FILE>` reads a TOML file. CLI flags override file values; file values override defaults. Unknown fields are rejected.

## Complete example

```toml
[server]
host = "127.0.0.1"                 # default
port = 9000                        # 1..65535, default 9000
timeout = 600.0                    # seconds, > 0, default 600
auth_token_env = "A2A_AUTH_TOKEN"  # env var read first (default A2A_AUTH_TOKEN)
auth_token = ""                    # fallback token; empty means unset
push_notifications = false         # default false
allow_private_push_urls = false    # default false
expose_error_details = false       # default false
log_level = "warning"              # default warning
verbosity = "normal"               # quiet | normal | verbose | debug
allowed_hosts = []                 # hostnames accepted in Host header by a loopback bind

[agent]
name = "Claude Code (my-project)"  # default "<Product> (<folder>)"
description = "Claude Code agent working in my-project"
working_dir = "."                  # must exist and be a directory

[[agent.skills]]
id = "coding"
name = "Coding"
description = "Edit and explain code in the working directory"
tags = ["code", "rust"]
examples = ["Explain src/lib.rs"]

[adapter]
type = "claude"                    # see adapter types below
executable = "claude"
args = ["--model", "sonnet"]
env = { ANTHROPIC_LOG = "warn" }
timeout = 300.0
skip_permissions = false
session_store_path = "/tmp/claude-sessions.json"
image_input = true
image_mime_types = ["image/png", "image/jpeg"]
```

## Precedence

1. CLI flags (`--host`, `--port`, `--timeout`, `--auth-token`, `--cwd`, `--name`, `--description`, `--skill`, verbosity, push options)
2. Environment: `A2A_AUTH_TOKEN` (or `server.auth_token_env`); empty or whitespace-only means unset
3. Configuration file: `server.auth_token`; empty or whitespace-only means unset
4. Defaults

`--auth-token` must not be empty. Resolved tokens are trimmed and must be printable ASCII (`0x20`..`0x7e`); surrounding whitespace in a flag, environment value, or config value is stripped before validation.

The resolved token (and `A2A_AUTH_TOKEN`) is removed from child processes' environment.

## `[adapter]` types

`type` is required. Common optional fields: `executable`, `args`, `env`, `timeout`.

| `type` | Fields |
| --- | --- |
| `claude` | `skip_permissions`, `session_store_path`, `image_input`, `image_mime_types` |
| `codex` | `bypass_approvals`, `skip_git_check`, `session_store_path`, `image_input`, `image_mime_types` |
| `antigravity` | `skip_permissions`, `session_store_path` |
| `pi` | `session_id` (default `a2a-pi-agent`), `session_dir`, `model`, `model_provider` (default `pi`), `startup_timeout` (30), `cancel_grace_timeout` (10), `enforce_single_context` (true), `image_input`, `image_mime_types` |
| `omp` | `model`, `approval_mode` (`always-ask`, `always-ask-cached`, `write`, `yolo`), `session_dir`, `startup_timeout` (30), `cancel_grace_timeout` (10), `enforce_single_context` (true), `image_input`, `image_mime_types` |
| `openclaw` | `session_id`, `agent_id`, `thinking` (`off`, `minimal`, `low`, `medium`, `high`, `xhigh`; default `low`), `media_output` (false) |
| `dsh-headless` | `dsh_home`, `profile` (default `headless`) |
| `n8n` | `webhook_url` (required), `headers`, `max_retries` (2), `backoff` (0.25), `retry_on_server_error` (false), `payload_template`, `message_field` (`message`), `parse_json_input` (true), `default_inputs`, `multimodal_mode` (false), `file_field` (`files`), `image_field` (`images`), `encode_files_base64` (true), `fetch_file_urls` (false), `max_file_bytes` (10485760) |
| `ollama` | `model` (`llama3.2`), `base_url` (`http://localhost:11434`), `system_prompt`, `temperature`, `keep_alive` |
| `command` | `executable` (required), `args`, `env` (prompt on stdin, stdout response) |

Validation highlights:

- `port` must be 1..65535; `timeout` must be finite and greater than zero.
- `allowed_hosts` entries are hostnames (no scheme, port, path, or whitespace); when set on a loopback bind (`127.0.0.1`/`::1`/`localhost`), that `Host` header is accepted while other non-local `Host` values still get 403. The agent card URL remains derived from `host`/`port`.
- `working_dir` must exist and be a directory.
- Auth tokens must be printable ASCII. An empty `auth_token` (or empty env value) disables auth; `--auth-token` with an empty value is rejected.
- `image_mime_types` requires `image_input = true`; the list must be non-empty and contain only `image/png`, `image/jpeg`, `image/webp`, `image/gif`.
- `args` must not contain `--`.
- Image-enabled `claude` rejects `--input-format` and `--replay-user-messages`; image-enabled `codex` rejects `--image`, `-i*`, `--remote`, `--remote-auth-token-env` and subcommands `resume`/`review`/`fork`; image-enabled `pi` requires `--no-extensions` or `-ne` and rejects `-e`/`--extension`; image-enabled `omp` requires `--no-extensions` and rejects `-e`, `--extension`, `--trusted-extension`, `--hook`, `--plugin-dir`.

## Skill objects

Each skill needs non-empty strings `id`, `name`, `description`, and `tags` (non-empty list of non-empty strings). `examples` is an optional list of strings. On the CLI, `--skill '<json>'` accepts the same shape and rejects unknown keys.
