//! Route tests against a real Postgres. Without `TEST_DATABASE_URL` they print "skipped" and
//! pass, because `cargo test` has no database in CI; run them against a throwaway one:
//!
//! ```sh
//! docker run -d --rm --name cds-test -e POSTGRES_PASSWORD=p -p 55432:5432 postgres:18
//! TEST_DATABASE_URL=postgres://postgres:p@127.0.0.1:55432/postgres \
//!   cargo test
//! ```
//!
//! Each run works in its own fresh schema and applies the migrations.
//!
//! Lives in its own test-only file (declared under `cfg(test)`
//! in `routes/mod.rs`) so the route handlers carry no sqlx dependency and the
//! module graph stays acyclic (see tests/architecture.rs).
#![cfg(test)]

use actix_web::{test, web, App};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Executor, PgPool};

use crate::AppState;

const BEFORE: &[&str] = &[
    include_str!("../../migrations/20240810160700_initial_tables.sql"),
    include_str!("../../migrations/20250201112400_roles.sql"),
    include_str!("../../migrations/20260215155700_tools.sql"),
];
const APP_KIND: &str = include_str!("../../migrations/20261112120000_thread_app_kind.sql");

async fn fresh_pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("skipped: TEST_DATABASE_URL is not set");
        return None;
    };
    let schema = format!("t_{}", uuid::Uuid::new_v4().simple());
    let admin = PgPool::connect(&url).await.expect("connect");
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
        .await
        .unwrap();
    let path = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .after_connect(move |conn, _| {
            let path = path.clone();
            Box::pin(async move {
                conn.execute(sqlx::AssertSqlSafe(format!("SET search_path TO {path}")))
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for &m in BEFORE {
        sqlx::raw_sql(m).execute(&pool).await.unwrap();
    }
    Some(pool)
}

/// The real routes on `pool`: the status and the body.
async fn call(pool: &PgPool, req: test::TestRequest) -> (u16, String) {
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppState { pool: pool.clone() }))
            .service(web::scope("/api").configure(crate::routes::configure)),
    )
    .await;
    let res = test::call_service(&app, req.to_request()).await;
    let status = res.status().as_u16();
    let body = test::read_body(res).await;
    (status, String::from_utf8(body.to_vec()).unwrap())
}

async fn post(pool: &PgPool, uri: &str, body: Value) -> (u16, String) {
    call(pool, test::TestRequest::post().uri(uri).set_json(body)).await
}

async fn get(pool: &PgPool, uri: &str) -> (u16, String) {
    call(pool, test::TestRequest::get().uri(uri)).await
}

