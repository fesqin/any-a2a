# C4 Level 1: System Context

Who uses `any-a2a` and which external systems it depends on. This file is the worked example for the format required by `AGENTS.md` under Architecture modeling (C4).

```mermaid
C4Context
    title System Context diagram for any-a2a

    Person(contributor, "Contributor", "Clones the template and runs the just recipes")
    System(repo, "any-a2a", "Public Rust repository template with lint, test, and security gates")

    System_Ext(github, "GitHub", "Hosts the repository and runs the CI workflows")
    System_Ext(cratesio, "crates.io", "Serves crate downloads for builds and CI")
    System_Ext(dependabot, "Dependabot", "Opens weekly dependency update pull requests")
    System_Ext(pages, "GitHub Pages", "Serves the rendered architecture diagrams")

    Rel(contributor, repo, "Clones, builds, tests, lints")
    Rel(repo, github, "Runs workflows on push and pull request")
    Rel(github, cratesio, "Downloads crates")
    Rel(dependabot, repo, "Opens pull requests against")
    Rel(repo, pages, "Publishes architecture diagrams to", "workflow_dispatch")
```

## Notes

- `repo` is the system boundary: everything inside is this repository, everything else is external.
- There is no runtime service. The template is consumed at build, CI, and documentation time only.
