//! Internal tests for external dictionary loading and row lookup.

use super::{
    DictionaryCheck, ExternalDictionary, ExternalDictionaryType, LookupOptions, LookupPolarity,
    LookupTarget, accepts_input_type, meddra_version_outcome, parse_study_start_date,
};
use crate::core::budget::Budget;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{Array, ArrayRef, StringArray};
use arrow_schema::DataType;
use std::sync::Arc;

fn utf8(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(StringArray::from(values.to_vec()))
}

fn load_unii(files: &[(&str, &str)]) -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Unii,
        files.iter().copied(),
        None,
        &Budget::default(),
    )
    .unwrap()
}

fn outcomes(
    dictionary: &ExternalDictionary,
    target: LookupTarget,
    values: &[Option<&str>],
    options: &LookupOptions,
) -> Vec<RowOutcome> {
    dictionary
        .outcomes(
            target,
            LookupPolarity::NotValid,
            utf8(values).as_ref(),
            options,
            &Budget::default(),
        )
        .unwrap()
}

fn unii_contents() -> &'static str {
    concat!(
        "UNII\tDisplay Name\tRN\n",
        "0001H6R5H1\tCEROUS SALICYLATE\t526-17-0\n",
        "0002\tALPHA, BETA;  GAMMA\t\n",
        "0002\tALPHA, BETA;  GAMMA\t\n",
        "0003\tLEADING   AND TRAILING  \t\n",
    )
}

#[test]
fn unii_version_comes_from_the_records_file_name() {
    let dictionary = load_unii(&[("UNII_Records_10Apr2026.txt", unii_contents())]);
    assert_eq!(dictionary.version(), Some("10Apr2026"));
}

#[test]
fn unii_code_lookup_is_exact_and_nulls_are_nonmatches() {
    let dictionary = load_unii(&[("UNII_Records_10Apr2026.txt", unii_contents())]);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[
                Some("0001H6R5H1"),
                Some("0001h6r5h1"),
                Some(" 0001H6R5H1"),
                Some(""),
                None,
            ],
            &LookupOptions::default(),
        ),
        [
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Fail,
            RowOutcome::Fail,
            RowOutcome::Fail,
        ]
    );
}

#[test]
fn unii_code_lookup_honors_case_insensitive_matching() {
    let dictionary = load_unii(&[("UNII_Records_10Apr2026.txt", unii_contents())]);
    let options = LookupOptions {
        case_insensitive: true,
        ..LookupOptions::default()
    };
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[Some("0001h6r5h1")],
            &options,
        ),
        [RowOutcome::Pass]
    );
}

#[test]
fn unii_term_lookup_splits_candidates_and_trims_candidate_spaces() {
    let dictionary = load_unii(&[("UNII_Records_10Apr2026.txt", unii_contents())]);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[
                Some("ALPHA"),
                Some("BETA"),
                Some("GAMMA"),
                Some("ALPHA, BETA"),
                Some(" BETA"),
                Some("LEADING   AND TRAILING"),
                Some(""),
                None,
            ],
            &LookupOptions::default(),
        ),
        [
            RowOutcome::Pass,
            RowOutcome::Pass,
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Fail,
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Fail,
        ]
    );
}

#[test]
fn unii_tsv_uses_quoted_fields_instead_of_simple_delimiter_splits() {
    let contents = concat!("UNII\tDisplay Name\n", "0004\t\"ALPHA\tBETA, GAMMA\"\n",);
    let dictionary = load_unii(&[("UNII_Records_10Apr2026.txt", contents)]);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[Some("ALPHA\tBETA"), Some("GAMMA")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Pass]
    );
}

#[test]
fn unii_lookup_preserves_chunk_boundaries_and_row_order() {
    let dictionary = load_unii(&[("UNII_Records_10Apr2026.txt", unii_contents())]);
    let first = utf8(&[Some("0001H6R5H1"), Some("MISSING")]);
    let second = utf8(&[Some("0002"), None]);
    let mut tags = dictionary
        .outcomes(
            LookupTarget::Code,
            LookupPolarity::NotValid,
            first.as_ref(),
            &LookupOptions::default(),
            &Budget::default(),
        )
        .unwrap();
    tags.extend(
        dictionary
            .outcomes(
                LookupTarget::Code,
                LookupPolarity::NotValid,
                second.as_ref(),
                &LookupOptions::default(),
                &Budget::default(),
            )
            .unwrap(),
    );
    assert_eq!(
        tags,
        [
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Pass,
            RowOutcome::Fail,
        ]
    );
}

