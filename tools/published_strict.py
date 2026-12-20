"""Strict published-fixture acceptance, independent of saved engine output."""

from pathlib import Path, PurePosixPath

from published_comparison import comparison
from published_aggregate_expectation import (
    dataset_expectation, domain_presence_record_expectation, group_expectation,
    orthogonal_dataset_expectation, study_expectation,
)
from published_define_expectation import (
    combined_variable_expectation, define_contents_expectation, define_item_expectation, define_presence_expectation,
    define_variable_value_expectation,
    define_variable_expectation,
)
from published_inputs import declarations
from published_cell_expectation import submitted_cell_expectation
from published_record_expectation import (
    adjacent_record_expectation, grouped_count_expectation, record_check_outcomes, record_expectation,
    unannotated_regex_expectation,
)
from published_join_expectation import (
    child_expectation, joined_expectation, observed_join_origins, orthogonal_joined_record_outcomes,
    orthogonal_relrec_positive_outcomes, orthogonal_relrec_record_outcomes,
)
from published_row_eval import orthogonal_record_expectation, orthogonal_record_outcomes, variable_metadata_expectation
from published_vlm_expectation import vlm_expectations


TABLE_RULE_TYPES = {
    "Record Data", "Domain Presence Check", "Dataset Metadata Check", "Variable Metadata Check",
    "Value Check against Define XML VLM", "Variable Metadata Check against Define XML",
    "Value Check with Dataset Metadata", "Variable Metadata Check against Library Metadata",
    "Define Item Metadata Check", "Value Check with Variable Metadata",
    "Define Item Metadata Check against Library Metadata", "Dataset Contents Check against Define XML",
    "Value Check against Define XML Variable", "Value Check against Library Metadata",
    "Variable Metadata Check against Define XML and Library Metadata",
    "Global Value Check with Variable Metadata",
}


def _select(names, value, *, class_selector=False, kind=None):
    if names == ["ALL"]:
        return True
    if not isinstance(names, list) or not names or not all(
        isinstance(name, str) and name and name != "ALL" for name in names
    ):
        return None
    kinds = {
        "SUPP--": "supplemental",
        "AP--": "associated_persons",
        "SPLIT DATASETS": "split",
        "AP SPLIT DATASETS": "associated_persons_split",
    }
    unsupported_selector = False
    for name in names:
        if class_selector and name == "FINDINGS" and value == "FINDINGS ABOUT":
            return True
        if not class_selector and name in kinds:
            if kind == kinds[name]:
                return True
        elif not class_selector and (name.endswith("--") or "DATASETS" in name):
            unsupported_selector = True
        elif value == name:
            return True
    return None if unsupported_selector else False


def _applicability(scope, dataset, attrs):
    classes, domains = scope.get("Classes"), scope.get("Domains")
    if not isinstance(classes, dict) or not isinstance(domains, dict):
        return None
    if set(classes) not in ({"Include"}, {"Exclude"}) or set(domains) - {
        "Include", "Exclude", "include_split_datasets"
    }:
        return None
    kind = attrs.get("Dataset Kind") or dataset.get("derived_attributes", {}).get(
        "dataset_kind", {}
    ).get("value")
    class_tests = [
        (key == "Include", _select(names, dataset.get("class"), class_selector=True))
        for key, names in classes.items()
    ]
    domain = dataset.get("domain")
    split_flag = domains.get("include_split_datasets")
    split = kind in ("split", "associated_persons_split")
    included = _select(domains["Include"], domain, kind=kind) if "Include" in domains else True
    if split_flag is True:
        if not domains.get("Include"):
            included = split
        elif split is True:
            included = True
        elif split is None and included is False:
            included = None
    domain_tests = [(True, included)]
    if "Exclude" in domains:
        domain_tests.append((False, _select(domains["Exclude"], domain, kind=kind)))
    if split_flag is False:
        domain_tests.append((False, split))
    tests = class_tests + domain_tests
    if any(selected is not None and selected != wanted for wanted, selected in tests):
        return False
    return None if any(selected is None for _, selected in tests) else True


