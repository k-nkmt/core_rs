//! Internal tests for `crate::check::regex`: translation of Python 3.12
//! `re` syntax, `re.match` parity, and per-row outcome codes.
//!
//! Match expectations were generated with CPython 3.12 `re.match`
//! (match anchored at the start of the target text, not at the end)
//! over the patterns used by the pinned published rules; they are
//! authoritative and must not be edited to fit the implementation.

use super::{Pattern, PatternError, RegexMatch, Target, translate};
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{ArrayRef, BooleanArray, LargeStringArray, StringArray};
use arrow_schema::DataType;
use std::sync::Arc;

const FIXTURE_PATTERNS: &[(&str, bool)] = &[
    (
        r"(?i)^(NI|No information|INV|Invalid|OTH|Other|PINF|Positive infinity|NINF|Negative infinity|UNC|Unencoded|DER|Derived|UNK|Unknown|ASKU|Asked but unknown|NAV|Temporarily unavailable|NASK|Not asked|TRC|Trace|MSK|Masked|QS|Sufficient Quantity)$",
        false,
    ),
    (r"(?i)by Dose$", false),
    (r"(?i)norm|by", false),
    (r"(AP|FA)", true),
    (r"(AP|ap)", false),
    (r"(OTH)", false),
    (r"(^|,)HISPANIC OR LATINO(,|$)", false),
    (r"(^|,)NOT HISPANIC OR LATINO(,|$)", false),
    (r"-", false),
    (r".*?(\d+$)", false),
    (r".*[a-zA-Z].*", false),
    (r"AMERICAN INDIAN OR ALASKA NATIVE", false),
    (r"ASIAN", false),
    (r"BLACK OR AFRICAN AMERICAN", false),
    (r"NATIVE HAWAIIAN OR OTHER PACIFIC ISLANDER", false),
    (r"SEQ", false),
    (r"W$", false),
    (r"WHITE", false),
    (r"^(-?[1-9]\d*|0)$", false),
    (r"^(0.[0-9]+?)$", false),
    (r"^(<|>|< |> )?(-?((\d+(\.\d+)?)|(\.\d+)))$", false),
    (
        r"^(ENRFL|SAFFL|EFFFL|ITTFL|PPROTFL|COMPLFL|COMPLT|FULLSET|ITT|PPROT|SAFETY)$",
        false,
    ),
    (r"^-?(0|[1-9]\d*)(\.\d+)?$", false),
    (r"^-?\d*\.?\d*$", false),
    (r"^FA[A-Za-z0-9]{1,2}$", true),
    (
        r"^P(?=\d+[YMWD]|T\d+[HMS])(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(T(?=\d+[HMS])(\d+H)?(\d+M)?(\d+S)?)?$",
        false,
    ),
    (r"^[0-9]+-[0-9]+$", false),
    (r"^[1-9]\d*$", false),
    (r"^[1]$", false),
    (r"^[A-Z0-9]", false),
    (r"^[A-Z]{4}$", false),
    (r"^[A-Z_][A-Z0-9_]{0,7}$", false),
    (r"^[A-Za-z]{2}[A-Za-z0-9]{1,2}$", false),
    (r"^[a-zA-Z_][a-zA-Z0-9_]{0,7}$", false),
    (
        r"^\d{4}(-\d{2}(-\d{2}([T ]\d{2}(:\d{2}(:\d{2}(\.\d+)?)?)?(Z|[+-]\d{2}:?\d{2})?)?)?)?$",
        false,
    ),
    (r"^\s", false),
    (
        r"^\s*[A-Z]\S*(?:\s+(?:(?:a|an|the|as|and|or|nor|but|for|so|yet|per|to|in|is|of|on|at|by|up|via|vs|with|within|without|from|into|onto|over|than|after|before|between)(?:/(?:a|an|the|as|and|or|nor|but|for|so|yet|per|to|in|is|of|on|at|by|up|via|vs|with|within|without|from|into|onto|over|than|after|before|between|[A-Z]\S*))*|[A-Z]\S*|[^A-Za-z\s]+))*\s*$",
        false,
    ),
];

