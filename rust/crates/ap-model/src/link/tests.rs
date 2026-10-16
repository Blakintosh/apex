//! Rows AP-BOOT-17, AP-LIB-13, AP-LIB-14 and AP-LIB-17: what an `asset://` link means and which are refused.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use super::*;

fn ok(text: &str) -> AssetLink {
    AssetLink::parse(text).unwrap_or_else(|e| panic!("{text:?} should parse, got {e}"))
}

#[test]
fn ap_lib_13_name_and_type_split_at_the_last_dot() {
    assert_eq!(ok("asset://ar_standard.bulletweapon"), AssetLink::new("ar_standard", "bulletweapon"));
    assert_eq!(ok("asset://a.b.c"), AssetLink::new("a.b", "c"));
    assert_eq!(ok("asset://ar_standard"), AssetLink::new("ar_standard", ""), "no dot: any type");
    assert_eq!(ok("asset://ar_standard."), AssetLink::new("ar_standard", ""), "a dot with nothing after it");
}

#[test]
fn ap_lib_13_scheme_ignores_case_and_a_trailing_slash_is_ignored() {
    assert_eq!(ok("ASSET://x.weapon"), AssetLink::new("x", "weapon"));
    assert_eq!(ok("AsSeT://x.weapon///"), AssetLink::new("x", "weapon"));
    assert!(is_link("Asset://"));
    assert!(is_link("asset://not a good link"));
    assert!(!is_link("asset:/x"));
    assert!(!is_link("http://x"));
    assert!(!is_link(""));
    assert!(!is_link("ass\u{e9}t://"), "a non-ASCII look-alike is not the scheme");
}

#[test]
fn ap_lib_13_percent_escapes_are_decoded_and_the_result_trimmed() {
    assert_eq!(ok("asset://ar%5Fstandard.bulletweapon"), AssetLink::new("ar_standard", "bulletweapon"));
    assert_eq!(ok("asset://%20x%20.%20t%20"), AssetLink::new("x", "t"));
    assert_eq!(ok("asset://caf%C3%A9.xmodel"), AssetLink::new("caf\u{e9}", "xmodel"));
    assert_eq!(ok("asset://a%2Eb.c"), AssetLink::new("a.b", "c"), "an escaped dot is a dot");
    assert_eq!(ok("asset://a+b.c"), AssetLink::new("a+b", "c"), "a plus in the path is a plus");
}

#[test]
fn ap_lib_13_escapes_that_are_not_text_stay_as_written() {
    // .NET leaves a lone `%`, a bad hex pair and escaped bytes that are not UTF-8 alone.
    assert_eq!(unescape("50%"), "50%");
    assert_eq!(unescape("%zz%4"), "%zz%4");
    assert_eq!(unescape("a%E9b"), "a%E9b");
    assert_eq!(unescape("%e9%41"), "%e9A");
    assert_eq!(unescape("%C3%A9%C3"), "\u{e9}%C3");
    assert_eq!(unescape("%F0%9F%98%80"), "\u{1F600}");
    assert_eq!(unescape("%25%34%31"), "%41");
}

#[test]
fn ap_boot_17_a_name_may_not_hold_slashes_quotes_or_line_breaks() {
    for bad in
        ["asset://a%2Fb.t", "asset://a/b.t", "asset://a%5Cb.t", "asset://a%22b.t", "asset://a%0Ab.t", "asset://a%0Db.t"]
    {
        assert_eq!(AssetLink::parse(bad), Err(LinkError::BadName), "{bad}");
    }
}

#[test]
fn ap_boot_17_a_type_may_not_hold_spaces_slashes_or_quotes() {
    for bad in ["asset://a.b%20c", "asset://a.b%2Fc", "asset://a.b%5Cc", "asset://a.b%22c"] {
        assert_eq!(AssetLink::parse(bad), Err(LinkError::BadType), "{bad}");
    }
}

#[test]
fn ap_boot_17_a_link_with_no_name_is_refused() {
    for bad in ["asset://", "asset:///", "asset://.bulletweapon", "asset://%20.t", "asset://?stock=clone"] {
        assert_eq!(AssetLink::parse(bad), Err(LinkError::NoName), "{bad}");
    }
}

#[test]
fn ap_boot_17_only_asset_links_parse() {
    assert_eq!(AssetLink::parse("http://x.y"), Err(LinkError::NotALink));
    assert_eq!(AssetLink::parse(""), Err(LinkError::NotALink));
    assert_eq!(AssetLink::parse("x.y"), Err(LinkError::NotALink));
}

