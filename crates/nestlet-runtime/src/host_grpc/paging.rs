//! Keyset pages of a list call (AIP-158). A token names the key of the last item returned, so
//! items added or removed between two calls never repeat or hide an item that exists throughout.

use tonic::Status;

use super::reason;

const DEFAULT_SIZE: usize = 100;
const MAX_SIZE: usize = 1000;

/// The items after the token's key, at most the requested size, and the token of the next page
/// (empty on the last one). `items` MUST be sorted by `key`, which MUST be unique. `kind` binds
/// a token to the list that issued it. The error is boxed like the other `Status` returns of this crate.
pub(super) fn page<T>(
    kind: &str,
    page_size: i32,
    page_token: &str,
    items: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> &str,
) -> Result<(Vec<T>, String), Box<Status>> {
    let size = match usize::try_from(page_size) {
        Ok(0) => DEFAULT_SIZE,
        Ok(size) => size.min(MAX_SIZE),
        Err(_) => {
            return Err(Box::new(reason::invalid_argument(
                "page_size must not be negative",
            )));
        }
    };
    let prefix = format!("v1.{kind}.");
    let after = if page_token.is_empty() {
        None
    } else {
        Some(
            page_token
                .strip_prefix(&prefix)
                .and_then(unhex)
                .ok_or_else(|| {
                    Box::new(reason::invalid_argument(
                        "page_token is not valid for this list",
                    ))
                })?,
        )
    };
    let mut rest = items
        .into_iter()
        .filter(|item| after.as_deref().is_none_or(|after| key(item) > after));
    let page: Vec<T> = rest.by_ref().take(size).collect();
    let next = match (page.last(), rest.next()) {
        (Some(last), Some(_)) => {
            let hex: String = key(last).bytes().map(|b| format!("{b:02x}")).collect();
            format!("{prefix}{hex}")
        }
        _ => String::new(),
    };
    Ok((page, next))
}

fn unhex(hex: &str) -> Option<String> {
    if !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
#[path = "../../tests/unit/host_grpc_paging.rs"]
mod tests;