const PYTHON_PARITY: &[(&str, &str, bool)] = &[
    (r"^[A-Z]{4}$", "ABCD", true),
    (r"^[A-Z]{4}$", "ABCD\n", true),
    (r"^[A-Z]{4}$", "ABCD\nX", false),
    (r"^[A-Z]{4}$", "ABC", false),
    (
        r"^P(?=\d+[YMWD]|T\d+[HMS])(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(T(?=\d+[HMS])(\d+H)?(\d+M)?(\d+S)?)?$",
        "P1D",
        true,
    ),
    (
        r"^P(?=\d+[YMWD]|T\d+[HMS])(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(T(?=\d+[HMS])(\d+H)?(\d+M)?(\d+S)?)?$",
        "PT1H",
        true,
    ),
    (
        r"^P(?=\d+[YMWD]|T\d+[HMS])(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(T(?=\d+[HMS])(\d+H)?(\d+M)?(\d+S)?)?$",
        "P",
        false,
    ),
    (
        r"^P(?=\d+[YMWD]|T\d+[HMS])(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(T(?=\d+[HMS])(\d+H)?(\d+M)?(\d+S)?)?$",
        "PT",
        false,
    ),
    (
        r"^P(?=\d+[YMWD]|T\d+[HMS])(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(T(?=\d+[HMS])(\d+H)?(\d+M)?(\d+S)?)?$",
        "P1DT",
        false,
    ),
    (
        r"^P(?=\d+[YMWD]|T\d+[HMS])(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(T(?=\d+[HMS])(\d+H)?(\d+M)?(\d+S)?)?$",
        "P1Y2M3DT4H5M6S",
        true,
    ),
    (r"^$", "", true),
    (r"^$", "\n", true),
    (r"^$", "a", false),
    (r"B", "AB", false),
    (r"B", "BA", true),
    (r"a|b", "xb", false),
    (r"a|b", "b", true),
    (r"^B市$", "B市", true),
    (r"(?i)by Dose$", "BY DOSE", true),
    (r"(?i)by Dose$", "Weight by dose", false),
    (r"(?i)by Dose$", "by Dose\n", true),
    (r"(?i)by Dose$", "by Doses", false),
    (r"(?i)norm|by", "Normal", true),
    (r"(?i)norm|by", "xnorm", false),
    (r"(?i)norm|by", "BY", true),
    (r"(?m)a$", "a\nb", true),
    (r"(?m)a$", "ab", false),
    (r"a\Z", "a", true),
    (r"a\Z", "a\n", false),
    (r"a$\n", "a\n", true),
    (r"[]a]", "]", true),
    (r"[]a]", "a", true),
    (r"[]a]", "b", false),
    (r"[^]a]", "]", false),
    (r"[^]a]", "b", true),
    (r"[[]", "[", true),
    (r"[a&&b]", "&", true),
    (r"[a&&b]", "a", true),
    (r"[a~~b]", "~", true),
    (r"[a-c-e]", "-", true),
    (r"[a-c-e]", "e", true),
    (r"[a-c-e]", "d", false),
    (r"[\]]", "]", true),
    (r"[\d.]", "5", true),
    (r"[\d.]", ".", true),
    (r"[\d.]", "a", false),
    (r"[$]", "$", true),
    (r"x{", "x{", true),
    (r"a{,2}b", "aab", true),
    (r"a{,2}b", "aaab", false),
    (r"a{}", "a{}", true),
    (r"a{2,}", "aa", true),
    (r"a{2,}", "a", false),
    (r"a}", "a}", true),
    (r"(?P<n>a)(?P=n)", "aa", true),
    (r"(?P<n>a)(?P=n)", "ab", false),
    (r"(?#comment)a", "a", true),
    (r"\x41", "A", true),
    (r"\u00e9", "é", true),
    (r"\U0001F600", "😀", true),
    (r".", "\n", false),
    (r".", "a", true),
    (r"(?s).", "\n", true),
    (r"\.", ".", true),
    (r"\.", "a", false),
    (r"\-\ \#", "- #", true),
    (r"(?i:a)B", "AB", true),
    (r"(?i:a)B", "Ab", false),
    (r"(?>a+)b", "aab", true),
    (r"a*+b", "aab", true),
    (r"(?<=a)b", "ab", false),
    (r"\bfoo\b", "foo bar", true),
    (r"\d+", "١٢", true),
    (r"(a)\1", "aa", true),
    (r"(?i)straße", "STRASSE", false),
    (r"(?i)straße", "STRAßE", true),
    (r"(?m)^b", "a\nb", false),
    (r"a(?m:$)\nb$", "a\nb\n", true),
    (
        r"(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)\128",
        "abcdefghijkll8",
        true,
    ),
    (
        r"(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)\128",
        "abcdefghijkl",
        false,
    ),
    // Trailing `$` in consuming form and non-final `$` forms kept as
    // lookahead — expectations generated with CPython 3.12 `re.match`.
    (r"^A$|^B$", "A", true),
    (r"^A$|^B$", "B", true),
    (r"^A$|^B$", "C", false),
    (r"^A$|^B$", "A\n", true),
    (r"^A$|^B$", "B\nx", false),
    (r"^(A|B)$", "A", true),
    (r"^(A|B)$", "B", true),
    (r"^(A|B)$", "AB", false),
    (r"^A$\n?", "A\n", true),
    (r"^A$\n?", "A", true),
    (r"^A$\n?", "A\nB", false),
    (r"a$", "a", true),
    (r"a$", "a\n", true),
    (r"a$", "ab", false),
    (r"a$b", "ab", false),
    (r"a$", "a\n\n", false),
    (r"^a(?:$)b", "ab", false),
    (r"^a(?:$)b", "a\nb", false),
    (r"x(a$)", "xa", true),
    (r"x(a$)", "xab", false),
    (r"a$|b", "b", true),
    (r"a$|b", "a", true),
    (r"a|b$", "b", true),
    (r"a|b$", "a", true),
];

