#!/usr/bin/env bash
set -euo pipefail

REVER_TIMINGS=1 cargo test --release -p rever --test bench -- --ignored --nocapture --test-threads=1
