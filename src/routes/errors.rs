//! What a failed database call tells the caller. Kept out of `routes/mod.rs` so handlers never
//! depend on the module that registers them.

use actix_web::error::{ErrorBadRequest, ErrorInternalServerError};

use crate::models::bad_input::{bad_input, BadInput};

/// Values the database refused are a 400. Anything else is logged here, once, and answered with
/// a fixed 500: the driver's text names tables, constraints and hosts.
pub(crate) fn db_error(err: anyhow::Error) -> actix_web::Error {
    match bad_input(&err) {
        Some(BadInput::UnknownParent) => ErrorBadRequest("threadId names no thread"),
        Some(BadInput::Value) => {
            ErrorBadRequest("a value is too long, out of range or contains a NUL character")
        }
        None => {
            tracing::error!("database call failed: {err:#}");
            ErrorInternalServerError("internal error")
        }
    }
}