#[test]
fn missing_unii_file_is_distinct_from_a_provided_empty_dictionary() {
    let missing = ExternalDictionary::from_files(
        ExternalDictionaryType::Unii,
        [("unrelated.txt", "0001\tTERM")],
        None,
        &Budget::default(),
    );
    assert!(matches!(
        missing,
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    let empty = load_unii(&[("UNII_Records_10Apr2026.txt", "UNII\tDisplay Name\n")]);
    assert_eq!(
        outcomes(
            &empty,
            LookupTarget::Code,
            &[Some("0001H6R5H1")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Fail]
    );
}

#[test]
fn malformed_unii_input_is_rejected_without_a_partial_dictionary() {
    for (name, contents) in [
        (
            "UNII_Records_10Apr2026.txt",
            "UNII\tDisplay Name\nONLYONE\n",
        ),
        ("UNII_Records_10Apr2026.txt", ""),
    ] {
        assert!(matches!(
            ExternalDictionary::from_files(
                ExternalDictionaryType::Unii,
                [(name, contents)],
                None,
                &Budget::default(),
            ),
            Err(EvaluationError::InvalidDefinition { .. })
        ));
    }

    let invalid_utf8 = ExternalDictionary::from_files(
        ExternalDictionaryType::Unii,
        [("UNII_Records_10Apr2026.txt", b"UNII\t\xff".as_slice())],
        None,
        &Budget::default(),
    );
    assert!(matches!(
        invalid_utf8,
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

#[test]
fn unii_budget_is_held_while_the_dictionary_is_alive() {
    let budget = Budget::default();
    assert_eq!(budget.usage().0, 0);
    let dictionary = ExternalDictionary::from_files(
        ExternalDictionaryType::Unii,
        [("UNII_Records_10Apr2026.txt", unii_contents())],
        None,
        &budget,
    )
    .unwrap();
    assert!(budget.usage().0 > 0);
    drop(dictionary);
    assert_eq!(budget.usage().0, 0);
}

#[test]
fn unii_budget_excess_is_an_error_and_releases_the_reservation() {
    let budget = Budget::new(Some(1), None);
    let result = ExternalDictionary::from_files(
        ExternalDictionaryType::Unii,
        [("UNII_Records_10Apr2026.txt", unii_contents())],
        None,
        &budget,
    );
    assert!(matches!(
        result,
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(budget.usage().0, 0);
}

fn load_medrt(files: &[(&str, &str)]) -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Medrt,
        files.iter().copied(),
        None,
        &Budget::default(),
    )
    .unwrap()
}

fn medrt_files<'a>() -> [(&'a str, &'a str); 2] {
    [
        (
            "MEDRT.txt",
            concat!(
                "1-Compartment [PK]\tN0000000060\tMED-RT\n",
                "No Classification\tN0000009999\tMED-RT\n",
                "Nested [X] [Y]\tN0000000001\tMED-RT\n",
            ),
        ),
        (
            "MEDRT_Release_Notes.txt",
            "April 2026 MED-RT (version name 2026.04.06)\n\nnotes\n",
        ),
    ]
}

#[test]
fn medrt_version_comes_from_the_release_notes_first_line() {
    let dictionary = load_medrt(&medrt_files());
    assert_eq!(dictionary.version(), Some("April 2026"));
}

#[test]
fn medrt_extracts_bracketed_term_and_keeps_untagged_rows_for_code_lookup() {
    let dictionary = load_medrt(&medrt_files());
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[Some("N0000000060"), Some("N0000009999"), Some("missing")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Pass, RowOutcome::Fail]
    );
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[
                Some("1-Compartment"),
                Some("1-Compartment [PK]"),
                Some("No Classification"),
                Some("Nested"),
            ],
            &LookupOptions::default(),
        ),
        [
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Fail,
            RowOutcome::Pass,
        ]
    );
}

#[test]
fn medrt_untagged_term_never_matches_even_when_the_source_text_matches() {
    let dictionary = load_medrt(&medrt_files());
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[Some("No Classification"), None, Some("")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Fail, RowOutcome::Fail, RowOutcome::Fail]
    );
}

#[test]
fn medrt_requires_terminology_and_release_files() {
    for files in [
        vec![("MEDRT.txt", "A [T]\tN1\n")],
        vec![("MEDRT_Release_Notes.txt", "April 2026 MED-RT x\n")],
    ] {
        assert!(matches!(
            ExternalDictionary::from_files(
                ExternalDictionaryType::Medrt,
                files,
                None,
                &Budget::default(),
            ),
            Err(EvaluationError::InvalidDefinition { .. })
        ));
    }
}

#[test]
fn medrt_release_notes_without_the_version_separator_are_rejected() {
    let result = ExternalDictionary::from_files(
        ExternalDictionaryType::Medrt,
        [
            ("MEDRT.txt", "A [T]\tN1\n"),
            ("MEDRT_Release_Notes.txt", "no separator\n"),
        ],
        None,
        &Budget::default(),
    );
    assert!(matches!(
        result,
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

fn snomed_row(id: &str, active: &str, concept: &str, term: &str) -> String {
    format!(
        "{id}\t20000000\t{active}\t999999999999999999\t{concept}\ten\t999999999999999999\t{term}\t999999999999999999\n"
    )
}

fn snomed_header() -> &'static str {
    "id\teffectiveTime\tactive\tmoduleId\tconceptId\tlanguageCode\ttypeId\tterm\tcaseSignificanceId\n"
}

fn snomed_files() -> Vec<(String, String)> {
    vec![
        (
            "sct2_Description_Full-en_INT_20990101.txt".to_string(),
            format!(
                "{}{}{}{}",
                snomed_header(),
                snomed_row("0001", "0", "100000000", "Description term"),
                snomed_row("0001", "0", "100000000", "Description term"),
                snomed_row("0002", "1", "100000001", "Shared term"),
            ),
        ),
        (
            "sct2_TextDefinition_Full-en_INT_20990101.txt".to_string(),
            format!(
                "{}{}{}",
                snomed_header(),
                snomed_row("0003", "0", "100000002", "Text definition"),
                snomed_row("0004", "1", "100000003", "Shared term"),
            ),
        ),
    ]
}

fn load_snomed_files(files: &[(String, String)]) -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Snomed,
        files
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str())),
        None,
        &Budget::default(),
    )
    .unwrap()
}

