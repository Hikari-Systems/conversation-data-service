# CLAUDE.md — conversation-data-service-rs

Guidance for AI assistants working on this codebase.

---

## What this service does

Stores and retrieves LLM conversation threads and messages for replay and history functionality. Exposes a REST API over PostgreSQL. No S3, no file I/O, no external services beyond the database. This is a Rust/actix-web rewrite of the original TypeScript/Express/Knex service and must remain a drop-in replacement.

---

## Codebase map

```
src/
  main.rs            — startup: config load, pool build (hs_utils::db::build_pool), migrations, server bind
  config.rs          — AppConfig and sub-structs; serde_json loader + env var override walker
  models/
    bad_input.rs     — which database refusals are the caller's fault (400, not 500)
    thread.rs        — Thread struct (FromRow + Serialize), DB query functions
    message.rs       — Message struct (FromRow + Serialize), DB query functions
  routes/
    mod.rs           — registers all routes on ServiceConfig; specific routes before wildcards
    thread.rs        — GET /api/thread/:id, GET /api/thread/byUserId/:id[?app=&kind=], POST /api/thread
    message.rs       — GET /api/message/byThreadId/:id, GET .../senderIdsByThreadId/:id, POST /api/message
    errors.rs        — db_error: 400 for bad input, else a logged cause and a fixed 500 body
    thread_db_tests.rs — test-only (#![cfg(test)]) route tests against a real Postgres (skip without TEST_DATABASE_URL)
static/
  index.html         — root page (embedded via include_str! at compile time)
migrations/
  *.sql              — sqlx forward-only migrations, run automatically on startup
config.json          — default config values baked into the image
tests/
  architecture.rs    — ArchUnit architecture guards (run in the Docker build)
```

---

## Critical implementation decisions

### Config loading (`config.rs`)
**Do not use the `config` crate.** It normalises JSON keys to lowercase, which breaks `camelCase` fields like `caCertFile`. `hs_utils::config::load_layered_value` reads and merges the files and applies env var overrides with exact-case segment matching; then it is deserialised in one pass.

Config priority (lowest → highest):
1. The image's `config.json`, always read
2. `${CONFIG_PATH:-/sandbox}/config.json` if it exists, deep-merged on top, never instead
3. Env vars with `__` separator, exact camelCase path segments (e.g. `db__host=postgres`)

### Route registration (`routes/mod.rs`)
Routes are registered directly on `web::ServiceConfig`, **never inside `web::scope("")`**. An empty scope matches all paths and swallows 404s.

Route order matters: `GET /api/thread/byUserId/{userId}` must be registered **before** `GET /api/thread/{threadId}`. If the wildcard comes first, actix-web routes `byUserId` as a thread ID and the specific handler is never reached.

### AppState (`main.rs`)
`AppState` is a **concrete struct** with a `PgPool` field — not a trait object. `web::Data<AppState>` extraction in handlers is straightforward. All handlers take `state: web::Data<AppState>` as their only shared-state parameter.

### sqlx queries (`models/`)
Use **runtime queries** (`query_as::<_, Row>(sql).bind(value)`) not compile-time macros (`query_as!`). The macro requires `DATABASE_URL` at compile time, which breaks Docker builds without a live database.

### JSONB field (`models/message.rs`)
`tool_calls` is a nullable `JSONB` column stored as `Option<serde_json::Value>` in the struct. **Don't put `#[sqlx(json)]` on it:** that decodes a non-nullable `Json<Value>`, which fails on every NULL row; `Option<Value>` decodes JSONB by itself. For INSERT binds, wrap with `input.tool_calls.as_ref().map(sqlx::types::Json)` to produce `Option<Json<&Value>>`.

### PostgreSQL array query
The `get_all_by_user_id` query uses:
```sql
WHERE (visible_to_user_ids IS NULL OR $1 = ANY(visible_to_user_ids))
  AND ($2::text IS NULL OR app = $2)
  AND ($3::text IS NULL OR kind = $3)
```
`$1` is bound as a `&str` (Postgres `text`), which is compatible with `varchar(100)[]` in PostgreSQL's implicit cast rules.
Keep the parentheses round the visibility test: without them the filters would not apply to public (NULL-visibility) rows.

