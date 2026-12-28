// Fixtures for conversation-data-service.yml.

fn mounts(cfg: &mut web::ServiceConfig, key: String) {
    // ruleid: api-routes-outside-key-scope
    cfg.configure(routes::configure);
    // ruleid: api-routes-outside-key-scope
    cfg.service(web::scope("/api").configure(routes::configure));
    // ok: api-routes-outside-key-scope
    cfg.service(web::scope("/api").wrap(ApiKey(key)).configure(routes::configure));
}

fn paths(cfg: &mut web::ServiceConfig) {
    // ruleid: absolute-api-path-in-routes
    cfg.route("/api/thread", web::post().to(create));
    // ok: absolute-api-path-in-routes
    cfg.route("/thread", web::post().to(create));
}

fn missing() {
    // ruleid: missing-row-status
    HttpResponse::NotFound().finish();
    // ok: missing-row-status
    HttpResponse::NoContent().finish();
}

// ruleid: db-span-records-data
#[tracing::instrument(name = "db.thread.a", fields(db.system.name = "postgresql"))]
pub async fn records_arguments(pool: &PgPool, user_id: &str) {}

// ruleid: db-span-records-data
#[tracing::instrument(skip_all, name = "db.thread.b", fields(seller = %user_id))]
pub async fn records_a_field(pool: &PgPool, user_id: &str) {}

// ruleid: db-span-records-data
#[tracing::instrument(skip_all, ret, name = "db.thread.c")]
pub async fn records_the_result(pool: &PgPool) {}

// ok: db-span-records-data
#[tracing::instrument(skip_all, name = "db.thread.d", fields(db.system.name = "postgresql"))]
pub async fn records_nothing(pool: &PgPool, user_id: &str) {}

async fn health(pool: &PgPool) {
    // ruleid: select-one-decoded-as-i64
    sqlx::query_scalar::<_, i64>("SELECT 1").fetch_one(pool).await;
    // ruleid: select-one-decoded-as-i64
    sqlx::query_as::<_, (i64,)>("SELECT 1").fetch_one(pool).await;
    // ok: select-one-decoded-as-i64
    sqlx::query("SELECT 1").fetch_one(pool).await;
}

fn thread_lists() {
    sqlx::AssertSqlSafe(format!(
        // ruleid: thread-visibility-not-parenthesised
        "SELECT {THREAD_COLUMNS} FROM thread
          WHERE visible_to_user_ids IS NULL OR $1 = ANY(visible_to_user_ids)
            AND ($2::text IS NULL OR app = $2)"
    ));
    // ruleid: thread-visibility-not-parenthesised
    sqlx::query("SELECT id FROM thread WHERE $1 = ANY(visible_to_user_ids) OR visible_to_user_ids IS NULL AND app = $2");
    sqlx::AssertSqlSafe(format!(
        // ok: thread-visibility-not-parenthesised, tag-filter-matches-null, thread-list-without-visibility
        "SELECT {THREAD_COLUMNS} FROM thread
          WHERE (visible_to_user_ids IS NULL OR $1 = ANY(visible_to_user_ids))
            AND ($2::text IS NULL OR app = $2)"
    ));
    // ruleid: thread-list-without-visibility
    sqlx::AssertSqlSafe(format!("SELECT {THREAD_COLUMNS} FROM thread WHERE app = $1 ORDER BY created_at DESC"));
    // ok: thread-list-without-visibility
    sqlx::AssertSqlSafe(format!("SELECT {THREAD_COLUMNS} FROM thread WHERE id = $1"));
    // ruleid: tag-filter-matches-null
    sqlx::query("SELECT id FROM thread WHERE $1 = ANY(visible_to_user_ids) AND (app = $2 OR app IS NULL)");
    // ruleid: tag-filter-matches-null
    sqlx::query("SELECT id FROM thread WHERE $1 = ANY(visible_to_user_ids) AND app IS NOT DISTINCT FROM $2");
}

pub async fn get_all(pool: &PgPool) {
    // ok: thread-list-without-visibility
    sqlx::AssertSqlSafe(format!("SELECT {THREAD_COLUMNS} FROM thread ORDER BY created_at DESC"));
}

async fn list_routes(state: &AppState) {
    // ruleid: unscoped-list-in-route
    thread::get_all(&state.pool).await;
    // ruleid: unscoped-list-in-route
    message::get_all(&state.pool).await;
    // ok: unscoped-list-in-route
    message::get_all_by_thread_id(&state.pool, id).await;
}