#[test]
fn fixture_patterns_compile() {
    assert_eq!(FIXTURE_PATTERNS.len(), 37);
    for (source, ci) in FIXTURE_PATTERNS {
        Pattern::compile(source, *ci)
            .unwrap_or_else(|e| panic!("pattern {source:?} (ci={ci}) failed: {e:?}"));
        Pattern::compile(source, false)
            .unwrap_or_else(|e| panic!("pattern {source:?} (ci=false) failed: {e:?}"));
    }
}

#[test]
fn python_match_parity() {
    assert_eq!(PYTHON_PARITY.len(), 104);
    for (source, input, expected) in PYTHON_PARITY {
        let pattern = Pattern::compile(source, false)
            .unwrap_or_else(|e| panic!("pattern {source:?} failed: {e:?}"));
        let matched = pattern
            .is_match(input)
            .unwrap_or_else(|e| panic!("pattern {source:?} on {input:?} errored: {e:?}"));
        assert_eq!(matched, *expected, "pattern {source:?} on {input:?}");
    }
}

#[test]
fn case_insensitive_compile_flag() {
    let pattern = Pattern::compile("AB", true).unwrap();
    assert!(pattern.is_match("abxx").unwrap());
    let scoped = Pattern::compile("(?-i:A)b", true).unwrap();
    assert!(!scoped.is_match("aB").unwrap());
    assert!(scoped.is_match("AB").unwrap());
}

#[test]
fn unsupported_patterns() {
    for source in [
        r"(?x)a b",
        r"(?i:(?x:a b))",
        r"(?a)\w",
        r"\0",
        r"\012",
        r"[\1]",
        r"\N{LATIN SMALL LETTER A}",
        r"(a)(?(1)b|c)",
        r"\ud800",
        r"(?=a)*",
    ] {
        match Pattern::compile(source, false) {
            Err(PatternError::Unsupported(_)) => {}
            other => panic!("pattern {source:?}: expected Unsupported, got {other:?}"),
        }
    }
}