#[test]
fn snomed_uses_description_id_not_concept_id_and_keeps_inactive_rows() {
    let files = snomed_files();
    let dictionary = load_snomed_files(&files);
    assert_eq!(dictionary.version(), Some("20990101"));
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[
                Some("0001"),
                Some("100000000"),
                Some("0003"),
                Some("missing"),
            ],
            &LookupOptions::default(),
        ),
        [
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Pass,
            RowOutcome::Fail,
        ]
    );
}

#[test]
fn snomed_terms_from_description_and_text_definition_are_both_valid() {
    let files = snomed_files();
    let dictionary = load_snomed_files(&files);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[
                Some("Description term"),
                Some("Text definition"),
                Some("Shared term"),
                Some("missing"),
            ],
            &LookupOptions::default(),
        ),
        [
            RowOutcome::Pass,
            RowOutcome::Pass,
            RowOutcome::Pass,
            RowOutcome::Fail,
        ]
    );
}

#[test]
fn snomed_deduplicates_an_identical_pair_within_one_file_kind() {
    let files = snomed_files();
    let dictionary = load_snomed_files(&files);
    assert_eq!(dictionary.rows.len(), 4);
}

#[test]
fn snomed_accepts_only_one_file_kind() {
    let files = vec![snomed_files().remove(0)];
    let dictionary = load_snomed_files(&files);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[Some("0001"), Some("0003")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Fail]
    );
}

#[test]
fn snomed_rejects_missing_or_inconsistent_rf2_metadata() {
    assert!(matches!(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Snomed,
            [("unrelated.txt", "id\tterm\n1\ta\n")],
            None,
            &Budget::default(),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    for second_name in [
        "sct2_TextDefinition_Full-en_INT_20990102.txt",
        "sct2_TextDefinition_Full-fr_INT_20990101.txt",
        "sct2_TextDefinition_Full-en_US_20990101.txt",
        "sct3_TextDefinition_Full-en_INT_20990101.txt",
    ] {
        let mut files = vec![snomed_files().remove(0)];
        let (_, text) = &snomed_files()[1];
        files.push((second_name.to_string(), text.clone()));
        assert!(
            matches!(
                ExternalDictionary::from_files(
                    ExternalDictionaryType::Snomed,
                    files
                        .iter()
                        .map(|(name, text)| (name.as_str(), text.as_str())),
                    None,
                    &Budget::default(),
                ),
                Err(EvaluationError::InvalidDefinition { .. })
            ),
            "accepted inconsistent file {second_name}"
        );
    }
}

#[test]
fn snomed_rejects_duplicate_file_kind_or_missing_required_columns() {
    let files = snomed_files();
    let mut duplicate = files.clone();
    duplicate.push(files[0].clone());
    assert!(matches!(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Snomed,
            duplicate
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str())),
            None,
            &Budget::default(),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    let malformed = vec![(
        "sct2_Description_Full-en_INT_20990101.txt".to_string(),
        "id\tconceptId\n0001\t100000000\n".to_string(),
    )];
    assert!(matches!(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Snomed,
            malformed
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str())),
            None,
            &Budget::default(),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

fn load_meddra_files(files: &[(String, String)]) -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Meddra,
        files
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str())),
        None,
        &Budget::default(),
    )
    .unwrap()
}

fn meddra_files() -> Vec<(String, String)> {
    vec![
        (
            "meddra_release.asc".to_string(),
            "29.0$ENG$Test\n".to_string(),
        ),
        (
            "llt.asc".to_string(),
            concat!(
                "10000001$LLT TERM$20000001$$$$$$$N$$\n",
                "00042$ZERO CODE TERM$20000001$$$$$$$N$$\n",
                "10000002$OVERLAPPING TERM$20000001$$$$$$$N$$\n",
            )
            .to_string(),
        ),
        (
            "pt.asc".to_string(),
            "20000001$PT ONLY TERM$$30000001$$$$$$$$\n".to_string(),
        ),
        (
            "hlt.asc".to_string(),
            "30000001$OVERLAPPING TERM$$$$$$$$$\n".to_string(),
        ),
        ("hlgt.asc".to_string(), "".to_string()),
        ("soc.asc".to_string(), "".to_string()),
    ]
}

fn filter_options(attribute: &str, value: &str) -> LookupOptions {
    LookupOptions {
        filter_attribute: Some(attribute.to_string()),
        filter_value: Some(value.to_string()),
        ..LookupOptions::default()
    }
}

fn meddra_code_check() -> DictionaryCheck {
    DictionaryCheck::new(
        "MEDDRC".to_string(),
        "is_not_valid_meddra_code_reference",
        LookupOptions::default(),
    )
    .unwrap()
}

#[test]
fn meddra_reads_release_metadata_and_dollar_delimited_hierarchies() {
    let files = meddra_files();
    let dictionary = load_meddra_files(&files);
    assert_eq!(dictionary.version(), Some("29.0"));
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[Some("10000001"), Some("00042"), Some("20000001")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Pass, RowOutcome::Pass]
    );
}

