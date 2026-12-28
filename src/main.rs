use actix_web::{web, App, HttpResponse};
use anyhow::Result;
use sqlx::PgPool;
use tracing::info;

use hs_utils::db::build_pool;
use hs_utils::middleware::ApiKey;

mod config;
mod models;
mod routes;

pub struct AppState {
    pub pool: PgPool,
}

#[derive(serde::Deserialize)]
struct HealthQuery {
    deps: Option<String>,
}

/// `GET /healthcheck` → `OK` (cheap liveness probe the Docker HEALTHCHECK
/// subcommand hits). `?deps=true` additionally runs `SELECT 1` against the
/// database, returning 503 when the pool is unhealthy.
async fn healthcheck(
    state: actix_web::web::Data<AppState>,
    q: actix_web::web::Query<HealthQuery>,
) -> actix_web::HttpResponse {
    let want_deps = matches!(q.deps.as_deref(), Some("true") | Some("1"));
    if !want_deps {
        return actix_web::HttpResponse::Ok().body("OK");
    }
    match sqlx::query("SELECT 1").fetch_one(&state.pool).await {
        Ok(_) => actix_web::HttpResponse::Ok().body("OK"),
        Err(e) => {
            tracing::error!("healthcheck db query failed: {e}");
            actix_web::HttpResponse::ServiceUnavailable().body("db down")
        }
    }
}

#[actix_web::main]
async fn main() -> Result<()> {
    hs_utils::healthcheck::check_subcommand(config::load().map(|c| c.server.port).unwrap_or(3000));

    let cfg = config::load()?;

    // Replaces logging::init (it installs the same stdout layer). Held for the
    // whole of main: dropping it flushes the span and metric exporters.
    let _otel = hs_utils::otel::init(&cfg.log.level, &cfg.otel)?;

    info!("Starting conversation-data-service");
    if cfg.server.api_key.trim().is_empty() {
        tracing::warn!("server.apiKey is empty: /api is unauthenticated");
    }

    let pool = build_pool(&cfg.db).await?;

    sqlx::migrate!("./migrations").run(&pool).await?;
    info!("Migrations applied");

    hs_utils::otel::set_path_redactor(routes::redact_path);

    let state = web::Data::new(AppState { pool });
    let port = cfg.server.port;
    let api_key = cfg.server.api_key.clone();

    hs_utils::server::run(port, move || {
        // POST /api/message accepts large tool outputs
        let json_cfg = web::JsonConfig::default().limit(50 * 1024 * 1024);

        App::new()
            .app_data(state.clone())
            .app_data(json_cfg)
            // A span per request, named by route template, continuing the
            // caller's trace; also request duration and in-flight metrics.
            .wrap(hs_utils::otel::actix_trace())
            .configure(|c| configure_app(c, api_key.clone()))
    })
    .await
}

/// Every route. `/healthcheck` and `/` stay open (the Docker HEALTHCHECK probe sends no key);
/// everything under `/api` needs `X-Api-Key` when `server.apiKey` is set. A non-empty scope, so
/// it doesn't swallow 404s the way `web::scope("")` would.
fn configure_app(cfg: &mut web::ServiceConfig, api_key: String) {
    cfg.route("/healthcheck", web::get().to(healthcheck))
        .route("/", web::get().to(root_page))
        .service(
            web::scope("/api")
                .wrap(ApiKey(api_key))
                .configure(routes::configure),
        );
}

async fn root_page() -> HttpResponse {
    static HTML: &str = include_str!("../static/index.html");
    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(HTML)
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{http::StatusCode, test};

    /// The pool never connects: every request here is settled by the key check, the router or
    /// the JSON extractor before a handler touches the database.
    fn state() -> web::Data<AppState> {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://u:p@127.0.0.1:1/none")
            .unwrap();
        web::Data::new(AppState { pool })
    }

    /// POST `/api/thread` with a malformed body: 400 from the JSON extractor proves the request got
    /// past the key check and resolved to the existing route; 401 means the key check refused it.
    async fn post_probe(api_key: &str, header: Option<&str>) -> StatusCode {
        let app = test::init_service(
            App::new()
                .app_data(state())
                .configure(|c| configure_app(c, api_key.to_string())),
        )
        .await;
        let mut req = test::TestRequest::post()
            .uri("/api/thread")
            .insert_header(("content-type", "application/json"))
            .set_payload("not json");
        if let Some(h) = header {
            req = req.insert_header(("X-Api-Key", h));
        }
        test::call_service(&app, req.to_request()).await.status()
    }

    #[actix_web::test]
    async fn api_without_key_is_401_when_configured() {
        assert_eq!(post_probe("s3cret", None).await, StatusCode::UNAUTHORIZED);
    }

    #[actix_web::test]
    async fn api_with_wrong_key_is_401() {
        assert_eq!(
            post_probe("s3cret", Some("nope")).await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[actix_web::test]
    async fn api_with_right_key_reaches_the_existing_route() {
        assert_eq!(
            post_probe("s3cret", Some("s3cret")).await,
            StatusCode::BAD_REQUEST
        );
    }

    #[actix_web::test]
    async fn api_is_open_when_no_key_is_configured() {
        assert_eq!(post_probe("", None).await, StatusCode::BAD_REQUEST);
    }

    #[actix_web::test]
    async fn unknown_api_path_is_still_404_with_the_key() {
        let app = test::init_service(
            App::new()
                .app_data(state())
                .configure(|c| configure_app(c, "s3cret".into())),
        )
        .await;
        let req = test::TestRequest::get()
            .uri("/api/nope/nothing/here")
            .insert_header(("X-Api-Key", "s3cret"))
            .to_request();
        assert_eq!(
            test::call_service(&app, req).await.status(),
            StatusCode::NOT_FOUND
        );
    }

    #[actix_web::test]
    async fn health_and_root_stay_open_when_a_key_is_configured() {
        let app = test::init_service(
            App::new()
                .app_data(state())
                .configure(|c| configure_app(c, "s3cret".into())),
        )
        .await;
        for uri in ["/healthcheck", "/"] {
            let req = test::TestRequest::get().uri(uri).to_request();
            assert_eq!(
                test::call_service(&app, req).await.status(),
                StatusCode::OK,
                "{uri}"
            );
        }
    }
}
