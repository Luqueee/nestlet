use tonic::Code;

use super::page;

fn keys(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("k{i:04}")).collect()
}

fn walk(kind: &str, size: i32, mut items: impl FnMut() -> Vec<String>) -> Vec<String> {
    let mut seen = Vec::new();
    let mut token = String::new();
    loop {
        let (got, next) = page(kind, size, &token, items(), String::as_str).unwrap();
        seen.extend(got);
        if next.is_empty() {
            return seen;
        }
        token = next;
    }
}

#[test]
fn a_walk_returns_every_item_once_in_order() {
    for (n, size) in [(0, 3), (1, 3), (6, 3), (7, 3), (7, 1), (5, 100)] {
        assert_eq!(walk("t", size, || keys(n)), keys(n), "{n} items by {size}");
    }
}

#[test]
fn the_last_full_page_has_no_token() {
    let (got, next) = page("t", 3, "", keys(3), String::as_str).unwrap();
    assert_eq!((got.len(), next.as_str()), (3, ""));
}

#[test]
fn the_size_defaults_to_100_and_is_capped_at_1000() {
    let (got, next) = page("t", 0, "", keys(1500), String::as_str).unwrap();
    assert_eq!(got.len(), 100);
    assert!(!next.is_empty());
    let (got, _) = page("t", 5000, "", keys(1500), String::as_str).unwrap();
    assert_eq!(got.len(), 1000);
    let error = page("t", -1, "", keys(3), String::as_str).unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
}

#[test]
fn a_token_that_is_not_the_lists_own_is_refused() {
    let (_, token) = page("images", 1, "", keys(3), String::as_str).unwrap();
    for bad in [
        "garbage",
        "v1.images.zz",
        "v1.images.6",
        "v2.images.6b30",
        "v1.images.ff",
        &token.replace("images", "workspaces"),
    ] {
        let error = page("images", 1, bad, keys(3), String::as_str).unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{bad}");
    }
    page("images", 1, &token, keys(3), String::as_str).unwrap();
}

#[test]
fn removing_a_returned_item_between_pages_skips_nothing() {
    let mut items = keys(6);
    let (first, token) = page("t", 2, "", items.clone(), String::as_str).unwrap();
    assert_eq!(first, ["k0000", "k0001"]);
    // The last returned item, which the token names, is gone: the cursor is its key, not its place.
    items.retain(|k| k != "k0001" && k != "k0000");
    let (second, _) = page("t", 2, &token, items, String::as_str).unwrap();
    assert_eq!(second, ["k0002", "k0003"]);
}

#[test]
fn items_added_after_the_cursor_appear_and_before_it_never_repeat() {
    let mut items = keys(4);
    let (first, token) = page("t", 2, "", items.clone(), String::as_str).unwrap();
    assert_eq!(first, ["k0000", "k0001"]);
    items.push("k0001a".into()); // after the cursor
    items.push("a-before".into()); // before it
    items.sort();
    let (rest, next) = page("t", 10, &token, items, String::as_str).unwrap();
    assert_eq!(rest, ["k0001a", "k0002", "k0003"]);
    assert_eq!(next, "");
}
