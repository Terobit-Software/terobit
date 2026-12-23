//! Spec: the format and restriction table on `AssetHandle`.

use runtime_assets_dir::types::AssetHandle;

/// A valid handle keeps both of its parts.
fn assert_accepted(namespace: &str, handle: &str) {
    let parsed = AssetHandle::from(format!("{namespace}:{handle}"));
    assert_eq!(parsed.namespace(), namespace, "namespace of `{handle}`");
    assert_eq!(parsed.handle(), handle);
}

/// An invalid handle must not survive parsing. How it is replaced isn't
/// documented, so only the input being kept counts as a failure.
fn assert_rejected(input: &str) {
    let parsed = AssetHandle::from(input);
    assert_ne!(parsed.to_string(), input, "`{input}` should be rejected");
}

#[test]
fn splits_namespace_and_handle() {
    assert_accepted("basic", "asset1");
}

#[test]
fn new_joins_its_parts() {
    let h = AssetHandle::new("basic".to_owned(), "asset1".to_owned());
    assert_eq!(h.namespace(), "basic");
    assert_eq!(h.handle(), "asset1");
}

#[test]
fn display_round_trips() {
    let h = AssetHandle::from("basic:Some-Asset_1");
    assert_eq!(h.to_string(), "basic:Some-Asset_1");
    assert_eq!(AssetHandle::from(h.to_string()).to_string(), h.to_string());
}

#[test]
fn namespace_allows_every_lowercase_letter() {
    assert_accepted("abcdefghijklm", "a");
    assert_accepted("nopqrstuvwxyz", "a");
}

#[test]
fn handle_allows_letters_and_digits() {
    assert_accepted("basic", "abcdefghijklmnopqrstuvwxyz");
    assert_accepted("basic", "ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    assert_accepted("basic", "0123456789");
}

#[test]
fn handle_allows_dash_and_underscore() {
    assert_accepted("basic", "my-asset_name");
}

#[test]
fn handle_allows_dot() {
    assert_accepted("basic", "cube.material");
}

#[test]
fn handle_allows_slash() {
    assert_accepted("basic", "path/to/handle");
}

#[test]
fn namespace_rejects_everything_but_lowercase_letters() {
    for ns in [
        "Basic", "BASIC", "basic1", "ba-sic", "ba_sic", "ba.sic", "ba sic", "básic",
    ] {
        assert_rejected(&format!("{ns}:asset"));
    }
}

#[test]
fn handle_rejects_other_characters() {
    for h in ["a b", "a@b", "a\\b", "a\nb", "a*b", "é", "資産"] {
        assert_rejected(&format!("basic:{h}"));
    }
}

#[test]
fn needs_exactly_one_colon() {
    for input in [
        "",
        "basic",
        "basicasset",
        "basic:a:b",
        "basic::a",
        "a:b:c:d",
    ] {
        assert_rejected(input);
    }
}

#[test]
fn new_rejects_a_colon_inside_a_part() {
    let h = AssetHandle::new("basic".to_owned(), "a:b".to_owned());
    assert_ne!(h.to_string(), "basic:a:b");
}

#[test]
fn both_parts_at_their_limit_are_allowed() {
    assert_accepted(&"n".repeat(20), &"h".repeat(256));
}

#[test]
fn both_parts_over_their_limit_are_rejected() {
    assert_rejected(&format!("{}:{}", "n".repeat(21), "h".repeat(257)));
}

#[test]
fn namespace_over_20_characters_is_rejected() {
    assert_rejected(&format!("{}:asset", "n".repeat(21)));
}

#[test]
fn handle_over_256_characters_is_rejected() {
    assert_rejected(&format!("basic:{}", "h".repeat(257)));
}