#[test]
fn meddra_term_type_filter_selects_only_the_requested_hierarchy() {
    let files = meddra_files();
    let dictionary = load_meddra_files(&files);
    let hlt = filter_options("term_type", "HLT");
    let llt = filter_options("term_type", "LLT");
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[Some("OVERLAPPING TERM"), Some("PT ONLY TERM")],
            &hlt,
        ),
        [RowOutcome::Pass, RowOutcome::Fail]
    );
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[Some("OVERLAPPING TERM"), Some("LLT TERM")],
            &llt,
        ),
        [RowOutcome::Pass, RowOutcome::Pass]
    );
}

#[test]
fn meddra_integer_and_integral_float_codes_compare_as_decimal_text() {
    use arrow_array::{Float64Array, Int64Array};

    let files = meddra_files();
    let dictionary = load_meddra_files(&files);
    let ints: ArrayRef = Arc::new(Int64Array::from(vec![Some(10000001), Some(42), None]));
    assert_eq!(
        dictionary
            .outcomes(
                LookupTarget::Code,
                LookupPolarity::NotValid,
                ints.as_ref(),
                &LookupOptions::default(),
                &Budget::default(),
            )
            .unwrap(),
        [RowOutcome::Pass, RowOutcome::Fail, RowOutcome::Fail]
    );

    let floats: ArrayRef = Arc::new(Float64Array::from(vec![
        Some(10000001.0),
        Some(10000001.5),
        Some(f64::NAN),
        None,
    ]));
    assert_eq!(
        dictionary
            .outcomes(
                LookupTarget::Code,
                LookupPolarity::NotValid,
                floats.as_ref(),
                &LookupOptions::default(),
                &Budget::default(),
            )
            .unwrap(),
        [
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Fail,
            RowOutcome::Fail,
        ]
    );
}

#[test]
fn meddra_integral_decimal128_codes_compare_as_integer_text() {
    use arrow_array::Decimal128Array;

    let large = 10i128.pow(37) + 42;
    let large_text = large.to_string();
    let mut files = meddra_files();
    let llt = &mut files[1].1;
    llt.push_str("12$DECIMAL INTEGER TERM$20000001$$$$$$$N$$\n");
    llt.push_str("0$ZERO CODE TERM$20000001$$$$$$$N$$\n");
    llt.push_str(&format!(
        "{large_text}$LARGE CODE TERM$20000001$$$$$$$N$$\n"
    ));
    let dictionary = load_meddra_files(&files);
    let check = meddra_code_check();

    let decimals: ArrayRef = Arc::new(
        Decimal128Array::from(vec![Some(120i128), Some(15), Some(0), None])
            .with_precision_and_scale(38, 1)
            .unwrap(),
    );
    assert_eq!(
        check
            .codes(decimals.as_ref(), &dictionary, &Budget::default())
            .unwrap(),
        [
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Pass,
            RowOutcome::Fail,
        ]
    );

    assert_eq!(
        dictionary
            .matched(
                LookupTarget::Code,
                decimals.as_ref(),
                &LookupOptions::default(),
                &Budget::default(),
            )
            .unwrap(),
        [true, false, true, false]
    );

    let fraction: ArrayRef = Arc::new(
        Decimal128Array::from(vec![Some(120i128)])
            .with_precision_and_scale(38, 2)
            .unwrap(),
    );
    assert_eq!(
        check
            .codes(fraction.as_ref(), &dictionary, &Budget::default())
            .unwrap(),
        [RowOutcome::Fail]
    );

    let exact_large: ArrayRef = Arc::new(
        Decimal128Array::from(vec![Some(large)])
            .with_precision_and_scale(38, 0)
            .unwrap(),
    );
    assert_eq!(
        check
            .codes(exact_large.as_ref(), &dictionary, &Budget::default())
            .unwrap(),
        [RowOutcome::Pass]
    );
}

#[test]
fn meddra_rejects_unsupported_decimal128_even_with_zero_rows() {
    use arrow_array::Decimal128Array;

    assert!(accepts_input_type(
        ExternalDictionaryType::Meddra,
        LookupTarget::Code,
        &DataType::Decimal128(38, 18),
    ));
    assert!(!accepts_input_type(
        ExternalDictionaryType::Meddra,
        LookupTarget::Code,
        &DataType::Decimal128(2, -1),
    ));
    assert!(!accepts_input_type(
        ExternalDictionaryType::Unii,
        LookupTarget::Code,
        &DataType::Decimal128(38, 18),
    ));

    let files = meddra_files();
    let dictionary = load_meddra_files(&files);
    let check = meddra_code_check();
    let empty: ArrayRef = Arc::new(
        Decimal128Array::from(Vec::<Option<i128>>::new())
            .with_precision_and_scale(2, -1)
            .unwrap(),
    );
    assert!(matches!(
        check.codes(empty.as_ref(), &dictionary, &Budget::default()),
        Err(EvaluationError::IncompatibleTypes { .. })
    ));
}

#[test]
fn meddra_missing_requested_hierarchy_is_an_error_but_an_empty_file_is_data() {
    let files = meddra_files()
        .into_iter()
        .filter(|(name, _)| name != "llt.asc")
        .collect::<Vec<_>>();
    let dictionary = load_meddra_files(&files);
    let error = dictionary
        .outcomes(
            LookupTarget::Code,
            LookupPolarity::NotValid,
            utf8(&[Some("10000001")]).as_ref(),
            &filter_options("term_type", "LLT"),
            &Budget::default(),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::MissingReference { ref reason } if reason.contains("llt.asc")
    ));

    let files = meddra_files()
        .into_iter()
        .map(|(name, text)| {
            if name == "llt.asc" {
                (name, String::new())
            } else {
                (name, text)
            }
        })
        .collect::<Vec<_>>();
    let dictionary = load_meddra_files(&files);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[Some("10000001"), Some("20000001")],
            &filter_options("term_type", "LLT"),
        ),
        [RowOutcome::Fail, RowOutcome::Fail]
    );
}