#[test]
fn invalid_patterns() {
    for source in [
        r"[",
        r"(",
        r")",
        r"a)",
        r"\q",
        r"(?<n>a)",
        r"a(?i)b",
        r"(?L)a",
        r"a**",
        r"\x4",
        r"\u12",
        r"(?-i)a",
        r"a{2}{3}",
        r"[b-a]",
        r"[\d-z]",
        r"(?<=a+)b",
        r"\z",
        r"\p{L}",
        r"\k<n>",
        r"a(?#x",
        r"\8",
        r"a{3,2}",
        r"{2}",
        r"[\A]",
        r"\U00110000",
        r"a\1",
        r"\w{5000}",
        r"a{99999999999}",
        r"a{1,99999999999}",
        r"a{4294967295}",
    ] {
        match Pattern::compile(source, false) {
            Err(PatternError::Invalid(_)) => {}
            other => panic!("pattern {source:?}: expected Invalid, got {other:?}"),
        }
    }
}

const FAIL: RowOutcome = RowOutcome::Fail;

fn leaf(source: &str, ci: bool, target: Target, fails_on_match: bool) -> RegexMatch {
    RegexMatch::new(
        "COL".to_string(),
        Arc::new(Pattern::compile(source, ci).unwrap()),
        target,
        fails_on_match,
    )
}

fn fail_rows(leaf: &RegexMatch, array: &dyn arrow_array::Array) -> Vec<usize> {
    leaf.codes(array)
        .unwrap()
        .iter()
        .enumerate()
        .filter(|(_, code)| **code == FAIL)
        .map(|(row, _)| row)
        .collect()
}

fn codes_case(source: &str, ci: bool, target: Target, fails_on_match: bool, expected: &[usize]) {
    let values = ["ABxx", "abxx", "xxAB", "A", ""];
    let cells: Vec<Option<&str>> = values.iter().map(|v| Some(*v)).chain([None]).collect();
    let utf8: ArrayRef = Arc::new(StringArray::from(cells.clone()));
    let large_utf8: ArrayRef = Arc::new(LargeStringArray::from(cells));
    for array in [utf8, large_utf8] {
        let leaf = leaf(source, ci, target, fails_on_match);
        assert_eq!(fail_rows(&leaf, array.as_ref()), expected);
    }
}

#[test]
fn codes_acceptance() {
    // Pattern `AB`, width 2.
    codes_case("AB", false, Target::Whole, true, &[0]);
    codes_case("AB", false, Target::Whole, false, &[1, 2, 3, 4]);
    codes_case("AB", false, Target::Prefix(2), true, &[0]);
    codes_case("AB", false, Target::Prefix(2), false, &[1, 2]);
    codes_case("AB", false, Target::Suffix(2), true, &[2]);
    codes_case("AB", false, Target::Suffix(2), false, &[0, 1]);
    codes_case("AB", true, Target::Whole, true, &[0, 1]);
    codes_case("AB", true, Target::Prefix(2), false, &[2]);
}

fn string_leaf_codes(
    source: &str,
    ci: bool,
    target: Target,
    fails_on_match: bool,
    values: &[Option<&str>],
) -> Vec<usize> {
    let leaf = leaf(source, ci, target, fails_on_match);
    let array = StringArray::from(values.to_vec());
    fail_rows(&leaf, &array)
}

#[test]
fn prefix_and_suffix_targets() {
    // `B` does not match at the start of "AB"; fails_on_match -> Pass.
    assert_eq!(
        string_leaf_codes("B", false, Target::Prefix(2), true, &[Some("AB")]),
        Vec::<usize>::new()
    );
    assert_eq!(
        string_leaf_codes("^B市$", false, Target::Prefix(2), true, &[Some("B市役所")]),
        vec![0]
    );
    assert_eq!(
        string_leaf_codes("^役所$", false, Target::Suffix(2), true, &[Some("B市役所")]),
        vec![0]
    );
}

