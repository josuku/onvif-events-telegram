---
name: verify-workspace
description: >-
  Runs the standard verification suite for onvif-events-telegram including unit
  and doc tests, compiler/clippy checks, secret hygiene, Constitution invariant
  checks, and configuration/documentation synchronization. Use before finishing
  any refactor, bug fix, or feature change.
---

# Verify Workspace

Run this checklist before completing any code or documentation task in `onvif-events-telegram`.

## Steps

1. **Run the full Rust test suite (unit + doc tests)**:
   ```bash
   cargo test --workspace
   ```
2. **Run compiler & Clippy checks across all targets**:
   ```bash
   cargo check --workspace --all-targets
   cargo clippy --workspace --all-targets
   ```
3. **Verify Constitution invariants ([CONSTITUTION.md](../../../docs/CONSTITUTION.md))**:
   - Confirm `app-core/Cargo.toml` has no infrastructure dependencies.
   - Confirm `DahuaRpcApiCameraClient::new`, `HikvisionIsapiApiCameraClient::new`, and `DvrIpXmeyeApiCameraClient::new` are only called inside `app-services/src/media_service.rs`.
   - Search `*/src/` for forbidden `println!` or `eprintln!` calls (must use `tracing`).
   - Confirm no real tokens, passwords, JWT secrets, or personal chat IDs appear in tracked files, and confirm `config.yaml`, `repo_store.db`, `data/`, and `logs/` remain untracked in `git status`.
4. **Verify config, OpenAPI & documentation sync**:
   - If `AppConfig` or `BotConfig` changed, check `#[serde(default)]` backwards compatibility and `config.yaml.example`.
   - If REST routes or DTOs changed, verify registration in both `create_router()` and `ApiDoc` in `api-http/src/lib.rs`.
   - Update affected specs (`docs/specs/`), `MEMORY.md`, or add an ADR (`docs/adrs/`) if architectural invariants or decisions changed.

## Validation

All workspace tests (`cargo test --workspace`) and checks pass with zero secret leaks and clean `git status`.
