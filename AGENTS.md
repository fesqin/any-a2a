# AGENTS Contract

Mandatory rules for contributors and agents.

## Implementation

1. Follow the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/) and every idiom in the [Rust patterns idioms](https://rust-unofficial.github.io/patterns/idioms/): borrowed arguments (`&str`, `&[T]`, `&T` over `&String`, `&Vec<T>`, `&Box<T>`), `format!` for string building, `new`/`Default` constructors, `Drop`, `mem::take`/`replace`, `Option` iteration, closure variable rebinding, `#[non_exhaustive]`/private fields, returning consumed arguments on error, easy initialization, temporary mutability, on-stack dynamic dispatch, and collections as smart pointers.
2. `src/main.rs` is wiring only; reusable logic lives in `src/lib.rs` and its modules (`cli.rs`, `config.rs`, `server.rs`, `executor.rs`, `adapters/`). Use `pub(crate)` for internal items.
3. Keep it simple (KISS): choose the smallest design that works; prefer the standard library, add dependencies only when justified, and commit `Cargo.lock` changes with code. No speculative code, unrequested features, placeholder traits, options, or logging/metrics/tracing abstraction layers.
4. Every change passes `just pre-commit` before merge.

## Tests

1. Write the failing test first, observe it fail for the intended reason, then implement until it passes.
2. A test that cannot fail for its claimed reason MUST NOT be committed.
3. Integration tests live under `tests/` and exercise the public API unless the behavior is private.
4. Cover every public item and its boundary inputs (empty, zero, maximum).
5. Tests are deterministic and independent: no shared mutable state, execution-order, wall-clock, or network dependence.
6. `just coverage-check` enforces the coverage floor; coverage is a floor, not evidence of TDD.

## Architecture

1. Keep C4 Mermaid sources in `docs/architecture/` using the [C4 model](https://c4model.com/) and [Mermaid C4 syntax](https://mermaid.js.org/syntax/c4.html): `context.md` (L1), `container.md` (L2), and `component.md` (L3).
2. Scale the level to the reach: L1 for actors, boundaries, and external systems; L2 for binaries, modules, and datastores; L3 for module internals.
3. A diagram contradicting the code is a defect equal to a failing test; update it in the same change.
4. Diagrams use stable IDs matching real identifiers and no decorative styling or colors. The [GitHub Pages custom workflow](https://docs.github.com/en/pages/getting-started-with-github-pages/using-custom-workflows-with-github-pages) renders them to static SVG; do not commit generated HTML, SVG, or rendered images. Derived repositories MUST enable GitHub Pages with Source set to GitHub Actions before running the workflow.

## Toolchain

1. Pin Rust in `.rust-toolchain.toml` to the newest stable local toolchain; `rust-version` in `Cargo.toml` matches its major and minor version.
2. Pin GitHub Actions to released tags (`@vN`, or full `@vN.N.N` when no floating major tag exists); never branches.
3. Format with `cargo fmt --check` and deny Clippy warnings via `[build] warnings = "deny"` in `.cargo/config.toml` using [Clippy's cache-friendly warning configuration](https://doc.rust-lang.org/clippy/usage.html); run `cargo clippy --all-targets --all-features`. Use `#[expect(<lint>, reason = "...")]` for per-line suppressions.
4. Build with a [multi-stage Dockerfile](https://docs.docker.com/build/building/multi-stage/) ending in a [distroless](https://github.com/GoogleContainerTools/distroless) non-root runtime, described by `compose.yaml` and linted by `just dockerlint` using [hadolint](https://hadolint.github.io/hadolint/) and `.hadolint.yaml`. Pin every tool installed by `just tools` to an exact version in the [justfile](https://just.systems/man/en/); never `@latest`. Keep `just` pinned in CI and aligned with the minimum version in `README.md`.
5. [Dependabot](https://docs.github.com/en/code-security/dependabot/dependabot-version-updates/configuration-options-for-the-dependabot.yml-file) covers `infra` (`docker`), `ci` (`github-actions`), and `code-lib` (`cargo`). `dependabot-automerge.yaml` uses `pull_request_target` and enables auto-merge after required checks; derived repositories MUST set `allow_auto_merge: true` and recreate the `main` ruleset with those checks.

## Repository hygiene

1. Keep plans and scratch artifacts outside the repository. Agent-generated documents other than `AGENTS.md` and `README.md` live under `docs/`. Only `bin/`, `docs/` documents, and outputs of documented `just` recipes may be created in the repository; redirect other tool output to `TMPDIR` and remove scratch files before completion.
2. Executable scripts never live under `docs/`. Track git hooks in `.githooks/` and keep them active via `core.hooksPath`; they MUST block commits when `just pre-commit` fails. Never copy hooks into `.git/hooks`.
3. Update `README.md`, `AGENTS.md`, `docs/architecture`, and workflow documentation in the same change when commands, layout, or behavior changes.
4. `just build` copies the binary to `bin/`; `target/` is Cargo's ignored cache. Never commit or push `bin/`. Work in a Git worktree based on the latest `main`; close merged or superseded branches, and consider work complete after merge into `main`.
5. `just build` MUST succeed from a clean checkout with only the documented toolchain installed. Delete superseded files in the same change. Every changed line traces to the current task.
6. Before completion, `git status --porcelain --ignored` shows nothing ignored beyond `bin/` and `target/`, and scratch directories are removed.

## Authority and verification

1. Implement in-scope work directly; do not refactor outside the task scope.
2. Use [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) for commit messages (`<type>: <subject>`, no scope); see the [git-commit skill](https://github.com/festum/ai-rules/blob/main/skills/git-commit/SKILL.md) for the full workflow. Confirm with a human before push, PR creation or merge, deleting remote work, publishing externally, changing a data model or database schema, high-cost architecture forks, or writing to external services.
3. Before completion, review the diff for debug output, temporary logs, unrelated formatting, unused imports, and missing boundary handling.
4. A pass claim requires a check run in this session with observed output. Cite `file:line` or command output for facts; mark speculation `inference:` and unverifiable items `UNVERIFIED`.
