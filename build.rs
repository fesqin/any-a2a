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

    if !status.is_ok_and(|status| status.success()) {
        println!("cargo:warning=failed to set core.hooksPath to .githooks");
    }
}
