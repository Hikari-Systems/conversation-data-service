//! Architecture guards, enforced with ArchUnitRust (`archunit`).
//!
//! **Archetype: data service.** conversation-data-service owns a Postgres
//! database (its schema in `migrations/`, applied at startup) and abstracts
//! the SQL behind REST operations on its entities (threads, messages). It
//! is a leaf backing service: no sessions, no user identity, no GraphQL, no
//! outbound calls. Controllers and MCP servers enforce different rules; see
//! the `hs-rust-archunit` skill.
//!
//! Layers (arrows point in the allowed dependency direction):
//!
//! ```text
//!   main.rs (composition root: pool, migrate!, AppState, server; may wire anything)
//!      │
//!      ├──► config.rs                      (leaf)
//!      └──► routes/** (actix-web REST) ──► models/** (entities + SQL via sqlx)
//! ```
//!
//! Two kinds of rule appear here:
//! * dependency rules on archunit's file graph (`depend_on_files`,
//!   `depend_on_external_modules`, layers, cycles). These see `use`
//!   statements, qualified paths, macros and derives;
//! * source scans via `adhere_to`, for properties the graph can't express
//!   because they sit inside `std` (env access, filesystem writes,
//!   `println!`) or are text (SQL). The scans skip `//` comment lines and
//!   everything from the first `#[cfg(test)]` on.
//!
//! A selector that matches no files fails its rule, so renaming or moving a
//! module surfaces here instead of silently disabling a guard.

use archunit::{assert_passes, pattern, project_files, FileInfo, ImportKind};