### Thread tags: `app` and `kind` (migration `20261112120000_thread_app_kind`)
`app` says which application wrote a thread, `kind` what sort of conversation it
is. Both are nullable free text, accepted on `POST /api/thread`, returned on every
read, and usable as exact-match filters on `GET /api/thread/byUserId/{userId}`.
- **Generic on purpose.** This service never names, validates or interprets the
  values: they belong to its callers. Keep application names and application-
  specific rules (including any backfill of old rows) out of this repo.
- **Backwards compatible.** No filter means today's list; a create without them
  stores NULL. Callers can deploy before or after this service.
- **A filter never matches NULL.** Do not "helpfully" make a filter match NULL.
- Tests: `routes/thread_db_tests.rs` applies the migrations and drives the real routes
  (needs `TEST_DATABASE_URL`).

### Static file serving
`static/index.html` is embedded via `include_str!("../static/index.html")` and served from a handler. Do not use `actix-files` — the relative path `./static` resolves relative to the process CWD, which is unreliable inside Docker.

### TLS / OpenSSL
sqlx is configured with `runtime-tokio-rustls`. This eliminates `openssl`/`pkg-config` from the build entirely. The runtime image (`debian:bookworm-slim`) provides only `libc`, `libm`, `libgcc_s` — all that is needed.

### 50 MB JSON limit
`POST /api/message` accepts large tool outputs (LLM tool result content). The `web::JsonConfig::default().limit(50 * 1024 * 1024)` is registered globally on the App — it applies to all JSON routes but only matters for message POST in practice.

---

## Docker build notes

Two-stage build:
1. **`builder`** (`rust:1-bookworm`) — stub `src/main.rs` (`fn main() {}`) is compiled first with `cargo build --release --locked` to cache all dependency compilation in a layer. The stub artifacts are deleted, real source is overlaid, and `cargo build --release --locked` runs again to compile only the service code. The stub layer also runs `cargo test --release --locked --no-run` (caches the `archunit` dev-dependency), and after the real build `cargo test --release --locked --test architecture` runs the architecture guards, so a violation fails the image build.
2. **`runtime`** (`debian:bookworm-slim`) — copies binary, migrations, static, and config.json. Runs as unprivileged `appuser` (UID 1000).

No ImageMagick, no native deps beyond `ca-certificates`. Cold first build takes ~25–35 min; subsequent builds with the dep-cache layer hit are ~2 min.

**Do not use alpine/musl.** Proc-macro crates require the dynamic linker at build time.

**cargo-chef is not worth it** for this single-crate service. The stub `main.rs` pattern achieves the same caching.

---

## Adding new endpoints

1. Add the DB query function to the relevant `models/` file.
2. Add the handler function to the relevant `routes/` file.
3. Register the route in `routes/mod.rs` — remember to place specific paths before wildcard paths.

## Common gotchas

- Config key names are **case-sensitive**. `db__host` not `db__Host`.
- The `role` column was dropped in migration `20260215155700_tools`. The `Message` struct does not have a `role` field. Do not add one without a new migration.
- `unrouted` model functions (`get`, `get_all`, `delete` on message; `get_all` on thread) are marked `#[allow(dead_code)]` — they are intentionally present for future endpoints.
- Database migrations run automatically on startup. The `_sqlx_migrations` table is idempotent — safe to run against an already-migrated database.

---

## Running tests

```
cargo test
cargo test --test architecture   # architecture guards only
cargo clippy --all-targets --all-features -- -D warnings
```

Tests in `routes/thread_db_tests.rs` drive the real routes against Postgres. They skip (and still pass) unless
`TEST_DATABASE_URL` names a throwaway database, so set it before trusting a green run.

## Architecture guards

**Archetype: data service.** It owns a Postgres database (schema in
`migrations/`, applied at startup with `sqlx::migrate!`) and abstracts the SQL
behind REST operations on its entities (thread, message). A leaf backing service: no
sessions, no user identity (API-key auth only), no GraphQL, no outbound calls.
Controllers and MCP servers enforce different rules; see the `hs-rust-archunit`
skill.

**API key (HIK-760):** every `/api` route sits in `main.rs`'s `web::scope("/api")`, wrapped in
`hs_utils::middleware::ApiKey(server.apiKey)`; `routes::configure` registers paths relative to it
(`/x` serves `/api/x`), so never add an absolute `/api/...` path there. `/healthcheck` and `/` stay open.
`server.apiKey` is empty in `config.json` (open, with a startup warning); deployed stacks set
`server__apiKey=[SECRET]:/run/secrets/…`. `config::load` applies env overrides BEFORE resolving
`[SECRET]:`, so that indirection resolves.