fn tags(filter: &ThreadFilter, input: CreateThread) {
    // ruleid: tag-value-interpreted
    if filter.app.as_deref() == Some("app-a") {}
    // ruleid: tag-value-interpreted
    let k = match input.kind.as_deref() { _ => 1 };
    // ruleid: tag-value-interpreted
    let a = input.app.clone().unwrap_or_else(|| "app-a".into());
    // ruleid: tag-value-interpreted
    sqlx::query("SELECT id FROM thread WHERE $1 = ANY(visible_to_user_ids) AND kind = 'support'");
    // ok: tag-value-interpreted
    sqlx::query("x").bind(&input.app).bind(&filter.kind);
    // ok: tag-value-interpreted
    let e = match err.kind() { _ => 1 };
}

fn messages_of_a_thread() {
    // ruleid: thread-messages-without-order
    sqlx::AssertSqlSafe(format!("SELECT {MESSAGE_COLUMNS} FROM message WHERE thread_id = $1"));
    // ruleid: thread-messages-without-order
    sqlx::AssertSqlSafe(format!("SELECT {MESSAGE_COLUMNS} FROM message WHERE thread_id = $1 ORDER BY created_at DESC"));
    // ok: thread-messages-without-order
    sqlx::AssertSqlSafe(format!("SELECT {MESSAGE_COLUMNS} FROM message WHERE thread_id = $1 ORDER BY created_at ASC"));
    // ok: thread-messages-without-order
    sqlx::query("SELECT DISTINCT sender_id FROM message WHERE thread_id = $1");
    // ruleid: dropped-message-column
    sqlx::query("SELECT role FROM message WHERE id = $1");
    // ok: dropped-message-column
    sqlx::query("SELECT sender_id FROM message WHERE id = $1");
}

// ruleid: dropped-message-column
pub const OLD_COLUMNS: &str = "id, thread_id, sender_id, content, role";

fn tool_calls(input: CreateMessage) {
    // ruleid: tool-calls-stored-as-json-null
    q.bind(sqlx::types::Json(&input.tool_calls));
    // ok: tool-calls-stored-as-json-null
    q.bind(input.tool_calls.as_ref().map(sqlx::types::Json));
}

fn limits() {
    // ruleid: message-body-limit-too-low
    web::JsonConfig::default();
    // ruleid: message-body-limit-too-low
    web::JsonConfig::default().limit(2 * 1024 * 1024);
    // ok: message-body-limit-too-low
    web::JsonConfig::default().limit(50 * 1024 * 1024);
}

async fn serve_without_limit() -> Result<()> {
    // ruleid: message-body-limit-too-low
    hs_utils::server::run(port, move || {
        App::new().app_data(state.clone())
    })
    .await
}

async fn serve_with_limit() -> Result<()> {
    // ok: message-body-limit-too-low
    hs_utils::server::run(port, move || {
        App::new().app_data(web::JsonConfig::default().limit(50 * 1024 * 1024))
    })
    .await
}

#[derive(Deserialize)]
// ruleid: unknown-fields-refused
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Strict {
    pub title: String,
}

#[derive(Serialize)]
// ok: unknown-fields-refused
#[serde(rename_all = "camelCase")]
pub struct Out {
    // ruleid: null-field-left-out
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    // ok: null-field-left-out
    pub kind: Option<String>,
}

fn logs(m: &Message, content: &str) {
    // ruleid: conversation-content-in-message
    tracing::info!(content = %m.content, "stored");
    // ruleid: conversation-content-in-message
    let e = anyhow!("refused {content}");
    // ok: conversation-content-in-message
    tracing::info!("stored {} bytes", m.content.len());
    // ok: conversation-content-in-message
    tracing::info!("message content stored");
}

async fn fails(state: &AppState, id: Uuid) -> actix_web::Result<HttpResponse> {
    // ruleid: raw-error-in-500
    model::get(&state.pool, id).await.map_err(ErrorInternalServerError)?;
    // ruleid: raw-error-in-500
    model::get(&state.pool, id).await.map_err(actix_web::error::ErrorInternalServerError)?;
    // ruleid: raw-error-in-500
    model::get(&state.pool, id).await.map_err(|e| ErrorInternalServerError(e.to_string()))?;
    // ok: raw-error-in-500
    model::get(&state.pool, id).await.map_err(db_error)?;
    // ok: raw-error-in-500
    Err(ErrorInternalServerError("internal error"))
}
