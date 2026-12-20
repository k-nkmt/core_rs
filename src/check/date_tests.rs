use super::*;

#[test]
fn uncertain_analysis() {
    let analysis = analyze("2003---15");
    assert!(analysis.valid);
    assert_eq!(analysis.precision, Some(YEAR));
    assert_eq!(
        analysis.instant,
        NaiveDate::from_ymd_opt(2003, 1, 15)
            .unwrap()
            .and_hms_opt(0, 0, 0)
    );

    let analysis = analyze("2003-12-15T-:15");
    assert!(analysis.valid);
    assert_eq!(analysis.precision, Some(DAY));
    assert_eq!(
        analysis.instant,
        NaiveDate::from_ymd_opt(2003, 12, 15)
            .unwrap()
            .and_hms_opt(0, 15, 0)
    );

    let analysis = analyze("--12-15");
    assert!(analysis.valid);
    assert_eq!(analysis.precision, None);
    assert!(analysis.instant.is_some());

    let analysis = analyze("2023-02-31/2023-03-01");
    assert!(analysis.valid);
    assert_eq!(analysis.precision, Some(DAY));
    assert_eq!(analysis.instant, None);
}

#[test]
fn complete_shapes() {
    for text in [
        "2024-02-29",
        "20240229",
        "2024-W01-1",
        "2024W011",
        "2024-W01",
        "2024W01",
        "2024-02-29T12:30",
        "2024-02-29 12:30",
        "2024-02-29X12:30",
        "2024-02-29T12",
        "2024-02-29T1230",
        "2024-02-29T123045",
        "2024-02-29T12:30:45",
        "2024-02-29T12:30:45.5",
        "2024-02-29T12:30:45,5",
        "2024-02-29T12:30:45Z",
        "2024-02-29T12:30:45+09:00",
        "2024-02-29T12:30:45+0900",
        "2024-02-29T12:30:45+09:00:00",
        "2024-02-29T12:30:45+00:60",
        "2024-02-29\u{65e5}12:30",
    ] {
        assert!(is_complete_date(text), "{text:?} should be complete");
    }
    for text in [
        "2024",
        "2024-02",
        "2024-060",
        "2024060",
        "",
        "2024-02-29T12:30:45z",
        "2024-02-29T12:30:45+24:00",
        "2024-02-29T12:30:45+23:59:60",
        "9999-W52-7",
        "é€ABCZZ",
        "2024-éx-AA",
        "éé-01-01",
        "2024-01-01T12:34:56.",
    ] {
        assert!(!is_complete_date(text), "{text:?} should be incomplete");
    }
}

#[test]
fn strict_shapes() {
    for text in [
        "2024-02-29T12:34:56.",
        "2024-01-01T12:34.123",
        "2024-01-01T12:34:.123",
        "2023-02-30",
        "2024-01-01T12:34:56.9999999x",
    ] {
        assert!(
            parse_strict(text).is_none(),
            "{text:?} should fail the strict parse"
        );
    }
    let long_fraction = format!("2024-01-01T12:34:56.{}", "9".repeat(100));
    assert!(parse_strict(&long_fraction).is_some());
    assert!(!is_valid_date("2023-02-28\n"));
}

#[test]
fn instant_year_recheck() {
    let strict = parse_strict("0001-01-01T00:00+01:00").unwrap();
    assert_eq!(strict.instant(), None);
}
