set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments := true

export CARGO_TERM_COLOR := "auto"

# List available recipes
default:
    @{{ quote(just_executable()) }} --justfile {{ quote(justfile()) }} --list

# One-time per clone: point git at tracked hooks under .githooks/
[group('setup')]
setup-hooks:
    git config core.hooksPath .githooks
    @chmod +x .githooks/pre-commit .githooks/commit-msg .githooks/prepare-commit-msg .githooks/pre-push
    @echo "hooks active: core.hooksPath=.githooks"
    @ls -1 .githooks/

# Format all workspace crates
[group('quality')]
fmt:
    cargo fmt --all

# Check Rust formatting without modifying files
[group('quality')]
fmt-check:
    cargo fmt --all -- --check

# Type-check all workspace crates with all features
[group('quality')]
check:
    cargo check --all-features

# Run Clippy with all features and warnings denied
[group('quality')]
clippy:
    cargo clippy --all-features -- -D warnings

# Alias for clippy
[group('quality')]
lint: clippy

# Validate justfile syntax without running builds
[group('quality')]
just-check:
    @{{ quote(just_executable()) }} --justfile {{ quote(justfile()) }} --summary >/dev/null
    @{{ quote(just_executable()) }} --justfile {{ quote(justfile()) }} --list >/dev/null

# Run workspace unit and integration tests with nextest
[group('test')]
test:
    cargo nextest run --workspace --no-fail-fast

# Run workspace doc tests
[group('test')]
test-doc:
    cargo test --doc --all-features

# Build release binary
[group('build')]
build:
    cargo build --release

# Secret and leak scans (gitleaks + ripsecrets)
[group('security')]
secrets:
    #!/usr/bin/env bash
    set -euo pipefail
    if command -v gitleaks >/dev/null 2>&1; then
      gitleaks detect --source . --config .gitleaks.toml --redact --verbose --exit-code 1
    else
      echo "error: gitleaks not installed" >&2
      exit 1
    fi
    if command -v ripsecrets >/dev/null 2>&1; then
      ripsecrets --strict-ignore .
    else
      echo "error: ripsecrets not installed" >&2
      exit 1
    fi

# Run cargo-deny policy checks
[group('security')]
deny:
    cargo deny check

# Collect pending changelog fragments into CHANGELOG.md
[group('release')]
changelog:
    python3 scripts/changelog.py collect

# Verify changelog fragment presence against origin/main
[group('release')]
changelog-check:
    python3 scripts/changelog.py check --base origin/main

# Explain cargo-rail change plan against merge base
[group('rail')]
rail-plan:
    cargo rail plan --merge-base --explain

# Run cargo-rail with the selected profile
[group('rail')]
rail-run PROFILE='local':
    cargo rail run --merge-base --profile {{ quote(PROFILE) }}

# Validate cargo-rail configuration
[group('rail')]
rail-validate:
    cargo rail config validate

# Run local validation gate (secrets, fmt-check, check, clippy, test, changelog-check)
[group('ci')]
validate: secrets fmt-check check clippy test changelog-check

# Run Criterion benchmarks and list shell benchmark recipes
[group('bench')]
benchmark:
    cargo bench --benches
    @echo ""
    @echo "Shell-level comparisons:"
    @echo "  just benchmark-index-compare      # nixdex vs nix-index on a tiny set"
    @echo "  just benchmark-locate [DB_DIR]    # nixdex vs nix-locate"
    @echo "  just benchmark-search [DB_DIR]    # nixdex search"
    @echo "  just benchmark-index <nixpkgs> [eval|full] [runs]  # nixdex index build"

# Benchmark nixdex locate against nix-locate
[group('bench')]
benchmark-locate DB='':
    ./scripts/benchmark-locate.sh {{ quote(DB) }}

# Benchmark nixdex search
[group('bench')]
benchmark-search DB='':
    ./scripts/benchmark-search.sh {{ quote(DB) }}

# Benchmark nixdex vs nix-index on a small set
[group('bench')]
benchmark-index-compare RUNS='5':
    ./scripts/benchmark-index-comparison.sh {{ quote(RUNS) }}

# Run p99 latency gate for the resident-daemon search path
[group('bench')]
benchmark-p99 DB='':
    ./scripts/p99-guard.sh {{ quote(DB) }}

# Benchmark nixdex index build
[group('bench')]
benchmark-index NIXPKGS='<nixpkgs>' MODE='eval' RUNS='1':
    ./scripts/benchmark-index.sh {{ quote(NIXPKGS) }} {{ quote(MODE) }} {{ quote(RUNS) }}
