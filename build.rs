//! Activate the tracked `.githooks` directory for local checkouts.

use std::{env, path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=.githooks/pre-commit");

    let Some(root) = env::var_os("CARGO_MANIFEST_DIR") else {
        return;
    };
    let root = Path::new(&root);

    if !root.join(".git").exists() || !root.join(".githooks/pre-commit").exists() {
        return;
    }

    let status = Command::new("git")
        .args(["config", "--local", "core.hooksPath", ".githooks"])
        .current_dir(root)
        .status();

    // Best-effort: containers and cross-compilation images may have a .git
    // directory without a writable local config. Warnings are denied by
    // [build] warnings = "deny", so do not emit one here.
    let _ = status;
}
