pub const DEFAULT: &str = "sm6225";

pub fn valid(host: &str) -> bool {
    (1..=63).contains(&host.len())
        && !host.starts_with('-')
        && !host.ends_with('-')
        && host
            .bytes()
            .all(|v| v.is_ascii_lowercase() || v.is_ascii_digit() || v == b'-')
}
#[test]
fn validate_host() {
    assert!(valid(DEFAULT.trim()));
    assert!(valid(&"a".repeat(63)));
    for s in [
        "",
        "a_b",
        "a..",
        "-abc",
        "a-",
        "a\nb",
        "A",
        "한글",
        &"b".repeat(64),
    ] {
        assert!(!valid(s));
    }
}