def scope_applicability(scope, dataset, attrs):
    """Independently resolve one submitted dataset against a rule Scope."""
    return _applicability(scope, dataset, attrs)


def _logical_dataset_targets(rule, entries, metadata, applicability):
    """Resolve Dataset report targets from independent submission attributes."""
    scope = rule["Scope"]["Domains"]
    if (rule.get("Rule Type") != "Record Data"
            or rule.get("Sensitivity") != "Dataset"
            or "include_split_datasets" in scope
            or any({"SPLIT DATASETS", "AP SPLIT DATASETS"}.intersection(scope.get(mode, ()))
                   for mode in ("Include", "Exclude"))
            or any(operation.get("operator") == "extract_metadata"
                   for operation in rule.get("Operations", ()) if isinstance(operation, dict))):
        return {}
    candidates = {}
    for name, attrs in entries:
        item = metadata[name]
        domain = item.get("domain")
        kind = attrs.get("Dataset Kind") or item.get("derived_attributes", {}).get(
            "dataset_kind", {}
        ).get("value")
        if domain and kind != "supplemental":
            associated = kind in ("associated_persons", "associated_persons_split")
            split = kind in ("split", "associated_persons_split")
            candidates.setdefault((domain, associated), []).append((name, split))
    logical = {}
    for (domain, associated), members in candidates.items():
        fragments = [name for name, split in members if split]
        complete = [name for name, split in members if not split]
        if (not fragments or len(members) < 2 or len(complete) > 1
                or (complete and PurePosixPath(complete[0]).stem.upper() != domain)):
            continue
        target = (domain, associated)
        representative = (complete or fragments)[0]
        logical[target] = tuple(complete or fragments)
        applies = applicability[representative]
        for name, _ in members:
            del applicability[name]
        applicability[target] = applies
    return logical


def _same_value(expected, actual):
    if type(expected) is not type(actual):
        return False
    if isinstance(expected, dict):
        return expected.keys() == actual.keys() and all(
            _same_value(value, actual[key]) for key, value in expected.items()
        )
    if isinstance(expected, list):
        return len(expected) == len(actual) and all(
            _same_value(left, right) for left, right in zip(expected, actual)
        )
    return expected == actual


def _same_findings(expected, actual, level):
    if not isinstance(actual, list) or len(expected) != len(actual):
        return False
    if level in ("dataset", "group"):
        return _same_value(expected, actual)
    required = {"row_number", "values"}
    optional = {"variable_name"}
    if not all(
        isinstance(item, dict) and required <= set(item) <= required | optional
        and type(item["row_number"]) is int and isinstance(item["values"], dict)
        for item in [*expected, *actual]
    ):
        return False
    for left, right in zip(sorted(expected, key=lambda item: item["row_number"]),
                           sorted(actual, key=lambda item: item["row_number"])):
        values = left["values"]
        if (set(left) != set(right)
                or left["row_number"] != right["row_number"]
                or ("variable_name" in left
                    and not _same_value(left["variable_name"], right["variable_name"]))
                or values.keys() != right["values"].keys()
                or any(type(value) is not type(right["values"][name]) or value != right["values"][name]
                       for name, value in values.items())):
            return False
    return True


def _same_fixture_path(recorded, curated):
    """Compare pinned-fixture paths independently of the invocation spelling.

    Replacement provenance records the spelling derived from `--root`: the
    documented relative `upstream/sdtm_rules` invocation and the default
    absolute root therefore produce different strings for the same fixture
    file.  Curated pinned paths instead resolve against this repository, so
    a differently located lookalike path does not count as coverage.
    """
    if not isinstance(recorded, str) or not isinstance(curated, str) or not recorded or not curated:
        return False
    pinned = PurePosixPath(curated)
    pinned_parts = pinned.parts
    if (len(pinned_parts) < 3 or pinned_parts[:2] != ("upstream", "sdtm_rules")
            or ".." in pinned_parts):
        return recorded == curated
    try:
        expected = (Path(__file__).resolve().parents[1] / Path(*pinned_parts)).resolve()
        actual = Path(recorded)
        if not actual.is_absolute():
            actual = Path.cwd() / actual
        return actual.resolve() == expected
    except (OSError, ValueError):
        return False


