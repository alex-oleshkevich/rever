#!/usr/bin/env bash
set -euo pipefail
export MALLOC_ARENA_MAX=1

REVER_TIMINGS=1 cargo test --release -p rever --test bench -- --ignored --nocapture --test-threads=1