#[test]
fn meddra_rejects_malformed_release_or_hierarchy_rows() {
    for (name, text) in [("meddra_release.asc", "29.0\n"), ("llt.asc", "ONLYCODE\n")] {
        let files = meddra_files()
            .into_iter()
            .map(|(file, contents)| {
                if file == name {
                    (file, text.to_string())
                } else {
                    (file, contents)
                }
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            ExternalDictionary::from_files(
                ExternalDictionaryType::Meddra,
                files
                    .iter()
                    .map(|(name, text)| (name.as_str(), text.as_str())),
                None,
                &Budget::default(),
            ),
            Err(EvaluationError::InvalidDefinition { .. })
        ));
    }
}

fn load_whodrug_files(files: &[(String, String)]) -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::WhoDrug,
        files
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str())),
        None,
        &Budget::default(),
    )
    .unwrap()
}

fn whodrug_atc_text() -> &'static str {
    concat!(
        "A,1,LEVEL A\n",
        "A01,2,LEVEL A01\n",
        "A01A,3,LEVEL A01A\n",
        "A01AA,4,LEVEL A01AA\n",
        "B,1,LEVEL B\n",
        "B01,2,LEVEL B01\n",
        "B01A,3,LEVEL B01A\n",
        "B01AA,4,LEVEL B01AA\n",
    )
}

fn whodrug_b3_files() -> Vec<(String, String)> {
    vec![
        (
            "Version.csv".to_string(),
            "\"WHODRUG GLOBAL B3 September 1, 2020\",GLOBALB3Sep20\n".to_string(),
        ),
        ("INA.csv".to_string(), whodrug_atc_text().to_string()),
        (
            "DDA.csv".to_string(),
            concat!(
                "123456,01,001,0,A01AA,0,*\n",
                "789012,01,001,0,A01AA,0,*\n",
                "999999,01,001,0,B01AA,0,*\n",
            )
            .to_string(),
        ),
        (
            "DD.csv".to_string(),
            concat!("123456,,,,,,,,,,,DRUG A\n", "789012,,,,,,,,,,,DRUG B\n",).to_string(),
        ),
    ]
}

fn whodrug_c3_files() -> Vec<(String, String)> {
    vec![
        (
            "Version.csv".to_string(),
            "\"WHODRUG GLOBAL C3 March 1, 2022\",GLOBALC3Mar22\n".to_string(),
        ),
        ("ATC.csv".to_string(), whodrug_atc_text().to_string()),
        ("ThG.csv".to_string(), "x,A01AA,x,x,MP001\n".to_string()),
        ("MP.csv".to_string(), "MP001,,,,,,,,C3 DRUG\n".to_string()),
    ]
}

#[test]
fn whodrug_b3_reads_version_atc_hierarchy_and_multiple_drug_names() {
    let files = whodrug_b3_files();
    let dictionary = load_whodrug_files(&files);
    assert_eq!(dictionary.version(), Some("20200901"));
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[
                Some("A01AA"),
                Some("A01A"),
                Some("123456"),
                Some("MULTIPLE"),
            ],
            &LookupOptions::default(),
        ),
        [
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Fail,
            RowOutcome::Pass,
        ]
    );
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[Some("DRUG A"), Some("DRUG B"), Some("MULTIPLE")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Pass, RowOutcome::Pass]
    );
}

#[test]
fn whodrug_level_lookup_uses_the_exact_hierarchy_names() {
    let files = whodrug_b3_files();
    let dictionary = load_whodrug_files(&files);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Level,
            &[
                Some("LEVEL A"),
                Some("LEVEL A01"),
                Some("LEVEL A01A"),
                Some("LEVEL A01AA"),
                Some("level a"),
                Some("MULTIPLE"),
            ],
            &LookupOptions::default(),
        ),
        [
            RowOutcome::Pass,
            RowOutcome::Pass,
            RowOutcome::Pass,
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Fail,
        ]
    );
}

#[test]
fn whodrug_case_insensitive_term_lookup_does_not_fold_multiple() {
    let files = whodrug_b3_files();
    let dictionary = load_whodrug_files(&files);
    let options = LookupOptions {
        case_insensitive: true,
        ..LookupOptions::default()
    };
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[Some("drug a"), Some("multiple")],
            &options,
        ),
        [RowOutcome::Pass, RowOutcome::Fail]
    );
}

#[test]
fn whodrug_term_lookup_requires_both_drug_files_but_code_and_level_do_not() {
    let files = whodrug_b3_files()
        .into_iter()
        .filter(|(name, _)| name != "DD.csv")
        .collect::<Vec<_>>();
    let dictionary = load_whodrug_files(&files);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[Some("A01AA")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass]
    );
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Level,
            &[Some("LEVEL A01AA")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass]
    );
    let error = dictionary
        .outcomes(
            LookupTarget::Term,
            LookupPolarity::NotValid,
            utf8(&[Some("DRUG A")]).as_ref(),
            &LookupOptions::default(),
            &Budget::default(),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::MissingReference { ref reason } if reason.contains("DDA.csv") && reason.contains("DD.csv")
    ));
}