/// Production source of a file: drop comment lines (`//`, `///`, `//!`) and
/// everything from the first inline test module (`#[cfg(test)] mod x {`)
/// onwards; a `#[cfg(test)] mod x;` declaration does not cut the file. A whole-file test module
/// (`#![cfg(test)]`, e.g. `routes/thread_db_tests.rs`) has no production source.
fn production_source(file: &FileInfo) -> String {
    if file.content.contains("\n#![cfg(test)]") {
        return String::new();
    }
    // Cut at the first INLINE test module (`#[cfg(test)]` then `mod x {`). A
    // `#[cfg(test)] mod x;` declaration (tests in their own file) must NOT cut the
    // file, or everything after it would escape every scan.
    let c = &file.content;
    let mut cut = c.len();
    let mut from = 0;
    while let Some(i) = c[from..].find("#[cfg(test)]") {
        let at = from + i;
        let rest = c[at + "#[cfg(test)]".len()..].trim_start();
        let decl = rest.lines().next().unwrap_or("");
        if decl.trim_start_matches("pub ").starts_with("mod ") && decl.trim_end().ends_with('{') {
            cut = at;
            break;
        }
        from = at + 1;
    }
    c[..cut]
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Like `contains_none`, but a needle only matches at a path boundary: the char
/// before it is not part of an identifier. So `fs::read` matches `fs::read(` and
/// `tokio::fs::read`, but not `notif_prefs::read_all`.
fn contains_no_path(file: &FileInfo, needles: &[&str]) -> bool {
    let src = production_source(file);
    needles.iter().all(|n| {
        src.match_indices(n).all(|(i, _)| {
            src[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    })
}

fn contains_none(file: &FileInfo, needles: &[&str]) -> bool {
    let src = production_source(file);
    needles.iter().all(|n| !src.contains(n))
}

/// The composition root: the only file allowed to wire everything.
const ROOT: &str = "src/main.rs";
/// The config loader: the only place env/files are read.
const CONFIG: &str = "src/config.rs";

// ─── A. Layering (universal) ──────────────────────────────────────────────────
mod layering {
    use super::*;

    /// 12-factor III: config is read once at the composition root and the
    /// values are injected (pool, port). No route or model reaches into
    /// `AppConfig` itself.
    #[test]
    fn only_the_composition_root_reads_config() {
        let rule = project_files()
            .in_path(pattern("src/**").except_all([ROOT, CONFIG]))
            .should_not()
            .depend_on_files()
            .in_path(CONFIG);
        assert_passes!(rule);
    }

    /// No dependency cycles. `main.rs` is excluded: it defines `AppState`,
    /// which every handler names as `crate::AppState` (the house data-service
    /// pattern), while it also registers `routes::configure`. The composition
    /// root sits outside every layer, so that loop is structural.
    #[test]
    fn no_dependency_cycles() {
        let rule = project_files()
            .in_path(pattern("src/**").except(ROOT))
            .should()
            .have_no_cycles()
            .excluding_dependency_kinds([ImportKind::Mod, ImportKind::PubUse]);
        assert_passes!(rule);
    }
}

// ─── B. External-crate confinement (project-specific) ──────────────────────────
mod crates {
    use super::*;

    /// The async runtime and any tower/axum-era server plumbing belong to the
    /// composition root. (actix-web itself is governed by the data-service
    /// rule `rest_confined_to_routes`.)
    #[test]
    fn runtime_confined_to_root() {
        let rule = project_files()
            .in_path(pattern("src/**").except(ROOT))
            .should_not()
            .depend_on_external_modules()
            .matching("tokio")
            .matching("tokio_util")
            .matching("tower_http");
        assert_passes!(rule);
    }

    /// hs-utils (config layering, pool builder, OTel, server, healthcheck) is
    /// wired by main/config only. Routes and models stay independent of it,
    /// which also keeps its HTTP client (`http-client` feature) out of them.
    #[test]
    fn hs_utils_confined_to_root_and_config() {
        let rule = project_files()
            .in_path(pattern("src/**").except_all([ROOT, CONFIG]))
            .should_not()
            .depend_on_external_modules()
            .matching("hs_utils");
        assert_passes!(rule);
    }
}

// ─── C. Twelve-factor (universal) ────────────────────────────────────────────────
mod twelve_factor {
    use super::*;

    /// III Config: runtime environment access happens only in `config.rs`
    /// (layered config + `__` env overrides) and `main.rs`.
    #[test]
    fn env_access_only_in_config_and_root() {
        let rule = project_files()
            .in_path(pattern("src/**").except_all([ROOT, CONFIG]))
            .should()
            .adhere_to(
                |f: &FileInfo| {
                    contains_no_path(f, &["env::var", "env::vars", "env::var_os", "env::set_var"])
                },
                "read the process environment only in src/config.rs or src/main.rs",
            );
        assert_passes!(rule);
    }

    /// III/IV: backing-service locations come from config, never literals.
    #[test]
    fn no_hardcoded_urls_in_routes_or_models() {
        for p in ["src/routes/**", "src/models/**"] {
            let rule = project_files().in_path(p).should().adhere_to(
                |f: &FileInfo| {
                    contains_none(
                        f,
                        &[
                            "\"http://",
                            "\"https://",
                            "\"postgres://",
                            "\"postgresql://",
                        ],
                    )
                },
                "not hard-code URLs: backing-service locations must come from config",
            );
            assert_passes!(rule);
        }
    }

    /// IV/VI: no in-process caches or embedded stores. sqlx is NOT here: this
    /// is a data service, so sqlx is required and confined to the DB layer by
    /// `data_service::sql_confined_to_models`.
    #[test]
    fn no_embedded_state_or_cache_crates() {
        let rule = project_files()
            .in_path("src/**")
            .should_not()
            .depend_on_external_modules()
            .matching("diesel")
            .matching("sea_orm")
            .matching("postgres")
            .matching("tokio_postgres")
            .matching("rusqlite")
            .matching("sled")
            .matching("redis")
            .matching("neo4rs")
            .matching("mongodb")
            .matching("moka")
            .matching("lru")
            .matching("cached")
            .matching("lazy_static")
            .matching("once_cell");
        assert_passes!(rule);
    }

    /// VI Stateless processes: nothing writes to the local filesystem.
    #[test]
    fn no_filesystem_writes() {
        let rule = project_files().in_path("src/**").should().adhere_to(
            |f: &FileInfo| {
                contains_none(
                    f,
                    &[
                        "fs::write",
                        "File::create",
                        "OpenOptions",
                        "create_dir",
                        "fs::remove",
                        "fs::rename",
                    ],
                )
            },
            "not write to the local filesystem (processes must be stateless)",
        );
        assert_passes!(rule);
    }

    /// VI: file reads only while loading config. The root page is compiled in
    /// with `include_str!`, not read at runtime.
    #[test]
    fn filesystem_reads_only_in_config() {
        let rule = project_files()
            .in_path(pattern("src/**").except(CONFIG))
            .should()
            .adhere_to(
                |f: &FileInfo| contains_no_path(f, &["std::fs", "fs::read", "File::open"]),
                "read files only in src/config.rs",
            );
        assert_passes!(rule);
    }

    /// VI: no shared mutable globals that could hold per-replica state.
    /// (`static HTML: &str` is immutable and fine.)
    #[test]
    fn no_shared_mutable_globals() {
        let rule = project_files().in_path("src/**").should().adhere_to(
            |f: &FileInfo| {
                let src = production_source(f);
                if src.contains("static mut") || src.contains("thread_local!") {
                    return false;
                }
                !src.lines().any(|l| {
                    let l = l.trim_start();
                    (l.starts_with("static ") || l.starts_with("pub static "))
                        && ["Mutex", "RwLock", "OnceLock", "LazyLock", "HashMap", "RefCell"]
                            .iter()
                            .any(|t| l.contains(t))
                })
            },
            "not hold shared mutable global state (no static mut / thread_local! / static Mutex/RwLock/OnceLock/LazyLock/HashMap)",
        );
        assert_passes!(rule);
    }

    /// VII Port binding: only the composition root binds a listener (via
    /// `hs_utils::server::run`).
    #[test]
    fn only_root_binds_a_port() {
        let rule = project_files()
            .in_path(pattern("src/**").except(ROOT))
            .should()
            .adhere_to(
                |f: &FileInfo| {
                    contains_none(
                        f,
                        &[
                            "TcpListener::bind",
                            "HttpServer::new",
                            "hs_utils::server::run",
                            "axum::serve",
                            "UdpSocket::bind",
                        ],
                    )
                },
                "bind network listeners only in src/main.rs",
            );
        assert_passes!(rule);
    }

    /// IX Disposability: `hs_utils::server::run` is actix's `HttpServer`
    /// with its default signal handling (SIGTERM/SIGINT → graceful drain), and
    /// the OTel guard is held for all of `main` (`let _otel = …`) so dropping
    /// it after the server returns flushes the exporters.
    #[test]
    fn server_shuts_down_gracefully() {
        let rule = project_files().in_file(ROOT).should().adhere_to(
            |f: &FileInfo| {
                let src = production_source(f);
                src.contains("hs_utils::server::run(") && src.contains("let _otel = hs_utils::otel::init(")
            },
            "serve via hs_utils::server::run (graceful SIGTERM drain) and hold the OTel guard for all of main",
        );
        assert_passes!(rule);
    }

    /// XI Logs: library code logs through `tracing`, not ad-hoc prints.
    #[test]
    fn logs_go_to_tracing_not_stdout() {
        let rule = project_files()
            .in_path(pattern("src/**").except(ROOT))
            .should()
            .adhere_to(
                |f: &FileInfo| {
                    contains_none(
                        f,
                        &["println!", "eprintln!", "print!(", "eprint!(", "dbg!("],
                    )
                },
                "log via tracing, not println!/eprintln!/dbg!",
            );
        assert_passes!(rule);
    }

    /// XI Logs: no logging backends that write log files.
    #[test]
    fn no_file_logging_crates() {
        let rule = project_files()
            .in_path("src/**")
            .should_not()
            .depend_on_external_modules()
            .matching("tracing_appender")
            .matching("log4rs")
            .matching("fern")
            .matching("simplelog")
            .matching("flexi_logger");
        assert_passes!(rule);
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// DATA SERVICE: manages a database and abstracts the SQL to present REST APIs
// of operations on the entities in it. A leaf backing service: no sessions,
// no user auth (API key only), no GraphQL, no outbound calls.
// ═════════════════════════════════════════════════════════════════════════════
mod data_service {
    use super::*;
    use archunit::project_layers;

    /// Files allowed to use sqlx: the entity models, plus `main.rs` for DB
    /// infrastructure that is not an entity operation (pool, `migrate!`, the
    /// `PgPool` in `AppState`). Route handlers are never on this list.
    const DB: &[&str] = &["src/main.rs", "src/models/**"];
    /// Test-only files (`#![cfg(test)]`) that legitimately drive a real pool.
    /// `routes/thread_db_tests.rs` is the route-level integration test against a
    /// throwaway Postgres (schema setup, migrations); it compiles only under
    /// `cargo test` and never ships. Checked below to stay test-only.
    const TEST_ONLY_DB: &[&str] = &["src/routes/thread_db_tests.rs"];

    /// routes/** (REST) → models/** (entities and SQL), never the reverse.
    /// config.rs is a leaf only the root uses.
    #[test]
    fn data_service_layers() {
        let rule = project_layers()
            .layer("routes")
            .defined_by("src/routes/**")
            .layer("models")
            .defined_by("src/models/**")
            .layer("config")
            .defined_by(CONFIG)
            .where_layer("routes")
            .may_only_depend_on_layers(&["models"])
            .where_layer("models")
            .may_only_depend_on_layers(&[])
            .where_layer("config")
            .may_only_depend_on_layers(&[]);
        assert_passes!(rule);
    }

    /// The database is abstracted in models/**. Only that layer and main.rs
    /// (pool and `migrate!`) use the driver.
    #[test]
    fn sql_confined_to_models() {
        let mut allowed = DB.to_vec();
        allowed.extend_from_slice(TEST_ONLY_DB);
        let rule = project_files()
            .in_path(pattern("src/**").except_all(allowed))
            .should_not()
            .depend_on_external_modules()
            .matching("sqlx");
        assert_passes!(rule);
        for f in TEST_ONLY_DB {
            let rule = project_files().in_file(*f).should().adhere_to(
                |f: &FileInfo| f.content.contains("\n#![cfg(test)]"),
                "stay a test-only file (#![cfg(test)]) to be exempt from the DB-layer rule",
            );
            assert_passes!(rule);
        }
    }

    /// Route handlers hold no SQL text. They call entity operations.
    #[test]
    fn no_sql_in_routes() {
        let rule = project_files().in_path("src/routes/**").should().adhere_to(
            |f: &FileInfo| {
                contains_none(
                    f,
                    &[
                        "SELECT ",
                        "INSERT INTO",
                        "UPDATE ",
                        "DELETE FROM",
                        "query_as",
                        "sqlx::",
                        "PgPool",
                    ],
                )
            },
            "keep SQL in models/**; routes call entity operations",
        );
        assert_passes!(rule);
    }

    /// Entities and operations are HTTP-agnostic. REST lives in routes/** and main.rs.
    #[test]
    fn rest_confined_to_routes() {
        let rule = project_files()
            .in_path(pattern("src/**").except_all(["src/main.rs", "src/routes/**"]))
            .should_not()
            .depend_on_external_modules()
            .matching("actix_web");
        assert_passes!(rule);
    }

    /// No sessions, no user identity, no GraphQL, no axum, no MCP: that's the
    /// controller's and MCP servers' job. Callers authenticate with an API key.
    #[test]
    fn no_sessions_auth_or_graphql() {
        assert_passes!(project_files()
            .in_path("src/**")
            .should_not()
            .depend_on_external_modules()
            .matching("async_graphql")
            .matching("async_graphql_actix_web")
            .matching("axum")
            .matching("rmcp")
            .matching("jsonwebtoken")
            .matching("actix_session"));
        assert_passes!(project_files().in_path("src/**").should().adhere_to(
            |f: &FileInfo| contains_none(
                f,
                &[
                    "session_store",
                    "SessionStore",
                    "kratos",
                    "Kratos",
                    "hydra",
                    "Hydra"
                ]
            ),
            "not manage sessions or user identity (API-key auth only)",
        ));
    }

    /// A data service is a leaf. It never calls other services.
    #[test]
    fn no_outbound_http() {
        let rule = project_files()
            .in_path("src/**")
            .should_not()
            .depend_on_external_modules()
            .matching("reqwest")
            .matching("hyper")
            .matching("awc");
        assert_passes!(rule);
    }

    /// The service owns its schema: migrations are applied at startup.
    #[test]
    fn owns_its_schema() {
        let rule = project_files().in_file(ROOT).should().adhere_to(
            |f: &FileInfo| production_source(f).contains("sqlx::migrate!("),
            "apply its own migrations at startup (sqlx::migrate!)",
        );
        assert_passes!(rule);
    }
}

// ─── D. Observability contract (universal + data service) ─────────────────────
// OpenTelemetry emission is default, by-design behaviour, enforced at build
// time. Whether spans are EXPORTED is config (`otel__enabled`); the
// instrumentation is always compiled in. These are source scans (archunit sees
// `tracing` only as a crate), so each one names the exact idiom it accepts.

/// For each function definition matched by `is_fn` in `src`, the attribute block
/// directly above it (attributes + doc comments, possibly multi-line). Returns
/// the signatures whose block does not satisfy `ok`.
fn fns_missing_attr(
    src: &str,
    is_fn: impl Fn(&str) -> bool,
    ok: impl Fn(&str) -> bool,
) -> Vec<String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut missing = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if !is_fn(t) {
            continue;
        }
        // Walk up over the attribute block: stop at a blank line, or at the end
        // of the previous item (`}` / `;` / `{` on its own).
        let mut block = String::new();
        let mut j = i;
        while j > 0 {
            j -= 1;
            let p = lines[j].trim();
            if p.is_empty()
                || p == "}"
                || p.ends_with(';')
                || p.ends_with('{') && !p.starts_with("#[")
            {
                break;
            }
            block.insert_str(0, p);
            block.insert(0, '\n');
        }
        if !ok(&block) {
            missing.push(t.chars().take(90).collect());
        }
    }
    missing
}

fn is_pub_async_fn(t: &str) -> bool {
    t.starts_with("pub async fn ") || t.starts_with("pub(crate) async fn ")
}

// ─── D. Test separation (universal) ─────────────────────────────────────────────
// Paste under the twelve_factor module in tests/architecture.rs.
mod test_separation {
    use super::*;

    /// Test modules are compiled only for tests, so fakes and fixtures never ship.
    #[test]
    fn test_modules_are_cfg_test() {
        let rule = project_files().in_path("src/**").should().adhere_to(
            |f: &FileInfo| {
                let mut gated = false;
                for l in f.content.lines().map(str::trim) {
                    if l.starts_with("#[cfg(") && l.contains("test") {
                        gated = true;
                    } else if l.starts_with("#[") || l.starts_with("//") || l.is_empty() {
                        // Other attributes and comments may sit between the two.
                    } else {
                        let name = l
                            .trim_start_matches("pub(crate) ")
                            .trim_start_matches("pub ")
                            .strip_prefix("mod ")
                            .map(|r| r.trim_end_matches(['{', ';', ' ']));
                        if !gated && name.is_some_and(|n| n == "tests" || n.ends_with("_tests")) {
                            return false;
                        }
                        gated = false;
                    }
                }
                true
            },
            "put #[cfg(test)] on every test module",
        );
        assert_passes!(rule);
    }

    /// The shipped code is the tested code: nothing switches on "am I under test".
    #[test]
    fn production_code_has_no_test_switches() {
        let rule = project_files().in_path("src/**").should().adhere_to(
            |f: &FileInfo| contains_none(f, &["cfg!(test)"]),
            "not behave differently under test: inject the difference instead",
        );
        assert_passes!(rule);
    }

    /// A skipped test says why, so it isn't forgotten.
    #[test]
    fn ignored_tests_say_why() {
        let rule = project_files().in_path("src/**").should().adhere_to(
            |f: &FileInfo| !f.content.lines().any(|l| l.trim() == "#[ignore]"),
            "give a reason: #[ignore = \"needs a live database\"]",
        );
        assert_passes!(rule);
    }
}

/// An instrument attribute whose span name starts with `prefix`
/// (`#[tracing::instrument(..., name = "db.bid.insert", ...)]` or `#[instrument(...)]`).
fn has_named_span(block: &str, prefix: &str) -> bool {
    (block.contains("#[tracing::instrument(") || block.contains("#[instrument("))
        && block.contains(&format!("name = \"{prefix}"))
}

mod observability {
    use super::*;

    // Not carried over from the template, deliberately:
    // * `outbound_http_is_traced` / `other_backend_calls_are_traced`: this data
    //   service makes no outbound calls at all (`data_service::no_outbound_http`
    //   bans the HTTP clients; hs_utils is confined to main/config), so there is
    //   no HTTP_OUT / OTHER_OUT file to scan.
    // * `ingest_jobs_are_spans`: it ingests nothing.

    /// The DB layer: same as `data_service::DB` minus main.rs (pool/migrate are
    /// infrastructure, not entity operations).
    const DB_LAYER: &[&str] = &["src/models/**"];

    /// Observability: the composition root initialises the hs-utils OTel
    /// pipeline (subscriber + exporters) before building anything that emits spans.
    #[test]
    fn otel_initialised_at_startup() {
        let rule = project_files().in_file(ROOT).should().adhere_to(
            |f: &FileInfo| production_source(f).contains("otel::init("),
            "initialise OpenTelemetry at startup via hs_utils::otel::init",
        );
        assert_passes!(rule);
    }

    /// Observability: every inbound HTTP request gets a server span named by
    /// route template, continuing the caller's trace (`actix_trace()`).
    #[test]
    fn inbound_requests_are_traced() {
        let rule = project_files().in_file(ROOT).should().adhere_to(
            |f: &FileInfo| production_source(f).contains(".wrap(hs_utils::otel::actix_trace())"),
            "install .wrap(hs_utils::otel::actix_trace()) on the App",
        );
        assert_passes!(rule);
    }

    /// Observability: spawned background work keeps its trace. Per file, there
    /// is at least one `.instrument(..)` / `.in_current_span()` per
    /// `tokio::spawn(` / `task::spawn(` (on the spawned future). An
    /// `#[instrument]` attribute elsewhere in the file does NOT count: it would
    /// let any unrelated span excuse a bare spawn.
    #[test]
    fn background_tasks_are_instrumented() {
        let rule = project_files().in_path("src/**").should().adhere_to(
            |f: &FileInfo| {
                let s = production_source(f);
                let spawns = s.matches("tokio::spawn(").count() + s.matches("task::spawn(").count();
                s.matches(".instrument(").count() + s.matches(".in_current_span()").count() >= spawns
            },
            "instrument each spawned task (.instrument(span) / .in_current_span() on the spawned future)",
        );
        assert_passes!(rule);
    }

    /// Observability: config.json declares the OTel block with a service name,
    /// so the env overlay (`otel__enabled`, endpoint) only has to switch export on.
    #[test]
    fn otel_config_is_declared() {
        let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/config.json"))
            .expect("config.json");
        let cfg: serde_json::Value = serde_json::from_str(&raw).expect("config.json parses");
        let otel = cfg.get("otel").expect("config.json has an `otel` block");
        assert!(
            otel.get("serviceName")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.is_empty()),
            "config.json otel.serviceName must be set"
        );
    }

    /// Observability (data service): every entity operation is a span named
    /// `db.<entity>.<op>` carrying `db.system.name = "postgresql"`, so a slow
    /// query or a failing operation is visible per entity in the trace.
    #[test]
    fn every_entity_operation_is_a_db_span() {
        for p in DB_LAYER {
            let rule = project_files().in_path(*p).should().adhere_to(
                |f: &FileInfo| {
                    let s = production_source(f);
                    let missing = fns_missing_attr(&s, is_pub_async_fn, |b| {
                        has_named_span(b, "db.") && b.contains("db.system.name = \"postgresql\"")
                    });
                    for m in &missing {
                        eprintln!("{}: missing db span on `{m}`", f.path);
                    }
                    missing.is_empty()
                },
                "give every pub async entity operation #[tracing::instrument(skip_all, name = \"db.<entity>.<op>\", fields(db.system.name = \"postgresql\"))]",
            );
            assert_passes!(rule);
        }
    }
}
