# C4 Level 3: Component

The internals of `src/greet.rs`, the only module holding reusable logic in this template.

```mermaid
C4Component
    title Component diagram for src/greet

    Container_Boundary(greet, "src/greet.rs") {
        Component(api, "greet", "Rust function", "Returns a greeting for a name; empty name falls back to world")
    }

    Container_Ext(cmd, "src/main.rs", "Rust binary", "Sole caller in this repository")

    Rel(cmd, api, "Calls greet(name)")
```

## Notes

- The module is a single exported function; it exists to give the template one real, tested code path.
- As the module grows, each exported type or function group becomes its own component here.
