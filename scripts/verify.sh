#!/usr/bin/env bash
set -euo pipefail

cargo fmt --all --check
cargo clippy --workspace --all-targets --keep-going -- -D warnings
env -u GIT_SSH -u GIT_SSH_COMMAND cargo test --workspace --no-fail-fast
cargo deny check licenses bans advisories sources

if cargo tree -e normal -p rever-core | grep -i gpui; then
    echo "rever-core depends on gpui" >&2
    exit 1
fi

if cargo tree -e normal -p rever-model | grep -i -E 'gpui|tokio'; then
    echo "rever-model depends on gpui or tokio" >&2
    exit 1
fi

if cargo tree -e normal -p rever-ui | grep -E 'rever-(model|core)'; then
    echo "rever-ui depends on rever-model or rever-core" >&2
    exit 1
fi