#[test]
fn whodrug_present_drug_files_with_no_matching_drug_are_an_ordinary_nonmatch() {
    let files = whodrug_b3_files()
        .into_iter()
        .map(|(name, text)| {
            if name == "DD.csv" {
                (name, "999999,,,,,,,,,,,OTHER DRUG\n".to_string())
            } else {
                (name, text)
            }
        })
        .collect::<Vec<_>>();
    let dictionary = load_whodrug_files(&files);
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[Some("A01AA")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass]
    );
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[Some("DRUG A"), Some("OTHER DRUG")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Fail, RowOutcome::Pass]
    );
}

#[test]
fn whodrug_c3_joins_atc_through_medicinal_product_ids() {
    let files = whodrug_c3_files();
    let dictionary = load_whodrug_files(&files);
    assert_eq!(dictionary.version(), Some("20220301"));
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Code,
            &[Some("A01AA"), Some("MP001")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Fail]
    );
    assert_eq!(
        outcomes(
            &dictionary,
            LookupTarget::Term,
            &[Some("C3 DRUG"), Some("MP001"), Some("DRUG A")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Fail, RowOutcome::Fail]
    );
}

#[test]
fn whodrug_rejects_malformed_version_and_rows() {
    for (name, text) in [
        ("Version.csv", "\"WHODRUG GLOBAL C3 not-a-date\",x\n"),
        ("INA.csv", "A,1\n"),
    ] {
        let files = whodrug_b3_files()
            .into_iter()
            .map(|(file, contents)| {
                if file == name {
                    (file, text.to_string())
                } else {
                    (file, contents)
                }
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            ExternalDictionary::from_files(
                ExternalDictionaryType::WhoDrug,
                files
                    .iter()
                    .map(|(name, text)| (name.as_str(), text.as_str())),
                None,
                &Budget::default(),
            ),
            Err(EvaluationError::InvalidDefinition { .. })
        ));
    }
}

fn loinc_csv() -> &'static str {
    concat!(
        "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged,EXTRA\n",
        "\"1000-1\",\"Active old\",\"ACTIVE\",\"2.70\",x\n",
        "\"1001-2\",\"Active current\",\"ACTIVE\",\"2.82\",x\n",
        "\"1002-3\",\"Deprecated old\",\"DEPRECATED\",\"2.72\",x\n",
        "\"1003-4\",\"Version ten\",\"ACTIVE\",\"2.10\",x\n",
        "\"1004-5\",\"No version\",\"ACTIVE\",\"\",x\n",
        "\"1005-6\",\"Future\",\"ACTIVE\",\"2.83\",x\n",
    )
}

fn load_loinc_files(files: &[(&str, &str)], version: Option<&str>) -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Loinc,
        files.iter().copied(),
        version,
        &Budget::default(),
    )
    .unwrap()
}

fn loinc_outcomes(
    dictionary: &ExternalDictionary,
    polarity: LookupPolarity,
    values: &[Option<&str>],
    options: &LookupOptions,
) -> Vec<RowOutcome> {
    dictionary
        .outcomes(
            LookupTarget::Code,
            polarity,
            utf8(values).as_ref(),
            options,
            &Budget::default(),
        )
        .unwrap()
}

#[test]
fn loinc_reads_csv_and_the_explicit_distribution_version() {
    let dictionary = load_loinc_files(&[("Loinc.csv", loinc_csv())], Some("2.82"));
    assert_eq!(dictionary.version(), Some("2.82"));
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::NotValid,
            &[Some("1000-1"), Some("missing"), None],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Fail, RowOutcome::Fail]
    );
}

#[test]
fn loinc_positive_lookup_fails_matching_rows() {
    let dictionary = load_loinc_files(&[("Loinc.csv", loinc_csv())], Some("2.82"));
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::Valid,
            &[Some("1000-1"), Some("missing")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Fail, RowOutcome::Pass]
    );
}

#[test]
fn loinc_status_filter_selects_deprecated_rows() {
    let dictionary = load_loinc_files(&[("Loinc.csv", loinc_csv())], Some("2.82"));
    let deprecated = filter_options("status", "DEPRECATED");
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::NotValid,
            &[Some("1002-3"), Some("1000-1")],
            &deprecated,
        ),
        [RowOutcome::Pass, RowOutcome::Fail]
    );
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::Valid,
            &[Some("1002-3"), Some("1000-1")],
            &deprecated,
        ),
        [RowOutcome::Fail, RowOutcome::Pass]
    );
}

#[test]
fn loinc_version_filter_uses_the_row_version_upper_bound() {
    let dictionary = load_loinc_files(&[("Loinc.csv", loinc_csv())], Some("2.82"));
    let up_to_282 = filter_options("version", "2.82");
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::NotValid,
            &[
                Some("1000-1"),
                Some("1001-2"),
                Some("1005-6"),
                Some("1004-5"),
                None,
            ],
            &up_to_282,
        ),
        [
            RowOutcome::Pass,
            RowOutcome::Pass,
            RowOutcome::Fail,
            RowOutcome::Fail,
            RowOutcome::Fail,
        ]
    );
}

