// `validate.rs` holds input checks shared by the repositories. Each returns
// `Error::InvalidInput` naming the field, so bad input is rejected before any statement runs.

use crate::error::{Error, Result};

/// Requires `value` to contain a non-whitespace character.
pub(crate) fn non_blank(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(Error::InvalidInput(
            format!("{field} must not be blank").into(),
        ));
    }
    Ok(())
}

/// Requires an optional limit to be positive when present; `None` means unlimited.
pub(crate) fn positive(field: &str, value: Option<i64>) -> Result<()> {
    match value {
        Some(v) if v <= 0 => Err(Error::InvalidInput(
            format!("{field} must be positive, got {v}").into(),
        )),
        _ => Ok(()),
    }
}

/// Requires a project prefix to be an ASCII letter followed by ASCII letters or digits, so
/// a display ID like PEG-14 splits into prefix and sequence at its only hyphen.
pub(crate) fn prefix(value: &str) -> Result<()> {
    let mut chars = value.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric());
    if !valid {
        return Err(Error::InvalidInput(
            format!("prefix '{value}' must be an ASCII letter followed by ASCII letters or digits")
                .into(),
        ));
    }
    Ok(())
}