def _correction_is_covered(correction, coverage):
    """Whether a curated coverage entry exactly identifies one applied edit."""
    required = {"path", "location", "before", "after", "reason"}
    return (
        isinstance(correction, dict) and isinstance(coverage, dict)
        and required <= coverage.keys()
        and all(
            _same_fixture_path(correction.get(key), value) if key == "path"
            else correction.get(key) == value
            for key, value in coverage.items()
        )
    )


def _input_corrections_covered(corrections, coverage):
    """One-to-one explicit coverage for every applied input correction."""
    if not corrections:
        return True
    if (not isinstance(corrections, list) or not isinstance(coverage, list)
            or len(corrections) != len(coverage)):
        return False
    remaining = list(coverage)
    for correction in corrections:
        index = next(
            (index for index, item in enumerate(remaining)
             if _correction_is_covered(correction, item)),
            None,
        )
        if index is None:
            return False
        remaining.pop(index)
    return True


def _positive_submission_report(record, rule):
    kind = rule.get("Rule Type")
    sensitivity = rule.get("Sensitivity")
    references = {ref["id"] for ref in record.get("references", [])}
    level = None
    if kind == "Domain Presence Check against Define XML" and sensitivity == "Record":
        level, report = "record", "define_presence"
        if "define" not in references:
            return comparison("pending", reason="the fixture has no verified Define document")
    elif sensitivity == "Study" and kind in ("Domain Presence Check", "Record Data", "STF Metadata Check"):
        level, report = "study", "study"
        if kind == "STF Metadata Check" and "stf" not in references:
            return comparison("pending", reason="the fixture has no verified STF document")
    if level is None:
        return None
    scope = rule.get("Scope", {})
    if (scope.get("Classes") != {"Include": ["ALL"]} or scope.get("Domains") != {"Include": ["ALL"]}):
        return comparison("pending", reason="strict applicability is not established for this submission report")
    expected = {
        "sensitivity": level, "status": "accepted", "diagnostic": None, "reports": [],
        report: {"status": "succeeded", "outcome": "pass", "diagnostic": None,
                 **({"finding": None} if report == "study" else {"finding_count": 0, "findings": []})},
    }
    result = record["result"]
    actual = {key: result[key] for key in ("sensitivity", "status", "diagnostic", "reports",
                                           "study", "define_presence") if key in result}
    checked = ["sensitivity", "submission_report", "report_outcome", "empty_findings"]
    if actual != expected:
        return comparison("different", checked, [
            {"field": "strict_result", "expected": expected, "actual": actual},
        ])
    return comparison("matches", checked)


