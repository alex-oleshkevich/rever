default:
    @just --list

install-skills:
    uvx --from apm-cli==0.34.0 apm install --target claude,codex

fmt:
    cargo fmt --all

lint:
    cargo clippy --workspace --all-targets -- -D warnings

test:
    env -u GIT_SSH -u GIT_SSH_COMMAND cargo test --workspace

test-one crate test:
    env -u GIT_SSH -u GIT_SSH_COMMAND cargo test -p {{crate}} {{test}}

test-file crate file:
    env -u GIT_SSH -u GIT_SSH_COMMAND cargo test -p {{crate}} --test {{file}}

clean-one crate:
    cargo clean -p {{crate}}

lint-one crate:
    cargo clippy -p {{crate}} --all-targets -- -D warnings

check-one crate:
    cargo clippy -p {{crate}} --lib -- -D warnings

run *args:
    scripts/run.sh {{args}}

spike:
    cargo run --release -p rever --example spike

fixture dir kind="":
    cargo run -p rever-testkit --example fixture -- {{dir}} {{kind}}

fake-gitlab port tls="" dir="":
    cargo run -p rever-testkit --example fake_gitlab -- {{port}} "{{tls}}" {{dir}}

fake-github port tls="" dir="":
    cargo run -p rever-testkit --example fake_github -- {{port}} "{{tls}}" {{dir}}

bench:
    scripts/bench.sh

deny:
    cargo deny check licenses bans advisories sources

verify:
    scripts/verify.sh
