# any-a2a

Rust repository template with a `justfile`, linting, security scanning, and GitHub Actions CI. It mirrors the behavior of [festum/go-repo](https://github.com/festum/go-repo) in idiomatic Rust.

## Requirements

- Rust 1.100.1 or newer, pinned in `.rust-toolchain.toml`
- `just` 1.60.0 or newer

Dev tools (`cargo-audit` v0.23.0, `cargo-llvm-cov` v0.9.4, `hadolint` v2.17.0) are installed under `bin/` on demand and all together by `just tools`. Every version is pinned in the `justfile`. `bin/` is git-ignored, so no global install is required.

## Layout

Highlights of the tree, not an exhaustive listing; `just --list` lists every recipe.

```txt
src/main.rs            entry point (wiring only)
src/lib.rs             library crate root
src/greet.rs           reusable greeting logic
tests/greet.rs         integration tests
build.rs               activates .githooks via core.hooksPath on build/test
justfile               task recipes: build, test, lint, coverage, vuln, pre-commit
.github/workflows/     CI, CodeQL, Pages, and Dependabot workflows
docs/architecture/     C4 diagrams as Mermaid source (rendered by the Pages workflow)
.githooks/             git hooks, auto-activated by `build.rs` and `just install-pre-commit`
.cargo/config.toml     Clippy `build.warnings = "deny"`
Dockerfile             multi-stage build, distroless non-root runtime
compose.yaml           service definition for the image
.hadolint.yaml         hadolint severity policy
.rust-toolchain.toml   pinned Rust toolchain and components
```

## Commands

| Command | Purpose |
| --- | --- |
| `just build` | Build `bin/any-a2a` from `src/main.rs` |
| `just run` | Run the application |
| `just test` | Run unit, integration, and doc tests |
| `just coverage` | Generate a code coverage report |
| `just coverage-check` | Enforce the coverage floor (`COVERAGE_MIN`, default 80) |
| `just tools` | Install pinned `cargo-audit`, `cargo-llvm-cov`, and `hadolint` into `bin/` |
| `just lint` | Check `justfile` formatting, `cargo fmt --check`, and Clippy (warnings denied) |
| `just lint-fix` | Apply formatting and Clippy autofixes |
| `just vuln` | `cargo audit` |
| `just dockerlint` | Lint `Dockerfile` with hadolint |
| `just pre-commit` | Lint, test, coverage floor, and `dockerlint`; what the git hook runs |
| `just install-pre-commit` | Point `core.hooksPath` at `.githooks` (also done by `build.rs` on build/test) |
| `just clean` | Remove `bin/` and coverage output |
| `just --list` | List every recipe |

`just lint` is the single gate: it checks `justfile` formatting with `just --fmt --check`, then runs `cargo fmt --check` and Clippy, with warnings denied by `.cargo/config.toml`. A fresh Cargo build or test activates the pre-commit hook automatically, and the hook runs `just pre-commit`, blocking the commit if any check fails. The `justfile` works with `just` and a POSIX shell (Git Bash or WSL on Windows); CI uses `just` on Ubuntu for lint, coverage, and vulnerability jobs and runs `cargo` directly for the cross-platform build and test matrix.

## CI

- `.github/workflows/ci.yaml` — on push to `main` and on pull requests: `lint` (`just lint`), `test` (`cargo build` and `cargo test` on Linux, macOS, and Windows, plus `just coverage-check` on Linux), `dockerlint` (hadolint), and `vuln` (`just vuln`). A push to `main` that only touches docs is skipped; pull requests always run so required checks never stall. In-progress runs for the same ref are cancelled.
- `.github/workflows/codeql.yaml` — CodeQL `security-and-quality` for Rust on push to `main`, weekly, and on demand. Not run per pull request: it is the slowest job and the cheapest signal to defer.
- `.github/workflows/pages.yaml`: manual (`workflow_dispatch`); renders the `docs/architecture/*.md` Mermaid blocks to static inline SVG with pinned Mermaid, publishes only the rendered `_site/index.html` (no Markdown or viewer JavaScript), and deploys it to GitHub Pages. Enable Pages once with **Settings → Pages → Build and deployment → Source** set to **GitHub Actions**; the site URL is shown on the run in the `github-pages` environment. The rendered page uses no fixed repository path, so the same workflow works for any repository created from this template under a project path or a custom domain.
- `.github/workflows/dependabot-automerge.yaml`: runs on `pull_request_target` for Dependabot pull requests only, because Dependabot-triggered `pull_request` workflows receive a read-only `GITHUB_TOKEN`. It enables auto-merge with squash so the pull request merges once the required checks pass. The `main` ruleset requires `Lint`, `Dockerfile Lint`, `Test (ubuntu-latest)`, `Test (windows-latest)`, and `Vulnerability Check`; `Test (macos-latest)` still runs in the matrix and can be added to the required list once GitHub-hosted macOS runner availability is reliable.

Dependencies are updated by Dependabot (`.github/dependabot.yml`) in three categories, each checked once a week on Monday and capped at one open pull request: `infra` (`docker`), `ci` (`github-actions`), and `code-lib` (`cargo`). Each category groups every dependency it owns into a single pull request, so a weekly run opens at most one bump per category. `rebase-strategy: auto` keeps open Dependabot pull requests rebased when conflicts appear after a target-branch push or when the weekly schedule runs; Dependabot stops auto-rebasing a pull request after 30 days, after which `@dependabot rebase` or `@dependabot recreate` refreshes it. The three categories are staggered one hour apart in UTC (`infra` 04:00, `ci` 05:00, `code-lib` 06:00), so their pull requests never compete for the same checks or review window.

Contributor rules are mandatory and live in [AGENTS.md](AGENTS.md); they include test-driven development and C4 architecture modeling, with the diagrams under `docs/architecture/`.
