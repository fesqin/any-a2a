#!/usr/bin/env bash
set -euo pipefail
version="${GITHUB_REF_NAME#v}"
sed -i.bak -E "s/^version = \"[^\"]+\"/version = \"${version}\"/" Cargo.toml
sed -i.bak -E "/^name = \"any-a2a\"$/{n;s/^version = \"[^\"]+\"/version = \"${version}\"/;}" Cargo.lock
rm -f Cargo.toml.bak Cargo.lock.bak