#[test]
fn loinc_dotted_versions_compare_as_integer_sequences() {
    let dictionary = load_loinc_files(&[("Loinc.csv", loinc_csv())], Some("2.82"));
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::NotValid,
            &[Some("1003-4")],
            &filter_options("version", "2.9"),
        ),
        [RowOutcome::Fail]
    );
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::NotValid,
            &[Some("1003-4")],
            &filter_options("version", "2.10"),
        ),
        [RowOutcome::Pass]
    );
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::NotValid,
            &[Some("1000-1")],
            &filter_options("version", "2.10"),
        ),
        [RowOutcome::Fail]
    );
}

#[test]
fn loinc_reads_distribution_version_from_the_difference_report_name() {
    let dictionary = load_loinc_files(
        &[
            ("Loinc.csv", loinc_csv()),
            ("Loinc_2.82_DifferenceReport.pdf", ""),
        ],
        None,
    );
    assert_eq!(dictionary.version(), Some("2.82"));
}

#[test]
fn loinc_accepts_the_loinc_table_path_and_detects_conflicting_versions() {
    let dictionary = load_loinc_files(&[("LoincTable/Loinc.csv", loinc_csv())], Some("2.82"));
    assert_eq!(dictionary.version(), Some("2.82"));

    let conflicting = ExternalDictionary::from_files(
        ExternalDictionaryType::Loinc,
        [
            ("Loinc.csv", loinc_csv()),
            ("Loinc_2.81_DifferenceReport.pdf", ""),
        ],
        Some("2.82"),
        &Budget::default(),
    );
    assert!(matches!(
        conflicting,
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

#[test]
fn loinc_rejects_missing_required_columns_and_unsupported_lookup_options() {
    let malformed = "LOINC_NUM,COMPONENT,STATUS\n1000-1,A,ACTIVE\n";
    assert!(matches!(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Loinc,
            [("Loinc.csv", malformed)],
            None,
            &Budget::default(),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    let dictionary = load_loinc_files(&[("Loinc.csv", loinc_csv())], Some("2.82"));
    assert!(matches!(
        dictionary.outcomes(
            LookupTarget::Term,
            LookupPolarity::NotValid,
            utf8(&[Some("Active old")]).as_ref(),
            &LookupOptions::default(),
            &Budget::default(),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        dictionary.outcomes(
            LookupTarget::Code,
            LookupPolarity::NotValid,
            utf8(&[Some("1000-1")]).as_ref(),
            &LookupOptions {
                filter_attribute: Some("version".to_string()),
                filter_value: None,
                ..LookupOptions::default()
            },
            &Budget::default(),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

#[test]
fn meddra_version_selection_uses_latest_release_not_after_the_input_date() {
    let start = |text| parse_study_start_date(text).map(Some);
    // Right on and one day before each release boundary.
    assert_eq!(
        meddra_version_outcome(start("2026-03-01").unwrap(), "29.0"),
        RowOutcome::Pass
    );
    assert_eq!(
        meddra_version_outcome(start("2026-02-28").unwrap(), "29.0"),
        RowOutcome::Fail
    );
    assert_eq!(
        meddra_version_outcome(start("2025-09-01").unwrap(), "28.1"),
        RowOutcome::Pass
    );
    assert_eq!(
        meddra_version_outcome(start("2025-08-31").unwrap(), "28.1"),
        RowOutcome::Fail
    );
    // The rule's original version/date pairs.
    assert_eq!(
        meddra_version_outcome(start("2026-03-02").unwrap(), "29.0"),
        RowOutcome::Pass
    );
    assert_eq!(
        meddra_version_outcome(start("2025-09-02").unwrap(), "28.1"),
        RowOutcome::Pass
    );
    assert_eq!(
        meddra_version_outcome(start("2026-03-02").unwrap(), "28.1"),
        RowOutcome::Fail
    );
    // A declared version older than the selected release, and one
    // newer than every listed release, both fail.
    assert_eq!(
        meddra_version_outcome(start("2026-03-02").unwrap(), "23.1"),
        RowOutcome::Fail
    );
    assert_eq!(
        meddra_version_outcome(start("2026-03-02").unwrap(), "30.0"),
        RowOutcome::Fail
    );
    // A missing start date and one before the earliest release fail.
    assert_eq!(meddra_version_outcome(None, "29.0"), RowOutcome::Fail);
    assert_eq!(
        meddra_version_outcome(start("2020-08-31").unwrap(), "23.1"),
        RowOutcome::Fail
    );
}

#[test]
fn study_start_date_keeps_the_local_calendar_date_across_timezones() {
    let date = parse_study_start_date("2026-03-01T00:30:00+05:00").unwrap();
    assert_eq!(date, chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap());
    // The UTC instant falls on 2026-02-28, where 28.1 would win.
    assert_eq!(meddra_version_outcome(Some(date), "29.0"), RowOutcome::Pass);
    assert_eq!(
        parse_study_start_date("2026-03-01T23:00:00Z").unwrap(),
        chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap()
    );
}

#[test]
fn study_start_date_rejects_incomplete_or_malformed_values() {
    for value in [
        "",
        "2026",
        "2026-03",
        "2026-03-1",
        "2026/03/01",
        "2026-02-30",
        "2026-03-01T25:00:00",
        "not-a-date",
    ] {
        match parse_study_start_date(value) {
            Err(EvaluationError::IncompatibleTypes { reason }) => {
                assert!(reason.contains(value), "{value:?}: {reason}");
            }
            other => panic!("{value:?}: expected IncompatibleTypes, got {other:?}"),
        }
    }
}

#[test]
fn snomed_rejects_malformed_rf2_name_and_ignores_unrelated_sidecars() {
    // A recognized but malformed RF2 name — non-ASCII language
    // bytes — must fail rather than panic or be skipped, whether it
    // is the only file or mixed with valid ones.
    let malformed = "sct2_Description_Full-日本_INT_20990101.txt";
    assert!(matches!(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Snomed,
            [(malformed, "id\tterm\n1\ta\n")],
            None,
            &Budget::default(),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    let mut files = snomed_files();
    files.push((malformed.to_string(), "id\tterm\n9\tz\n".to_string()));
    assert!(matches!(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Snomed,
            files
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str())),
            None,
            &Budget::default(),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    // Other recognized-family variants and unrelated sidecars are
    // still ignored.
    let mut files = snomed_files();
    files.push((
        "sct2_Concept_Standard-en_INT_20990101.txt".to_string(),
        "id\tterm\n".to_string(),
    ));
    files.push(("notes.txt".to_string(), "anything".to_string()));
    let dictionary = load_snomed_files(&files);
    assert_eq!(dictionary.version(), Some("20990101"));
}

#[test]
fn loinc_streams_quoted_multiline_crlf_and_bom() {
    let text = concat!(
        "\u{feff}LOINC_NUM,COMPONENT,STATUS,VersionLastChanged,EXTRA\r\n",
        "\"1000-1\",\"first line\nsecond \"\"quoted\"\" line\",\"ACTIVE\",\"2.70\",x\r\n",
        "\"1001-2\",\"plain\",\"DEPRECATED\",\"2.72\"\r\n",
    );
    let dictionary = load_loinc_files(&[("Loinc.csv", text)], Some("2.70"));
    assert_eq!(dictionary.version(), Some("2.70"));
    assert_eq!(
        loinc_outcomes(
            &dictionary,
            LookupPolarity::NotValid,
            &[Some("1000-1"), Some("1001-2"), Some("missing")],
            &LookupOptions::default(),
        ),
        [RowOutcome::Pass, RowOutcome::Pass, RowOutcome::Fail]
    );
    assert_eq!(dictionary.rows.len(), 2);
    assert_eq!(
        dictionary.rows[0].terms,
        ["first line\nsecond \"quoted\" line".to_string()]
    );
}

#[test]
fn whodrug_repeated_links_and_names_retain_unique_terms() {
    let mut files = whodrug_b3_files();
    for (name, text) in files.iter_mut() {
        if name == "DDA.csv" {
            *text = concat!(
                "123456,01,001,0,A01AA,0,*\n",
                "789012,01,001,0,A01AA,0,*\n",
                "123456,01,001,0,A01AA,0,*\n",
                "999999,01,001,0,B01AA,0,*\n",
                "789012,01,001,0,A01AA,0,*\n",
            )
            .to_string();
        }
        if name == "DD.csv" {
            *text = concat!(
                "123456,,,,,,,,,,,DRUG A\n",
                "789012,,,,,,,,,,,DRUG B\n",
                "123456,,,,,,,,,,,DRUG A\n",
            )
            .to_string();
        }
    }
    let dictionary = load_whodrug_files(&files);
    let row = dictionary
        .rows
        .iter()
        .find(|row| row.code.as_deref() == Some("A01AA"))
        .expect("A01AA row");
    // Both drugs join once each — the link ids iterate in hash
    // order, so compare unordered.
    let mut terms = row.terms.clone();
    terms.sort();
    assert_eq!(terms, ["DRUG A".to_string(), "DRUG B".to_string()]);
}

#[test]
fn huge_irrelevant_quoted_field_overflows_tight_budget_then_releases() {
    let blob = "x".repeat(65536);
    let mut files = whodrug_b3_files();
    for (name, text) in files.iter_mut() {
        if name == "DD.csv" {
            *text = format!("123456,\"{blob}\",,,,,,,,,,DRUG A\n");
        }
    }
    // The dequoted blob lands only in scratch — the load succeeds
    // under the default budget and the term still resolves.
    let dictionary = load_whodrug_files(&files);
    assert_eq!(dictionary.rows[0].terms, ["DRUG A".to_string()]);

    // Under a tight working cap the same scratch growth is a
    // capacity error and every reservation is released.
    let tight = Budget::new(Some(8192), None);
    assert!(matches!(
        ExternalDictionary::from_files(
            ExternalDictionaryType::WhoDrug,
            files
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str())),
            None,
            &tight,
        ),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(tight.usage().0, 0);
}

impl super::ExternalDictionary {
    /// Evaluates one borrowed Arrow array and returns typed row outcomes.
    ///
    /// A `Valid` lookup fails rows whose value matches, while `NotValid`
    /// fails rows whose value does not match; this is the engine's usual
    /// convention that a satisfied check condition is a `fail` outcome.
    /// Null cells never match. Unsupported input array types are rejected
    /// before scanning, including for zero-row arrays.
    pub(crate) fn outcomes(
        &self,
        target: LookupTarget,
        polarity: LookupPolarity,
        array: &dyn Array,
        options: &LookupOptions,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        self.lookup(target, polarity, array, options, budget, |outcome| outcome)
    }
}
