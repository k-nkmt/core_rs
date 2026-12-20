use super::*;

fn scope(include: &[&str]) -> ScopeSpec {
    ScopeSpec {
        classes: Selector::Any,
        domains_include: Some(Selector::Include(
            include.iter().map(|name| name.to_string()).collect(),
        )),
        domains_exclude: None,
        use_cases: None,
        include_split_datasets: None,
        subclasses_include: None,
        subclasses_exclude: None,
        data_structures_include: None,
        data_structures_exclude: None,
        datasets_include: None,
        datasets_exclude: None,
        dataset_or_domain_include: None,
        dataset_or_domain_exclude: None,
        dataset_or_domain_include_split_datasets: None,
    }
}

/// `SQ--` resolves like `SUPP--` — the upstream guide's
/// interchangeable spelling — against the declared kind, never
/// the name: a supplemental dataset applies whatever its name,
/// a regular dataset is excluded, and a missing kind simply
/// never matches — the same exclusion.
#[test]
fn sq_selector_matches_supplemental_kind() {
    let scope = scope(&["SQ--"]);
    let supp = DatasetEntry::new("supp")
        .with_name("WHATEVER")
        .with_kind(DatasetKind::Supplemental);
    assert_eq!(scope.domains_verdict(supp), Verdict::Applies);

    let regular = DatasetEntry::new("regular")
        .with_domain("SQAE")
        .with_kind(DatasetKind::Regular);
    assert_eq!(scope.domains_verdict(regular), Verdict::Excluded);

    let kindless = DatasetEntry::new("kindless");
    assert_eq!(scope.domains_verdict(kindless), Verdict::Excluded);
}

/// The `SQ--` item stays distinct at classification so the frozen
/// legacy entries keep flagging it as unsupported — only
/// resolution adopts the alias.
#[test]
fn sq_token_classifies_distinctly() {
    assert!(matches!(domain_item("SQ--"), Some(DomainItem::Sq)));
    assert!(matches!(domain_item("SUPP--"), Some(DomainItem::Derived)));
    assert!(matches!(
        DerivedDomain::from_token("SUPP--"),
        Some(DerivedDomain::Supplemental)
    ));
}