def assess_strict(record, polarity, rule, sheets, *, validation=None, row_maps=None,
                  verified_findings=None, covered_input_corrections=None, verified_tig_scope=None):
    if record["execution"] != "succeeded":
        return comparison("not_compared", reason="execution did not succeed")
    if any(ref.get("kind") == "synthetic" for ref in record.get("references", [])):
        return comparison("pending", reason="a synthetic reference is not acceptance evidence")
    if record.get("reference_notes"):
        return comparison("pending", reason="a declared reference has not been verified")
    if polarity not in ("positive", "negative") or not isinstance(rule, dict):
        return comparison("pending", reason="strict expectation not implemented for this rule and polarity")
    if polarity == "positive" and any(any(value not in (None, "") for value in row.values())
           for index, row in sheets.get("Validation", {}).items() if index != 1):
        return comparison("pending", reason="positive fixture contains additional validation annotations")
    level = {"Record": "record", "Dataset": "dataset", "Group": "group"}.get(rule.get("Sensitivity"))
    scope = rule.get("Scope")
    if not isinstance(scope, dict) or set(scope) - {"Classes", "Domains", "Use Case", "Use_Case"}:
        return comparison("pending", reason="strict expectation not implemented for this sensitivity or Scope")
    try:
        entries = declarations(sheets)
    except (KeyError, ValueError):
        return comparison("pending", reason="cannot establish the submitted workbook inventory")
    # These are the submitted Arrow attributes, not fields read back from the reports.
    datasets = record.get("datasets", [])
    metadata = {item["file"]: item for item in datasets}
    if (not entries or len(entries) != len(metadata) or len(metadata) != len(datasets)
            or set(metadata) != {name for name, _ in entries} or any(name not in sheets for name in metadata)):
        return comparison("pending", reason="submitted input does not cover the workbook inventory")
    tig_domains = {}
    if any(isinstance(value, str) and value.strip().lower() == "tig"
           for row in sheets.get("Library", {}).values() for value in row.values()):
        # Case evidence supplies Use Case membership. Classes and Domains still apply.
        proof = verified_tig_scope or {}
        tig_domains = proof.get("domain_membership", {})
        if (proof.get("reference") not in {ref.get("id") for ref in record.get("references", [])}
                or proof.get("use_case") != scope.get("Use Case", scope.get("Use_Case"))
                or tig_domains.keys() != {item.get("domain") for item in datasets}
                or any(type(member) is not bool for member in tig_domains.values())):
            return comparison("pending", reason="TIG Scope needs independent use-case evidence")
    input_corrections = record.get("input_corrections") or []
    corrections_covered = _input_corrections_covered(input_corrections, covered_input_corrections)
    if polarity == "positive":
        submission = _positive_submission_report(record, rule)
        if submission is not None:
            return submission
    if polarity == "negative" and corrections_covered:
        refs = record.get("references", [])
        study = study_expectation(rule, validation, sheets, row_maps or {}, metadata, refs)
        presence = define_presence_expectation(rule, validation, metadata, refs)
        if study is not None or presence is not None:
            report = {"status": "succeeded", "outcome": "fail", "diagnostic": None}
            if study is not None:
                field, sensitivity = "study", "study"
                report["finding"] = study
            else:
                field, sensitivity = "define_presence", "record"
                report.update(findings=presence, finding_count=len(presence))
            expected = {"sensitivity": sensitivity, "status": "accepted", "diagnostic": None,
                        "reports": [], field: report}
            actual = {key: value for key, value in record["result"].items()
                      if key in expected or key in ("study", "define_presence")}
            checked = ["sensitivity", "submission_report", "report_outcome", f"{field}_full_projection"]
            if not _same_value(expected, actual):
                return comparison("different", checked, [
                    {"field": "strict_result", "expected": expected, "actual": actual},
                ])
            return comparison("matches", checked)
    if not level or rule.get("Rule Type") not in TABLE_RULE_TYPES:
        return comparison("pending", reason="strict expectation not implemented for this rule and sensitivity")
    expected_findings = {}
    expected_origins = None
    expected_outcomes = {}
    expected_skip_diagnostics = {}
    orthogonal_outcomes = None
    checked_record_positions = False
    variable_metadata = False
    findings_level = "dataset" if rule.get("Rule Type") == "Dataset Metadata Check" else level
    annotation_conflict = ""
    applicability = {
        name: tig_domains.get(metadata[name].get("domain"), True) and _applicability(scope, metadata[name], attrs)
        for name, attrs in entries
    }
    if None in applicability.values():
        return comparison("pending", reason="independent Scope evidence is incomplete")
    logical = _logical_dataset_targets(rule, entries, metadata, applicability) if level == "dataset" else {}
    if polarity == "positive":
        positive_applicable = [name for name, applies in applicability.items() if applies]
        if logical:
            proof = dataset_expectation(
                rule, sheets, validation, row_maps or {}, metadata, positive_applicable, logical=logical,
            )
            if proof is None or proof:
                return comparison("pending", reason="positive split Dataset outcome lacks independent evidence")
        elif rule.get("Rule Type") == "Record Data" and isinstance(rule.get("Check"), dict):
            outcomes, positions = {}, {}
            independent = record_check_outcomes(rule, sheets, row_maps or {}, metadata, positive_applicable)
            if independent is not None:
                outcomes.update(independent[0])
                positions.update(independent[1])
            relrec_positive = orthogonal_relrec_positive_outcomes(
                rule, sheets, metadata,
                [name for name in positive_applicable if name not in outcomes],
            )
            if relrec_positive is not None:
                for name, outcome in relrec_positive.items():
                    outcomes[name] = outcome
                    expected_skip_diagnostics[name] = "no_matched_rows"
            for derive in (orthogonal_record_outcomes, orthogonal_joined_record_outcomes):
                missing = [name for name in positive_applicable if name not in outcomes]
                if not missing:
                    break
                extra = derive(rule, sheets, metadata, missing, references=record.get("references"))
                if extra is None:
                    continue
                for name in missing:
                    if name in extra[0]:
                        outcomes[name] = extra[0][name]
                    if name in extra[1]:
                        positions[name] = extra[1][name]
            if positions:
                return comparison("pending", reason="positive fixture has independent Record violations")
            expected_outcomes = outcomes
        elif rule.get("Rule Type") == "Value Check against Define XML VLM":
            independent = vlm_expectations(
                rule, sheets, row_maps or {}, metadata, positive_applicable,
                record.get("references", []),
            )
            if any(expectation.outcome == "fail" for expectation in independent.values()):
                return comparison("pending", reason="positive fixture has independent VLM violations")
            expected_outcomes.update({
                name: expectation.outcome for name, expectation in independent.items()
            })
    if polarity == "negative":
        applicable = [name for name, applies in applicability.items() if applies]
        if input_corrections and not corrections_covered:
            return comparison("pending", reason="corrected input needs independent projection evidence")
        expected_findings = verified_findings
        if logical:
            expected_findings = dataset_expectation(
                rule, sheets, validation, row_maps or {}, metadata, applicable, logical=logical,
            )
            if expected_findings is None:
                return comparison("pending", reason="split Dataset locations or values lack independent evidence")
        if expected_findings is None and rule.get("Rule Type") == "Variable Metadata Check against Define XML and Library Metadata":
            combined = combined_variable_expectation(
                rule, sheets, validation, row_maps or {}, metadata, applicable, record.get("references", []),
            )
            if combined is not None:
                expected_findings, annotation_conflict = combined
                variable_metadata = True
        if expected_findings is None and rule.get("Rule Type") == "Variable Metadata Check against Define XML":
            define = define_variable_expectation(
                rule, sheets, validation, row_maps or {}, metadata, applicable, record.get("references", []),
            )
            if define is not None:
                expected_findings, annotation_conflict = define
                variable_metadata = True
        if expected_findings is None and rule.get("Rule Type") in (
                "Variable Metadata Check", "Variable Metadata Check against Library Metadata"):
            variable = variable_metadata_expectation(
                rule, sheets, validation, row_maps or {}, metadata, applicable,
                references=record.get("references"),
            )
            if variable is not None:
                expected_findings, annotation_conflict = variable
                variable_metadata = True
        if expected_findings is None and rule.get("Rule Type") in (
                "Value Check with Dataset Metadata", "Value Check with Variable Metadata",
                "Value Check against Library Metadata"):
            expected_findings = submitted_cell_expectation(
                rule, sheets, validation, row_maps or {}, metadata, applicable, record.get("references", []),
            )
        if expected_findings is None and rule.get("Rule Type") == "Value Check against Define XML Variable":
            expected_findings = define_variable_value_expectation(
                rule, sheets, validation, row_maps or {}, metadata, applicable, record.get("references", []),
            )
        if expected_findings is None and rule.get("Rule Type") in (
                "Define Item Metadata Check", "Define Item Metadata Check against Library Metadata"):
            define = define_item_expectation(
                rule, sheets, validation, row_maps or {}, metadata, applicable, record.get("references", []),
            )
            if define is not None:
                expected_findings, annotation_conflict = define
                variable_metadata = True
        if expected_findings is None and rule.get("Rule Type") == "Dataset Contents Check against Define XML":
            expected_findings = define_contents_expectation(
                rule, sheets, validation, row_maps or {}, metadata, applicable, record.get("references", []),
            )
        if expected_findings is None and rule.get("Match Datasets"):
            expected_findings = child_expectation(rule, sheets, validation, row_maps or {}, metadata, applicable)
            if expected_findings is None:
                joined = joined_expectation(
                    rule, sheets, validation, row_maps or {}, metadata, applicable,
                    references=record.get("references"),
                )
                if joined is not None:
                    expected_findings, expected_origins = joined
                    joined_outcomes = orthogonal_joined_record_outcomes(
                        rule, sheets, metadata, applicable, references=record.get("references"),
                    )
                    if joined_outcomes is not None:
                        expected_outcomes.update(joined_outcomes[0])
                    relrec_outcomes = orthogonal_relrec_record_outcomes(
                        rule, sheets, metadata, applicable,
                    )
                    if relrec_outcomes is not None:
                        outcomes, _positions, diagnostics = relrec_outcomes
                        expected_outcomes.update(outcomes)
                        expected_skip_diagnostics.update(diagnostics)
        if expected_findings is None:
            if findings_level == "dataset":
                expected_findings = dataset_expectation(
                    rule, sheets, validation, row_maps or {}, metadata,
                    applicable,
                )
                if expected_findings is None:
                    expected_findings = orthogonal_dataset_expectation(
                        rule, sheets, validation, row_maps or {}, metadata,
                        applicable, references=record.get("references"),
                    )
            elif level == "group":
                expected_findings = group_expectation(
                    rule, sheets, validation, row_maps or {}, metadata, applicable,
                )
            else:
                if rule.get("Rule Type") == "Domain Presence Check":
                    expected_findings = domain_presence_record_expectation(
                        rule, validation, row_maps or {}, metadata, applicable,
                    )
                orthogonal = orthogonal_record_expectation(
                    rule, sheets, validation, row_maps or {}, metadata, applicable,
                    references=record.get("references"),
                ) if expected_findings is None else None
                if orthogonal is not None:
                    expected_findings, orthogonal_outcomes = orthogonal
                if expected_findings is None:
                    expected_findings = record_expectation(
                        rule, sheets, validation, row_maps or {}, metadata, record_schema=True, applicable=applicable,
                    )
                if expected_findings is None:
                    expected_findings = adjacent_record_expectation(
                        rule, sheets, validation, row_maps or {}, metadata, applicable,
                    )
                if expected_findings is None:
                    expected_findings = unannotated_regex_expectation(
                        rule, sheets, validation, row_maps or {}, metadata, applicable,
                    )
                if expected_findings is None:
                    expected_findings = grouped_count_expectation(
                        rule, sheets, validation, row_maps or {}, metadata, applicable,
                    )
        if not expected_findings or set(expected_findings) - (metadata.keys() | logical.keys()):
            return comparison("pending", reason=f"independent {level.capitalize()} annotation or projected value is incomplete")
        if orthogonal_outcomes:
            expected_outcomes.update(orthogonal_outcomes)
        if findings_level == "record" and not variable_metadata and verified_findings is None:
            independent = record_check_outcomes(rule, sheets, row_maps or {}, metadata, applicable)
            if independent is not None:
                outcomes, positions = independent
                expected_outcomes.update(outcomes)
                annotated = {name: sorted(item["row_number"] for item in findings)
                             for name, findings in expected_findings.items() if findings}
                # The contradiction check needs complete independent evidence:
                # a dataset whose predicate abstains neither finds nor annotates
                # here, so partial coverage cannot arbitrate the annotations.
                if set(outcomes) >= set(applicable):
                    if positions != annotated:
                        return comparison("pending", reason="Record annotations contradict independent Check rows")
                    checked_record_positions = True
    source = {"sensitivity": level, "reports": []}
    input_indices = {name: index for index, name in enumerate(metadata)}
    result = record["result"]
    compare_logical = bool(logical) or any(report.get("source_input_indices") for report in result.get("reports", []))
    for name, applies in applicability.items():
        findings = expected_findings.get(name, [])
        if findings and not applies:
            return comparison("pending", reason="annotated finding is outside the independently determined Scope")
        outcome = expected_outcomes.get(name, ("fail" if findings else "pass") if applies else "skip")
        expected_report = {
            "file_name": None if name in logical else name, "status": "succeeded",
            "outcome": outcome, "finding_count": len(findings) if outcome != "skip" else None,
            "findings": findings,
            "diagnostic": (expected_skip_diagnostics.get(name, "row_skipped" if applies else "out_of_scope"))
            if outcome == "skip" else None,
        }
        if compare_logical:
            expected_report["logical_domain"] = name[0] if name in logical else None
            expected_report["source_input_indices"] = (
                [input_indices[member] for member in logical[name]] if name in logical else None
            )
        source["reports"].append(expected_report)

    fields = ("file_name", "status", "outcome", "finding_count", "findings", "diagnostic")
    if compare_logical:
        fields += ("logical_domain", "source_input_indices")
    observed = {
        "sensitivity": result.get("sensitivity"),
        "reports": [{key: report.get(key) for key in fields} for report in result.get("reports", [])],
    }
    for original, report in zip(result.get("reports", []), observed["reports"]):
        report["diagnostic"] = (report["diagnostic"] or {}).get("code")
        if compare_logical and report["source_input_indices"]:
            report["logical_domain"] = original.get("domain")
    for which in (source, observed):
        which["reports"].sort(key=lambda item: (str(item["file_name"]), item.get("source_input_indices") or []))
    if variable_metadata:
        findings_level = "variable"
    checked = ["sensitivity", "report_inventory", "report_outcomes",
               "empty_findings" if polarity == "positive" else f"{findings_level}_locations_and_full_projection"]
    if tig_domains:
        checked.append("tig_use_case_scope")
    if checked_record_positions:
        checked.append("independent_check_rows")
    if expected_origins is not None:
        checked.append("joined_source_rows")
        actual_origins = observed_join_origins(record)
        if expected_origins != actual_origins:
            return comparison("different", checked, [
                {"field": "joined_source_rows",
                 "expected": sorted(expected_origins.items()),
                 "actual": sorted(actual_origins.items()) if actual_origins is not None else None},
            ])
    expected_reports, actual_reports = source["reports"], observed["reports"]
    if (source["sensitivity"] != observed["sensitivity"]
            or len(expected_reports) != len(actual_reports)
            or any(
                any(expected[key] != actual[key] for key in fields if key != "findings")
                or not (_same_value(expected["findings"], actual["findings"]) if variable_metadata
                        else _same_findings(expected["findings"], actual["findings"], findings_level))
                for expected, actual in zip(expected_reports, actual_reports)
            )
            or result.get("status") != "accepted"
            or result.get("diagnostic") is not None
            or "study" in result or "define_presence" in result):
        return comparison("different", checked, [
            {"field": "strict_result", "expected": {**source, "status": "accepted"},
             "actual": {**observed, "status": result.get("status"), "diagnostic": result.get("diagnostic"),
                        **{key: result[key] for key in ("study", "define_presence") if key in result}},
             },
        ])
    if annotation_conflict:
        return comparison("pending", checked, reason=f"Variable annotations contradict source: {annotation_conflict}")
    return comparison("matches", checked)
