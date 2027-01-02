#!/usr/bin/env just --justfile


nightly := "nightly-2025-06-20"
msrv := `awk -F'"' '/^rust-version/{print $2}' Cargo.toml`
pinned-stable := `awk -F'"' '/^channel/{print $2}' rust-toolchain.toml`
rust := env("RUSTUP_TOOLCHAIN", pinned-stable)
build := `cargo metadata --format-version=1 --no-deps | jq -r '.build_directory'`

# Run all checks
all: fmt check-all deny clippy examples docs test machete udeps msrv
    @echo "All checks passed 🍻"

# Check for unused dependencies
udeps: udeps-one udeps-hack

#[private]
udeps-one:
    CARGO_BUILD_DIR="{{build}}udeps" CARGO_TARGET_DIR="target/udeps" cargo +{{nightly}} udeps --all-features

#[private]
udeps-hack:
    CARGO_BUILD_DIR="{{build}}udeps" CARGO_TARGET_DIR="target/udeps" cargo +{{nightly}} hack udeps --each-feature --skip tls

# Use machete to check for unused dependencies
machete:
    cargo +{{rust}} machete --skip-target-dir

alias c := check
# Check compilation
check:
    cargo +{{rust}} check --all-targets --all-features

# Check compilation across all features
check-all: check check-hack-each check-hack-powerset check-hack-all-targets

# Check feature combinations
check-hack: check-hack-each check-hack-powerset check-hack-all-targets

cargo-hack-args := "--target-dir target/hack/"

[private]
check-hack-each:
    CARGO_BUILD_DIR="{{build}}hack/" cargo +{{rust}} hack check {{cargo-hack-args}} --each-feature --skip tls,tls-ring,tls-aws-lc

[private]
check-hack-powerset:
    CARGO_BUILD_DIR="{{build}}hack/" cargo +{{rust}} hack check {{cargo-hack-args}} --feature-powerset --group-features tls,tls-ring --group-features tls,tls-aws-lc --skip docs,axum,sni

[private]
check-hack-tests: (check-hack-targets "tests")

[private]
check-hack-examples: (check-hack-targets "examples")

[private]
check-hack-benches: (check-hack-targets "benches")

[private]
check-hack-all-targets: (check-hack-targets "all-targets")

# Check compilation combinations for a specific target
check-hack-targets targets='tests':
    CARGO_BUILD_DIR="{{build}}hack/" cargo +{{rust}} hack check --{{targets}} {{cargo-hack-args}} --no-private --feature-powerset --exclude-no-default-features --group-features tls,tls-ring --group-features tls,tls-aws-lc --skip docs,axum,sni
# Build the library in release mode
build:
    cargo +{{rust}} build --release

# Run clippy
clippy:
    cargo +{{rust}} clippy --all-targets --all-features -- -D warnings

# Check examples
examples:
    cargo +{{rust}} check --examples --all-features

alias d := docs
alias doc := docs
# Build documentation
docs:
    cargo +{{rust}} doc --all-features --no-deps

# Build and read documentation
read: docs
    cargo +{{rust}} doc --all-features --no-deps --open

# Check support for MSRV
msrv:
    CARGO_BUILD_DIR="{{build}}msrv/" cargo +{{msrv}} check --target-dir target/msrv/ --all-targets --all-features
    CARGO_BUILD_DIR="{{build}}msrv/" cargo +{{msrv}} doc --target-dir target/msrv/  --all-features --no-deps


alias t := test
# Features for test runs, apart from the TLS backend
test-features := "axum,bind-addr,metrics,sni,tls,mocks"

# Run cargo tests with each TLS backend
test: test-build test-run

[private]
test-build: (test-build-with "tls-aws-lc") (test-build-with "tls-ring")

[private]
test-build-with backend:
    cargo +{{rust}} nextest run --features {{test-features}},{{backend}} --no-run

[private]
test-run: (test-run-with "tls-aws-lc") (test-run-with "tls-ring")

[private]
test-run-with backend:
    cargo +{{rust}} nextest run --features {{test-features}},{{backend}}
    cargo +{{rust}} test --features {{test-features}},{{backend}} --doc

# Run coverage tests
coverage:
    cargo +{{rust}} tarpaulin -o html --features axum,bind-addr,metrics,sni,tls,tls-aws-lc,mocks

alias timing := timings
# Compile with timing checks
timings:
    cargo +{{rust}} build --features axum,bind-addr,metrics,sni,tls,tls-aws-lc,mocks --timings

# Run deny checks
deny:
    cargo +{{rust}} deny check

# Run fmt checks
fmt:
    cargo +{{rust}} fmt --all --check

# Run pre-commit checks
pre-commit:
    pre-commit run --all-files

[private]
pre-commit-ci:
    SKIP=cargo-machete,fmt,check,clippy pre-commit run --color=always --all-files --show-diff-on-failure --hook-stage commit

# Run httpbin tests
httpbin:
    cargo +{{rust}} build --features client,tls,tls-aws-lc --example httpbin
    cargo +{{rust}} run --features client,tls,tls-aws-lc --example httpbin -- -X GET
    cargo +{{rust}} run --features client,tls,tls-aws-lc --example httpbin -- -X POST -d "Hello World"
    cargo +{{rust}} run --features client,tls,tls-aws-lc --example httpbin -- -X GET --http2
    cargo +{{rust}} run --features client,tls,tls-aws-lc --example httpbin -- -X POST --http2 -d "Hello World"

# Run the HURL command
hurl *args='':
    cargo +{{rust}} run --features client,tls,tls-aws-lc --example hurl -- {{args}}

profile:
    cargo +{{rust}} run --release --features client,tls,tls-aws-lc --example profile

# Launch jaeger
jaeger:
    docker run -d -p16686:16686 -p4317:4317 -e COLLECTOR_OTLP_ENABLED=true jaegertracing/all-in-one:latest
