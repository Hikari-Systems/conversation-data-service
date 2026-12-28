//! Which database refusals are the caller's fault, told apart here because routes never see sqlx.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadInput {
    /// A foreign key names a row that isn't there.
    UnknownParent,
    /// A value the column can't hold: too long, out of range, or with a NUL character.
    Value,
}

/// `None` when the call failed for a reason the caller can't fix.
pub fn bad_input(err: &anyhow::Error) -> Option<BadInput> {
    let sqlx::Error::Database(db) = err.downcast_ref::<sqlx::Error>()? else {
        return None;
    };
    match db.code()?.as_ref() {
        // foreign_key_violation
        "23503" => Some(BadInput::UnknownParent),
        // string_data_right_truncation, numeric_value_out_of_range,
        // character_not_in_repertoire (NUL in text), untranslatable_character (NUL in JSONB)
        "22001" | "22003" | "22021" | "22P05" => Some(BadInput::Value),
        _ => None,
    }
}