`tests/architecture.rs` uses ArchUnitRust (`archunit` dev-dependency). The
Dockerfile runs it, so a violation fails the image build. It enforces:

- **Layers:** `routes/**` (actix-web REST) → `models/**` (entities + SQL), never
  the reverse. `config.rs` is a leaf only `main.rs` uses. `main.rs` is the
  composition root (pool, `migrate!`, `AppState`, server) and sits outside every
  layer. No cycles.
- **Crate confinement:** sqlx only in `models/**` and `main.rs`; route handlers
  hold no SQL text. actix-web only in `routes/**` and `main.rs`; models are
  HTTP-agnostic. tokio only in `main.rs`. hs_utils only in `main.rs`/`config.rs`.
  Banned: axum, async-graphql, rmcp, session/identity (Kratos/Hydra, session
  stores, JWT), reqwest/outbound HTTP, other DB/cache crates.
- **12-factor:** env access only in `config.rs`/`main.rs`. No hard-coded URLs in
  routes or models. No filesystem writes (reads only in `config.rs`). No shared
  mutable statics. Only `main.rs` binds a port (`hs_utils::server::run`, actix's
  graceful SIGTERM drain) and the OTel guard is flushed after the server returns.
  No `println!` outside `main.rs`. No file-logging crates.
- **Observability contract:** `hs_utils::otel::init` at startup; every request is
  a server span (`.wrap(hs_utils::otel::actix_trace())`); every `pub async fn` in
  `models/**` is a `#[tracing::instrument(skip_all, name = "db.<entity>.<op>",
  fields(db.system.name = "postgresql"))]` span; every spawn carries its own `.instrument(..)`/`.in_current_span()`;
  `config.json` declares `otel.serviceName`.
- **Exception (test-only):** `routes/thread_db_tests.rs` (`#![cfg(test)]`, the
  route tests against a real Postgres) may use sqlx; the guard checks it
  stays test-only. Keep DB-backed route tests in that file, not in the handlers.

If a change trips a guard, fix the design rather than the test. Loosen a rule only
as a deliberate, reviewed decision.

## Opengrep rules

`.github/workflows/opengrep.yml` scans pull requests and builds; a finding, warning or error, stops the image being
tagged. `tests/architecture.rs` covers which module may use what. The Opengrep rules cover what it can't see: the shape
of an expression, statement order, and where a value flows.

- The shared rules come from hs-utils' `opengrep/`, at the tag of the version in `Cargo.lock`, so bumping hs-utils can
  bring new ones: read its migration note.
- `.opengrep/classes`: the hs-utils rule classes this service opts into. Don't copy one of their rules here.
  - `api`: the API-key scope, `skip_all` on spans, capped limits
  - `api-scope`: no `/api` prefix inside the `/api` scope
  - `postgres`: locks, claims, column types, whole-table writes and migration safety
  - `missing-row-204`: 204 for a missing row
- `.opengrep/rules/conversation-data-service.yml`: this service's own rules, with `ruleid:` / `ok:` fixtures in the
  `.rs` beside it. They guard thread visibility, the caller-defined `app` / `kind` tags, replay order, the 50 MB body
  limit, additive JSON (unknown fields ignored, nulls written), database errors
  kept out of 500 bodies, and conversation content in logs and spans. `conversation-data-service-migrations.yml` keeps tag values out of migrations.
- `.opengrep/applied-migrations`: migrations that have run, which the scan skips. Never edit one, not even to add a
  comment: sqlx checks its checksum at startup. Leave a new migration off the list until it has been scanned.

With a clone of hs-utils-rs at that tag:

```bash
<hs-utils-rs>/opengrep/run.sh scan
```

For a false positive, put `// nosemgrep: <rule-id>` on the line or the line above, with the reason.

## Supply chain and coverage

`.github/workflows/guardrails.yml` also gates the image tag. It fetches every crate in `Cargo.lock` through
Socket Firewall, and runs the tests with a line-coverage floor
(`.coverage-floor`). Raise the floor when coverage rises; never lower it to pass.