#[actix_web::test]
async fn by_user_id_filters_by_app_and_kind() {
    let Some(pool) = fresh_pool().await else {
        return;
    };
    sqlx::raw_sql(APP_KIND).execute(&pool).await.unwrap();
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppState { pool: pool.clone() }))
            .service(web::scope("/api").configure(crate::routes::configure)),
    )
    .await;
    let u = "user-abc";

    let mk = |body: Value| {
        test::TestRequest::post()
            .uri("/api/thread")
            .set_json(body)
            .to_request()
    };
    let created: Value = test::call_and_read_body_json(
        &app,
        mk(json!({"title":"a-x","visibleToUserIds":[u],"app":"app-a","kind":"kind-x"})),
    )
    .await;
    assert_eq!(created["app"], "app-a");
    assert_eq!(created["kind"], "kind-x");
    test::call_service(
        &app,
        mk(json!({"title":"b-y","visibleToUserIds":[u],"app":"app-b","kind":"kind-y"})),
    )
    .await;
    test::call_service(
        &app,
        mk(json!({"title":"c-public","visibleToUserIds":null,"app":"app-c","kind":"kind-z"})),
    )
    .await;
    // A caller that predates the columns: stored untagged.
    let old: Value =
        test::call_and_read_body_json(&app, mk(json!({"title":"legacy","visibleToUserIds":[u]})))
            .await;
    assert_eq!(old["app"], Value::Null);

    let list = |q: &str| {
        test::TestRequest::get()
            .uri(&format!("/api/thread/byUserId/{u}{q}"))
            .to_request()
    };
    let titles = |v: Value| -> Vec<String> {
        let mut t: Vec<String> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["title"].as_str().unwrap().to_string())
            .collect();
        t.sort();
        t
    };

    // No filter: today's behaviour, everything visible to the user.
    assert_eq!(
        titles(test::call_and_read_body_json(&app, list("")).await),
        ["a-x", "b-y", "c-public", "legacy"]
    );
    assert_eq!(
        titles(test::call_and_read_body_json(&app, list("?app=app-a&kind=kind-x")).await),
        ["a-x"]
    );
    assert_eq!(
        titles(test::call_and_read_body_json(&app, list("?app=app-b")).await),
        ["b-y"]
    );
    // The filter applies to public rows as well (the OR is parenthesised).
    assert_eq!(
        titles(test::call_and_read_body_json(&app, list("?kind=kind-z")).await),
        ["c-public"]
    );
    // Exact match: a kind from another app, or an empty value, matches nothing.
    assert!(
        titles(test::call_and_read_body_json(&app, list("?app=app-a&kind=kind-y")).await)
            .is_empty()
    );
    assert!(titles(test::call_and_read_body_json(&app, list("?app=")).await).is_empty());

    let one = test::TestRequest::get()
        .uri(&format!("/api/thread/{}", created["id"].as_str().unwrap()))
        .to_request();
    let got: Value = test::call_and_read_body_json(&app, one).await;
    assert_eq!(
        (got["app"].as_str(), got["kind"].as_str()),
        (Some("app-a"), Some("kind-x"))
    );
}

/// Needs no database: a closed pool fails every call.
#[actix_web::test]
async fn a_failed_call_answers_500_without_the_drivers_text() {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://u:p@127.0.0.1:1/none")
        .unwrap();
    pool.close().await;
    assert_eq!(
        get(
            &pool,
            "/api/message/byThreadId/00000000-0000-0000-0000-000000000000"
        )
        .await,
        (500, "internal error".to_string())
    );
}

#[actix_web::test]
async fn what_the_database_refuses_is_a_400() {
    let Some(pool) = fresh_pool().await else {
        return;
    };
    sqlx::raw_sql(APP_KIND).execute(&pool).await.unwrap();
    let (status, body) = post(&pool, "/api/thread", json!({"title": "t"})).await;
    assert_eq!(status, 201, "{body}");
    let thread: Value = serde_json::from_str(&body).unwrap();
    let id = &thread["id"];

    let message = |thread: &Value, content: &str, call: &str| {
        json!({"threadId": thread, "senderId": "s", "content": content,
               "toolCalls": null, "toolResultCallId": call})
    };
    let unknown = json!(uuid::Uuid::new_v4());
    for (bad, says) in [
        (message(&unknown, "hi", "c"), "threadId names no thread"),
        (message(id, "hi", &"c".repeat(37)), "too long"),
        (message(id, "a\0b", "c"), "NUL"),
    ] {
        let (status, body) = post(&pool, "/api/message", bad).await;
        assert_eq!(status, 400, "{body}");
        assert!(body.contains(says), "{body}");
    }
    let long = json!({"title": "x".repeat(401)});
    assert_eq!(post(&pool, "/api/thread", long).await.0, 400);

    assert_eq!(
        post(&pool, "/api/message", message(id, "hi", "c")).await.0,
        201
    );
    let uri = format!("/api/message/byThreadId/{}", id.as_str().unwrap());
    let (_, body) = get(&pool, &uri).await;
    let stored: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(stored.as_array().unwrap().len(), 1);
    assert_eq!(stored[0]["toolCalls"], Value::Null);
}
