use actix_web::web;

mod message;
mod thread;
#[cfg(test)]
mod thread_db_tests;

pub fn configure(cfg: &mut web::ServiceConfig) {
    // Registered inside main.rs's `web::scope("/api")` (behind X-Api-Key), so every path here is
    // relative: `/thread` serves `/api/thread`.
    // Specific routes must be registered before wildcard routes to avoid conflicts.
    // /thread/byUserId/{userId} must come before /thread/{threadId}.
    cfg.route(
        "/thread/byUserId/{userId}",
        web::get().to(thread::get_threads_by_user_id),
    )
    .route("/thread/{threadId}", web::get().to(thread::get_thread))
    .route("/thread", web::post().to(thread::create_thread))
    .route(
        "/message/byThreadId/{threadId}",
        web::get().to(message::get_messages_by_thread_id),
    )
    .route(
        "/message/senderIdsByThreadId/{threadId}",
        web::get().to(message::get_sender_ids_by_thread_id),
    )
    .route("/message", web::post().to(message::create_message));
}
