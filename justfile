set minimum-version := "1.60.0"

binary := "any-a2a"
coverage_min := env("COVERAGE_MIN", "80")
cargo_audit_version := env("CARGO_AUDIT_VERSION", "0.23.0")
cargo_llvm_cov_version := env("CARGO_LLVM_COV_VERSION", "0.9.4")
hadolint_version := env("HADOLINT_VERSION", "v2.17.0")

bin_dir := justfile_directory() / "bin"
exe := if os() == "windows" { ".exe" } else { "" }
cargo_audit_bin := bin_dir / ("cargo-audit" + exe)
cargo_llvm_cov_bin := bin_dir / ("cargo-llvm-cov" + exe)
hadolint_bin := bin_dir / ("hadolint" + exe)

cargo_audit := env("CARGO_AUDIT", cargo_audit_bin)
cargo_llvm_cov := env("CARGO_LLVM_COV", cargo_llvm_cov_bin)
hadolint := env("HADOLINT", hadolint_bin)

hadolint_os := if os() == "windows" { "windows" } else if os() == "macos" { "macos" } else { "linux" }
hadolint_arch := if arch() == "aarch64" { "arm64" } else { arch() }
hadolint_url := "https://github.com/hadolint/hadolint/releases/download/" + hadolint_version + "/hadolint-" + hadolint_os + "-" + hadolint_arch + exe

# List available recipes
default:
    @{{ just_executable() }} --list

# Run the app
run:
    @cargo run --locked --bin {{ binary }}

# Build the binary into bin/
build:
    @mkdir -p "{{ bin_dir }}"
    @cargo build --locked --release --bin {{ binary }}
    @cp target/release/{{ binary }}{{ exe }} "{{ bin_dir }}/{{ binary }}{{ exe }}"

# Run unit, integration, and doc tests
test:
    @cargo test --locked --workspace

# Generate a code coverage report
coverage: _install-cargo-llvm-cov
    @{{ cargo_llvm_cov }} llvm-cov --locked --workspace

# Enforce the coverage floor
coverage-check: _install-cargo-llvm-cov
    @{{ cargo_llvm_cov }} llvm-cov --locked --workspace --fail-under-lines {{ coverage_min }}

# Check formatting and run Clippy
lint:
    @{{ just_executable() }} --fmt --check
    @cargo fmt --all -- --check
    @cargo clippy --locked --workspace --all-targets --all-features

# Apply formatting and Clippy autofixes
lint-fix:
    @cargo fmt --all
    @cargo clippy --locked --workspace --all-targets --all-features --fix --allow-dirty --allow-no-vcs

# Scan dependencies for known vulnerabilities
vuln: _install-cargo-audit
    @{{ cargo_audit }} audit

# Lint the Dockerfile with hadolint
dockerlint: _install-hadolint
    @{{ hadolint }} -c .hadolint.yaml Dockerfile

# Run mandatory checks before commit
pre-commit: lint test coverage-check dockerlint

# Install pinned dev tools into bin/
tools: _install-cargo-audit _install-cargo-llvm-cov _install-hadolint

# Remove built binaries, coverage output, and installed tools
clean:
    @rm -rf bin target/llvm-cov target/llvm-cov-target

# Point git at the tracked hooks directory
install-pre-commit:
    @git config --local core.hooksPath .githooks

# Install pinned cargo-audit into bin/
_install-cargo-audit:
    #!/bin/sh
    set -eu
    if [ -x "{{ cargo_audit_bin }}" ]; then exit 0; fi
    if [ -n "${CARGO_AUDIT:-}" ] && command -v "${CARGO_AUDIT}" >/dev/null 2>&1; then exit 0; fi
    mkdir -p "{{ bin_dir }}"
    cargo install --locked --version {{ cargo_audit_version }} --root "{{ bin_dir }}/.cargo-audit" cargo-audit
    cp "{{ bin_dir }}/.cargo-audit/bin/cargo-audit{{ exe }}" "{{ cargo_audit_bin }}"
    rm -rf "{{ bin_dir }}/.cargo-audit"

# Install pinned cargo-llvm-cov into bin/
_install-cargo-llvm-cov:
    #!/bin/sh
    set -eu
    if [ -x "{{ cargo_llvm_cov_bin }}" ]; then exit 0; fi
    if [ -n "${CARGO_LLVM_COV:-}" ] && command -v "${CARGO_LLVM_COV}" >/dev/null 2>&1; then exit 0; fi
    mkdir -p "{{ bin_dir }}"
    cargo install --locked --version {{ cargo_llvm_cov_version }} --root "{{ bin_dir }}/.cargo-llvm-cov" cargo-llvm-cov
    cp "{{ bin_dir }}/.cargo-llvm-cov/bin/cargo-llvm-cov{{ exe }}" "{{ cargo_llvm_cov_bin }}"
    rm -rf "{{ bin_dir }}/.cargo-llvm-cov"

# Install pinned hadolint into bin/
_install-hadolint:
    #!/bin/sh
    set -eu
    if [ -x "{{ hadolint_bin }}" ]; then exit 0; fi
    if [ -n "${HADOLINT:-}" ] && command -v "${HADOLINT}" >/dev/null 2>&1; then exit 0; fi
    mkdir -p "{{ bin_dir }}"
    curl -fsSL -o "{{ hadolint_bin }}" {{ hadolint_url }}
    chmod +x "{{ hadolint_bin }}"