#[test]
fn zero_width_targets() {
    let values = [Some("abc"), Some(""), None];
    assert_eq!(
        string_leaf_codes("^$", false, Target::Prefix(0), true, &values),
        vec![0, 1]
    );
    assert_eq!(
        string_leaf_codes("^$", false, Target::Suffix(0), true, &values),
        vec![0, 1]
    );
}

#[test]
fn whole_empty_pattern() {
    let values = [Some(""), None, Some("a")];
    assert_eq!(
        string_leaf_codes("^$", false, Target::Whole, true, &values),
        vec![0]
    );
    assert_eq!(
        string_leaf_codes("^$", false, Target::Whole, false, &values),
        vec![2]
    );
}

#[test]
fn dollar_matches_before_final_newline() {
    let values = [Some("ABCD\n"), Some("ABCD\nX")];
    assert_eq!(
        string_leaf_codes("^[A-Z]{4}$", false, Target::Whole, false, &values),
        vec![1]
    );
}

#[test]
fn backtrack_limit_is_a_backend_error() {
    let leaf = leaf("^(a|aa)+(?=b)c", false, Target::Whole, true);
    let array = StringArray::from(vec![Some("a".repeat(40))]);
    match leaf.codes(&array) {
        Err(EvaluationError::Backend { reason }) => {
            assert!(reason.contains("\"COL\""), "reason: {reason}");
        }
        other => panic!("expected Backend error, got {other:?}"),
    }
}

#[test]
fn validate_type_accepts_utf8_family() {
    let leaf = leaf("AB", false, Target::Whole, true);
    leaf.validate_type(&DataType::Utf8).unwrap();
    leaf.validate_type(&DataType::LargeUtf8).unwrap();
    leaf.validate_type(&DataType::Int64).unwrap();
    leaf.validate_type(&DataType::Float64).unwrap();
    match leaf.validate_type(&DataType::Boolean) {
        Err(EvaluationError::IncompatibleTypes { reason }) => {
            assert!(reason.contains("\"COL\""), "reason: {reason}");
        }
        other => panic!("expected IncompatibleTypes, got {other:?}"),
    }
}

#[test]
fn codes_rejects_mismatched_array() {
    let leaf = leaf("AB", false, Target::Whole, true);
    let array = BooleanArray::from(vec![Some(true)]);
    assert!(matches!(
        leaf.codes(&array),
        Err(EvaluationError::Backend { .. })
    ));
}

/// A nested-quantifier pattern ending in `$` on a non-matching input:
/// CPython `re.match` returns `false`. Before the consuming-form
/// translation the emitted lookahead made the whole pattern "hard",
/// so this ran in the backtracking VM.
#[test]
fn trailing_dollar_does_not_force_backtracking() {
    let pattern = Pattern::compile(r"(a+)+$", false).unwrap();
    let input = format!("{}b", "a".repeat(30));
    let matched = pattern.is_match(&input).unwrap();
    assert!(!matched);
}

/// The consuming `\\n?\\z` form applies only to a `$` that ends a
/// top-level alternative; inside groups or before more pattern it
/// stays a lookahead.
#[test]
fn trailing_dollar_translation() {
    assert_eq!(translate("a$").unwrap(), "a\\n?\\z");
    assert_eq!(translate("a$|b").unwrap(), "a\\n?\\z|b");
    assert_eq!(translate("a|b$").unwrap(), "a|b\\n?\\z");
    assert_eq!(translate("x(a$)").unwrap(), "x(a(?=\\n?\\z))");
    assert_eq!(translate("a$b").unwrap(), "a(?=\\n?\\z)b");
    assert_eq!(translate("^A$\\n?").unwrap(), "^A(?=\\n?\\z)\\x{A}?");
    assert_eq!(translate("(?m)a$").unwrap(), "(?m)a(?m:$)");
}
