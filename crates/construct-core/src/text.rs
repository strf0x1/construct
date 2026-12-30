//! Cutting a string to a byte budget. A byte offset lands inside a multibyte
//! character as often as not, and slicing there panics (a non-ASCII date did,
//! once), so every cap rounds to a char boundary here instead of by hand.

/// The longest prefix of `s` at most `max` bytes long.
pub fn head(s: &str, max: usize) -> &str {
    s.split_at(s.floor_char_boundary(max)).0
}

/// The longest suffix of `s` at most `max` bytes long.
pub fn tail(s: &str, max: usize) -> &str {
    s.split_at(s.ceil_char_boundary(s.len().saturating_sub(max))).1
}

/// `s` cut to at most `max` bytes at a char boundary, with `…` appended when cut.
pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    format!("{}…", head(s, max))
}

/// Tool arguments with object keys sorted at every depth, so JSON that differs
/// only in key order or whitespace compares equal; non-JSON text compares as
/// written, trimmed.
pub fn canonical_json_args(args: &str) -> String {
    fn sort(v: serde_json::Value) -> serde_json::Value {
        match v {
            serde_json::Value::Object(m) => {
                let mut kv: Vec<(String, serde_json::Value)> = m.into_iter().map(|(k, v)| (k, sort(v))).collect();
                kv.sort_by(|a, b| a.0.cmp(&b.0));
                serde_json::Value::Object(kv.into_iter().collect())
            }
            serde_json::Value::Array(a) => serde_json::Value::Array(a.into_iter().map(sort).collect()),
            v => v,
        }
    }
    serde_json::from_str::<serde_json::Value>(args).map_or_else(|_| args.trim().to_string(), |v| sort(v).to_string())
}

/// Shared property-test setup: text that breaks byte arithmetic, and one
/// deterministic config so CI replays the same cases every run.
#[cfg(any(test, feature = "test-support"))]
pub mod prop {
    use proptest::prelude::*;
    pub use proptest::sample::Index;
    use proptest::test_runner::{Config, RngSeed};

    /// 256 cases from a fixed seed, no regression files written. A failure
    /// is pinned as a unit test from the shrunk input instead.
    /// `PROPTEST_CASES` and `PROPTEST_RNG_SEED` still override, to search wider.
    pub fn config() -> Config {
        let mut c = Config::default();
        if std::env::var_os("PROPTEST_RNG_SEED").is_none() {
            c.rng_seed = RngSeed::Fixed(0x636f_6e73_7472_7563);
        }
        c.failure_persistence = None;
        c
    }

    /// Pieces that have broken text handling before, or would: multibyte,
    /// combining, wide, zero-width and emoji sequences, every line ending,
    /// tabs and odd spaces.
    const NASTY: &[&str] = &[
        "é",
        "e\u{301}",
        "中文",
        "😀",
        "👨\u{200d}👩\u{200d}👧",
        "\u{200b}",
        "\u{feff}",
        "\u{3000}",
        "\u{a0}",
        "\r\n",
        "\n",
        "\r",
        "\n\n",
        "\t",
        " ",
        "  ",
        "\u{2028}",
        "\u{fe0f}",
        "ﷺ",
        "\u{0}",
    ];

    /// Arbitrary text, weighted towards `NASTY`, ASCII words and `extra`
    /// (a target's own syntax), with now and then a line far wider than any
    /// screen.
    pub fn text_with(extra: &'static [&'static str]) -> impl Strategy<Value = String> {
        let extra = if extra.is_empty() { NASTY } else { extra };
        let piece = prop_oneof![
            3 => any::<char>().prop_map(String::from),
            3 => proptest::sample::select(NASTY).prop_map(String::from),
            3 => proptest::sample::select(extra).prop_map(String::from),
            3 => "[a-z]{1,10} ?",
            1 => (1usize..400, proptest::sample::select(&["x", "中", "é", "ab "][..])).prop_map(|(n, s)| s.repeat(n)),
        ];
        proptest::collection::vec(piece, 0..48).prop_map(|v| v.concat())
    }

    pub fn text() -> impl Strategy<Value = String> {
        text_with(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_never_splits_a_char() {
        let s = "aé€😀"; // 1, 2, 3 and 4 bytes
        let cuts: Vec<&str> = (0..=11).map(|n| head(s, n)).collect();
        assert_eq!(cuts, ["", "a", "a", "aé", "aé", "aé", "aé€", "aé€", "aé€", "aé€", "aé€😀", "aé€😀"]);
    }

    proptest::proptest! {
        #![proptest_config(prop::config())]

        #[test]
        fn head_and_tail_are_a_prefix_and_suffix_within_budget(s in prop::text(), max in 0usize..64) {
            let (h, t) = (head(&s, max), tail(&s, max));
            proptest::prop_assert!(h.len() <= max && s.starts_with(h));
            proptest::prop_assert!(t.len() <= max && s.ends_with(t));
            // Longest: one more char would go over.
            proptest::prop_assert!(s.get(h.len()..).and_then(|r| r.chars().next()).is_none_or(|c| h.len() + c.len_utf8() > max));
        }
    }

    #[test]
    fn tail_never_splits_a_char() {
        let s = "😀€éa";
        let cuts: Vec<&str> = (0..=11).map(|n| tail(s, n)).collect();
        assert_eq!(cuts, ["", "a", "a", "éa", "éa", "éa", "€éa", "€éa", "€éa", "€éa", "😀€éa", "😀€éa"]);
    }

    #[test]
    fn canonical_json_args_sorts_nested_keys_and_trims_plain_text() {
        let a = r#"{"b": [{"y": 2, "x": 1}], "a": 3}"#;
        let b = r#" { "a" :3, "b":[{"x":1,"y":2}] } "#;
        assert_eq!(canonical_json_args(a), canonical_json_args(b));
        assert_eq!(canonical_json_args("  plain text  "), "plain text");
    }
}