## Local traces

`docker compose up -d --build` runs the service with a collector and Jaeger (<http://localhost:16686>, query API
`/api/traces?service=conversation-data-service`). Spans, metrics and logs also go to `dev/out/*.jsonl`. Check a change there.
If another stack holds the ports: `OTLP_PORT=14318 JAEGER_PORT=46686 docker compose up -d`.

---

## Design constraint: no `SELECT *` / `RETURNING *`

Every query names its columns. sqlx caches each prepared statement per pooled connection
with the table's shape at that moment; when a migration adds or drops a column, an
instance still running the old code (mid rolling deploy) fails every `*` query with
`cached plan must not change result type` (hs-deploy, HIK-667, 2026-10-26).

- Each table's full-row column list is one `*_COLUMNS` constant beside its model struct,
  used via `format!` in every query that returns that row.
- Every query that replaced a `SELECT *` / `RETURNING *` carries a comment saying why it is
  not `*` and that its column list must stay in sync with the table's full column list.
  Keep that comment on new queries too.
- **When a migration adds a column, add it to that table's `*_COLUMNS` constant (and any
  inline column list commented as above) and to the struct in the same change.**

---

## Instrumented calls (hs-utils otel)

Traces and metrics come from hs-utils' `otel` module, v0.37.1 and later, which this repo has adopted. All of it is
inert until `otel.enabled` is set. The full reference is hs-utils' `CLAUDE.md`.

**Startup.**
- `let _otel = hs_utils::otel::init(&log_level, &cfg.otel)?;` replaces `logging::init`, with the same level
  string. Call it inside the runtime and hold `_otel` for the whole of `main`; dropping it flushes the
  exporters.
- Add `#[serde(default)] pub otel: hs_utils::otel::OtelConfig` to the config, and ship
  `"otel": { "enabled": "false", "serviceName": "conversation-data-service" }` in `config.json`.
- `.wrap(hs_utils::otel::actix_trace())` on the `App`, in place of `.wrap(hs_utils::middleware::timing())`
  (feature `otel-actix`). It names spans by route template and adopts the caller's `traceparent`.
- **A path segment that is a credential** (`/hooks/{token}`, a magic-link token): install a redactor before
  serving, `hs_utils::otel::set_path_redactor(redact_fn)`. The layer records the concrete `url.path` otherwise.
  Replacing a hand-rolled `TraceLayer` that redacted paths means moving its redaction here.

**Outbound HTTP: `.send_traced()`, never `.send()`.**
```rust
use hs_utils::http_client::SendTraced as _;
let resp = state.http.get(&url).header("X-Api-Key", &key).send_traced().await?;
```
- It records the call as a client span with status and duration, with query values redacted.
- With `otel`, it sends `traceparent`, so the service on the other end continues this trace. A bare `.send()` is
  a call no trace can see, and starts an unconnected trace on the far side.
- **A URL that is its own credential** uses `.send_traced_opaque()`, which records only `scheme://host:port`.
  That covers Slack and Discord webhooks, a user-supplied target, and an MCP server URL with a key in it.
- Needs the hs-utils feature `http-client`.
- Once every call is converted, add a `clippy.toml` so new code can't drop out of the trace:
```toml
disallowed-methods = [
    { path = "reqwest::RequestBuilder::send", reason = "use .send_traced() (hs_utils::http_client::SendTraced) so the call is traced and carries traceparent" },
]
```

**Queries.**
- sqlx already logs each statement (target `sqlx::query`, SQL text without bind values).
- For a span per repository call, use `#[tracing::instrument(skip_all, name = "db.<operation>",
  fields(db.system.name = "postgresql"))]`.
- `db.slowqueryms` sets the slow-statement warning (default 1000).

**Name operations, never data.**
- Span names, `client_span`'s system and operation, and metric labels are constants from code.
- No ids, emails, keys, tokens or SQL literals: spans go to a third-party store, and every distinct value is a
  new series there.
- If you need a value, record it as a field in the handler, where a reviewer can see it.

**Metrics need no extra code.** `otel::init` and the layers above report:
- request durations and in-flight requests, by route;
- outbound latency, by host;
- DB pool use;
- process and container CPU, memory, I/O and pressure stall (the container's iowait).

Set `otel__metricsEnabled: "false"` to keep traces only.