#[test]
fn ap_boot_17_a_link_is_at_most_1024_utf16_units() {
    let name = "a".repeat(MAX_LINK_LEN - SCHEME.len() - 2);
    assert!(AssetLink::parse(&format!("asset://{name}.t")).is_ok(), "exactly 1024");
    assert_eq!(AssetLink::parse(&format!("asset://{name}a.t")), Err(LinkError::TooLong));
    // An astral character is two units: 512 of them are 1024, and the scheme already uses 8.
    let emoji = "\u{1F600}".repeat(508);
    assert!(AssetLink::parse(&format!("asset://{emoji}")).is_ok());
    assert_eq!(AssetLink::parse(&format!("asset://{emoji}\u{1F600}")), Err(LinkError::TooLong));
}

#[test]
fn ap_lib_14_stock_clone_and_map() {
    let link = ok("asset://ar_standard.bulletweapon?stock=clone&map=zm_guns");
    assert_eq!(
        link,
        AssetLink { stock_clone: true, map: "zm_guns".into(), ..AssetLink::new("ar_standard", "bulletweapon") }
    );
    let plain = ok("asset://x.y");
    assert!(!plain.stock_clone && plain.map.is_empty());
    let only_clone = ok("asset://x.y?stock=clone");
    assert!(only_clone.stock_clone && only_clone.map.is_empty());
}

#[test]
fn ap_lib_14_query_keys_and_values_ignore_case_and_decode() {
    let link = ok("asset://x.y?STOCK=Clone&Map=usermap%3Azm_guns");
    assert!(link.stock_clone);
    assert_eq!(link.map, "usermap:zm_guns");
    // `+` is a space in a query, `%2B` a plus; both trimmed.
    assert_eq!(ok("asset://x.y?stock=clone&map=a+b").map, "a b");
    assert_eq!(ok("asset://x.y?stock=clone&map=a%2Bb").map, "a+b");
    assert_eq!(ok("asset://x.y?stock=clone&map=%20m%20").map, "m");
    assert!(ok("asset://x.y?&&stock=clone&&").stock_clone, "empty pairs are skipped");
}

#[test]
fn ap_lib_14_other_queries_are_ignored() {
    assert!(!ok("asset://x.y?stock=other").stock_clone);
    assert!(!ok("asset://x.y?stock").stock_clone);
    assert!(!ok("asset://x.y?clone").stock_clone);
    assert!(!ok("asset://x.y?other=1&stock=nope").stock_clone);
    // A second `?` is part of the query text, not a second query.
    assert_eq!(ok("asset://x.y?a?b=c").type_name, "y");
}

#[test]
fn ap_boot_17_a_map_longer_than_260_or_with_a_quote_or_line_break_is_ignored() {
    let long = "m".repeat(MAX_MAP_LEN);
    assert_eq!(ok(&format!("asset://x.y?stock=clone&map={long}")).map, long);
    assert_eq!(ok(&format!("asset://x.y?stock=clone&map={long}m")).map, "");
    for bad in ["a%22b", "a%0Ab", "a%0Db", "a%00b"] {
        let link = ok(&format!("asset://x.y?stock=clone&map={bad}"));
        assert!(link.stock_clone, "the rest of the query still counts");
        assert_eq!(link.map, "", "{bad}");
    }
    // A later bad value leaves an earlier good one; a later good one replaces it.
    assert_eq!(ok("asset://x.y?map=one&map=a%22b").map, "one");
    assert_eq!(ok("asset://x.y?map=one&map=two").map, "two");
}

#[test]
fn ap_boot_17_a_query_does_not_reach_the_name() {
    let link = ok("asset://ar.t?stock=clone&map=a.b/c");
    assert_eq!((link.name.as_str(), link.type_name.as_str(), link.map.as_str()), ("ar", "t", "a.b/c"));
}

#[test]
fn ap_lib_14_display_writes_the_link_back() {
    assert_eq!(AssetLink::new("ar_standard", "bulletweapon").to_string(), "asset://ar_standard.bulletweapon");
    assert_eq!(AssetLink::new("ar_standard", "").to_string(), "asset://ar_standard");
    let clone = AssetLink { stock_clone: true, map: "usermap:zm guns".into(), ..AssetLink::new("a", "b") };
    assert_eq!(clone.to_string(), "asset://a.b?stock=clone&map=usermap%3Azm%20guns");
    assert_eq!(ok(&clone.to_string()), clone, "what is written reads back");
    let no_map = AssetLink { stock_clone: true, ..AssetLink::new("a", "b") };
    assert_eq!(no_map.to_string(), "asset://a.b?stock=clone");
    // A map without a stock copy is not written, as in C#.
    assert_eq!(AssetLink { map: "m".into(), ..AssetLink::new("a", "b") }.to_string(), "asset://a.b");
}

#[test]
fn ap_lib_14_escape_matches_uri_escape_data_string() {
    assert_eq!(escape("AZaz09-._~"), "AZaz09-._~");
    assert_eq!(escape("a b:c/d"), "a%20b%3Ac%2Fd");
    assert_eq!(escape("caf\u{e9}"), "caf%C3%A9");
    assert_eq!(escape("\u{1F600}"), "%F0%9F%98%80");
}
