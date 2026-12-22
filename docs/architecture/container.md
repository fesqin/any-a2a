# C4 Level 2: Container

The runnable, buildable, and deployable units inside `any-a2a`. A "container" in C4 terms is anything that executes, is built, or is deployed: the binary, the library crate, the tool binaries, the CI pipelines, and the static architecture site.

```mermaid
C4Container
    title Container diagram for any-a2a

    Person(contributor, "Contributor", "Runs just recipes locally")

    Container_Boundary(repo, "any-a2a") {
        Container(cmd, "src/main.rs", "Rust binary", "Entry point; wiring only, calls the library")
        Container(internal, "src/lib.rs", "Rust library", "Reusable greeting logic in src/greet.rs")
        Container(justfile, "justfile", "just", "Build, test, lint, coverage, vuln, and pre-commit recipes")
        Container(toolbin, "bin/", "Rust and static binaries", "Built binary plus pinned cargo-audit, cargo-llvm-cov, and hadolint, git-ignored")
        Container(dockerfile, "Dockerfile", "Container image", "Multi-stage build producing a distroless non-root image")
        Container(pagesworkflow, ".github/workflows/pages.yaml", "GitHub Actions workflow", "Renders Mermaid C4 sources to static HTML/SVG and deploys _site on workflow_dispatch")
    }

    System_Ext(actions, "GitHub Actions", "CI: lint, dockerlint, test, vuln, coverage, and CodeQL jobs")
    System_Ext(pages, "GitHub Pages", "Hosts the rendered architecture diagrams")

    Rel(contributor, justfile, "Runs recipes")
    Rel(justfile, cmd, "Builds via just build")
    Rel(justfile, internal, "Tests via just test and just coverage-check")
    Rel(justfile, toolbin, "Installs and invokes pinned tools")
    Rel(cmd, internal, "Calls greet")
    Rel(actions, justfile, "Runs just recipes on push and pull request")
    Rel(actions, pagesworkflow, "Runs on workflow_dispatch")
    Rel(pagesworkflow, pages, "Renders and deploys _site to")
    Rel(dockerfile, cmd, "Builds and packages the binary")
    Rel(justfile, dockerfile, "Lints via just dockerlint and builds via docker compose")
```

## Notes

- `bin/` is a container because it holds executables, but it is git-ignored and MUST NOT be committed.
- `src/lib.rs` (with `src/greet.rs`) holds reusable logic; `src/main.rs` MUST stay wiring-only.
- `.github/workflows/pages.yaml` is manual (`workflow_dispatch`) and renders `docs/architecture` Mermaid sources into a static HTML/SVG site deployed to GitHub Pages; repositories created from this template MUST enable Pages with Source set to GitHub Actions before the first run.
