# ADR-002: `MemoryRepository` RAM Cache Backed by SQLite Without ORM

- **Status**: Accepted
- **Date**: 2024–2026 (retroactively documented 2026-11-29)

## Context

The polling loop queries subscribed cameras every `polling_seconds` (default `1s`), checks notification cooldowns (`between_seconds`), tracks failure counters/backoff state, and updates `last_polling` timestamps. Executing SQLite reads on every polling cycle would introduce unnecessary disk I/O and contention, while an ORM would add compile-time and migration complexity for four simple tables.

## Decision

Store live camera state (`CameraData`, ONVIF/API client instances, runtime status, notification timestamps) and active `BotConfig` in RAM inside `MemoryRepository` (`tokio::sync::Mutex`), synchronizing durable changes (cameras, credentials, URIs, subscriptions, settings) synchronously to `./repo_store.db` via `DbStore` (`rusqlite` with `bundled` SQLite under `std::sync::Mutex<Connection>`). Schema evolution uses idempotent `ALTER TABLE` statements on startup.

## Alternatives Considered

- **Direct SQLite queries on every read**: Higher latency on tight 1s polling loops and cannot persist live runtime objects (`Arc<dyn OnvifCameraClient>`, `Arc<dyn ApiCameraClient>`, failure counters).
- **ORM / async pool (`sqlx` + PostgreSQL)**: Explicitly deferred for detection history/image archiving (`README.md` roadmap), overkill for local embedded camera/config metadata.

## Consequences

- **Positive**: Zero external database dependency; sub-millisecond in-memory reads; live client instances remain hot in RAM.
- **Negative / Trade-offs**: `DbStore` executes synchronous `rusqlite` calls inside `MemoryRepository` async locks and currently relies on `.unwrap()` on several write paths; camera credentials are stored in plaintext in SQLite (tracked as open security debt).

## Code References

- `repository/src/memory_repository.rs`
- `repository/src/db_store.rs`
