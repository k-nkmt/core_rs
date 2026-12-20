"""Orthogonal data-only operation binding and Record Check evaluation.

This module independently re-derives row outcomes from source worksheet
data, the rule definition, and the pinned reference inputs alone.  It
implements the documented operation and operator semantics
compositionally: any mixture of the supported operation kinds, leaf
operators, and Boolean groups evaluates through the same path, and
genuinely unsupported kinds abstain rather than being pattern-matched
case by case.

When the workbook carries validation annotations they must agree with
the independent positions exactly — conflicting evidence stays pending.
When it carries none, the fully independent evaluation is itself the
expectation the engine output is compared against.
"""

import csv
import json
import re
from datetime import date
from decimal import Decimal
from functools import cache
from xml.etree import ElementTree
from pathlib import Path

from published_comparison import equal, json_list_agrees, regex_numeric_text, source_number_agrees, validation_groups
from published_inputs import dataset_table, load_reference_table
from published_record_expectation import _has_absence_guard, relationship_columns
from published_rowspace import FLOAT, INT, LIST, OTHER, TEXT, Column, RowSpace, infer_type, type_class


def _ig_document(references):
    """The IG library document among the pinned reference inputs, if unique.

    The IG carries a top-level ``domains`` (newer exports:
    ``dataset_names``) list where the model document does not; anything
    unreadable or ambiguous abstains.
    """
    import json
    from pathlib import Path
    if not references:
        return None
    root = Path(__file__).resolve().parent.parent
    found = []
    for reference in references:
        if not isinstance(reference, dict):
            continue
        for name in reference.get("files") or []:
            for candidate in (Path(name), root / name):
                if candidate.is_file():
                    try:
                        document = json.loads(candidate.read_text())
                    except (OSError, ValueError):
                        break
                    if (
                        isinstance(document, dict)
                        and isinstance(document.get("domains", document.get("dataset_names")), list)
                        and not isinstance(document.get("datasets"), list)
                    ):
                        found.append(document)
                    break
    if len(found) != 1:
        return None
    return found[0]


def _expand(name, domain):
    return domain + name[2:] if domain and isinstance(name, str) and name.startswith("--") else name


# ---------------------------------------------------------------------------
# Library model inputs
# ---------------------------------------------------------------------------


def _ascii_upper(text):
    """ASCII-only uppercase, matching the engine's key normalization."""
    return "".join(chr(ord(char) - 32) if "a" <= char <= "z" else char for char in text)


def _canonical_class(name):
    """The engine's canonical class form: ASCII-uppercased, the two
    `Special-Purpose` spellings folded to `SPECIAL PURPOSE`."""
    folded = _ascii_upper(name)
    return "SPECIAL PURPOSE" if folded in ("SPECIAL-PURPOSE", "SPECIAL-PURPOSE DATASETS") else folded


def _library_documents(references):
    """The (IG, model) document pair among the pinned references, or None.

    The IG carries a top-level ``domains`` (newer exports: ``dataset_names``)
    list, the model a top-level ``datasets`` list; the IG's
    ``_links.model.href`` names the model
    product/version the second document must declare.  Anything missing,
    duplicated, or inconsistent abstains.
    """
    if not references:
        return None
    root = Path(__file__).resolve().parent.parent
    igs, models = [], []
    for reference in references:
        if not isinstance(reference, dict):
            continue
        for name in reference.get("files") or []:
            for candidate in (Path(name), root / name):
                if candidate.is_file():
                    try:
                        document = json.loads(candidate.read_text())
                    except (OSError, ValueError):
                        break
                    if isinstance(document, dict):
                        if isinstance(document.get("datasets"), list):
                            models.append((document, candidate.name))
                        elif isinstance(document.get("domains", document.get("dataset_names")), list):
                            igs.append((document, candidate.name))
                    break
    if len(igs) != 1 or len(models) != 1:
        return None
    (ig, _), (model, model_file) = igs[0], models[0]
    link = ig.get("_links", {}).get("model", {}).get("href")
    if not isinstance(link, str):
        return None
    expected = "-".join(link.rstrip("/").split("/")[-2:]) + ".json"
    if model_file != expected:
        return None
    return ig, model


def _ordered_variables(record):
    """A class or dataset record's variables in ordinal order — ties keep
    document order.  Ordinals are digit strings in the published exports;
    a missing or non-numeric one sorts as zero rather than abstaining,
    matching the positional fallback of a malformed document."""
    def ordinal(item):
        try:
            return int(item.get("ordinal") or 0)
        except (TypeError, ValueError):
            return 0
    return sorted(record, key=ordinal)


def _library_domains(document):
    """{uppercase domain: (canonical class, variables)} for one standard.

    Class-nested datasets and root-level datasets with a resolvable
    ``_links.parentClass`` are flattened together — the mirror pairs the
    model publishes under both are identical records, so a consistent
    duplicate is fine; a conflicting one makes the domain ambiguous and
    it is dropped.
    """
    def canonical(title):
        return _canonical_class(title) if isinstance(title, str) and title.strip() else None
    classes = {}
    for cls in document.get("classes") or []:
        if isinstance(cls, dict) and isinstance(cls.get("name"), str):
            classes[_canonical_class(cls["name"])] = cls
    domains = {}
    def visit(dataset, class_name):
        if not isinstance(dataset, dict) or not isinstance(dataset.get("name"), str) or not class_name:
            return
        name = _ascii_upper(dataset["name"])
        entry = (class_name, _ordered_variables(dataset.get("datasetVariables") or []))
        if name in domains and domains[name] != entry:
            domains[name] = None  # conflicting duplicate — ambiguous
        elif name not in domains:
            domains[name] = entry
    for cls in document.get("classes") or []:
        if not isinstance(cls, dict) or not isinstance(cls.get("name"), str):
            continue
        for dataset in cls.get("datasets") or []:
            visit(dataset, _canonical_class(cls["name"]))
    for dataset in document.get("datasets") or []:
        if not isinstance(dataset, dict):
            continue
        title = (dataset.get("_links") or {}).get("parentClass", {}).get("title")
        class_name = canonical(title)
        if class_name is None and isinstance(title, str):
            matches = [name for name, cls in classes.items()
                       if isinstance(cls.get("label"), str) and cls["label"].upper() == title.upper()]
            if len(matches) == 1:
                class_name = matches[0]
        visit(dataset, class_name)
    return {name: entry for name, entry in domains.items() if entry is not None}


def _library_classes(document):
    """{canonical class: variables} for one standard document."""
    return {
        _canonical_class(cls["name"]): _ordered_variables(cls.get("classVariables") or [])
        for cls in document.get("classes") or []
        if isinstance(cls, dict) and isinstance(cls.get("name"), str)
    }


_OBSERVATIONAL = ("FINDINGS", "FINDINGS ABOUT", "EVENTS", "INTERVENTIONS")


def _model_candidates(model_domains, model_classes, domain_upper, class_name, *, include_domain=True):
    """The model's candidate variables in logical order, unexpanded.

    Same-domain model record first, then — observational classes only —
    GENERAL OBSERVATIONS Identifiers, the selected class's variables
    (FINDINGS ABOUT interleaved into FINDINGS), and GENERAL OBSERVATIONS
    Timing roles.
    """
    candidates = []
    record = model_domains.get(domain_upper)
    if include_domain and record is not None:
        candidates.extend(record[1])
    observational = class_name if class_name in _OBSERVATIONAL else None
    generic = model_classes.get("GENERAL OBSERVATIONS") if observational else None
    if generic is not None:
        candidates.extend(v for v in generic if v.get("role") == "Identifier")
    selected = model_classes.get(observational) if observational else None
    if observational == "FINDINGS ABOUT":
        findings = model_classes.get("FINDINGS")
        if findings is not None and selected is not None:
            selected_by_name = {v.get("name"): v for v in selected if v.get("name")}
            findings_names = {v.get("name") for v in findings}
            split = next((index + 1 for index, v in enumerate(findings) if v.get("name") == "--TEST"),
                         len(findings))
            candidates.extend(selected_by_name.get(v.get("name"), v) for v in findings[:split])
            candidates.extend(v for v in selected if v.get("name") not in findings_names)
            candidates.extend(selected_by_name.get(v.get("name"), v) for v in findings[split:])
        elif selected is not None:
            candidates.extend(selected)
    elif selected is not None:
        candidates.extend(selected)
    if generic is not None:
        candidates.extend(v for v in generic if v.get("role") == "Timing")
    return candidates


def _expand_dedupe(variables, domain_upper):
    """Expand `--` names against the domain, deduped by expanded name in
    first-occurrence order."""
    values, seen = [], set()
    for variable in variables:
        name = variable.get("name")
        if not isinstance(name, str):
            continue
        expanded = domain_upper + name[2:] if name.startswith("--") else name
        if expanded in seen:
            continue
        seen.add(expanded)
        values.append(expanded)
    return values



def _expanded_variable_name(variable, domain_upper):
    name = variable.get("name") if isinstance(variable, dict) else None
    if not isinstance(name, str):
        return None
    return domain_upper + name[2:] if name.startswith("--") else name


def _collect_library_names(variables, domain_upper, select):
    """NameCollector semantics: expansion-order dedupe suppresses even rejected duplicates."""
    values, seen = [], set()
    for variable in variables:
        expanded = _expanded_variable_name(variable, domain_upper)
        if expanded is None or expanded in seen:
            continue
        if select(variable, expanded):
            values.append(expanded)
        seen.add(expanded)
    return values


def _library_class_for(ig_domains, model_domains, domain_upper, declared):
    entry = ig_domains.get(domain_upper)
    if entry is not None:
        return entry[0]
    record = model_domains.get(domain_upper)
    if record is not None:
        return record[0]
    return _canonical_class(declared) if isinstance(declared, str) and declared.strip() else None


def _library_lookup_parts(ig, model, domain, dataset_class):
    ig_domains = _library_domains(ig)
    model_domains = _library_domains(model)
    model_classes = _library_classes(model)
    domain_upper = _ascii_upper(domain)
    class_name = _library_class_for(ig_domains, model_domains, domain_upper, dataset_class)
    return ig_domains, model_domains, model_classes, domain_upper, class_name


def _core_selected_variables(ig, model, domain, dataset_class, expected):
    """`expected_variables`/`required_variables` over the pinned IG/model documents."""
    ig_domains, model_domains, model_classes, domain_upper, class_name = _library_lookup_parts(
        ig, model, domain, dataset_class)
    wanted = "Exp" if expected else "Req"
    values, seen = [], set()

    def visit(variables, select):
        for variable in variables:
            expanded = _expanded_variable_name(variable, domain_upper)
            if expanded is None or expanded in seen:
                continue
            if select(variable, expanded):
                values.append(expanded)
            seen.add(expanded)

    entry = ig_domains.get(domain_upper)
    if entry is not None:
        visit(entry[1], lambda variable, _: variable.get("core") == wanted)
    if model is not None:
        candidates = _model_candidates(model_domains, model_classes, domain_upper, class_name)
        def select(variable, expanded):
            core = variable.get("core")
            if core is not None:
                return core == wanted
            return (not expected and (expanded in ("STUDYID", "USUBJID", "DOMAIN")
                                      or expanded == domain_upper + "SEQ"))
        visit(candidates, select)
    return values



def _library_variable_lookup_any(ig, model, domain, dataset_class):
    """The engine's left-join Library variable lookup, tolerating custom domains."""
    ig_domains, model_domains, model_classes, domain_upper, class_name = _library_lookup_parts(
        ig, model, domain, dataset_class)
    ig_variables = {}
    entry = ig_domains.get(domain_upper)
    if entry is not None:
        ig_variables = {variable.get("name"): variable for variable in entry[1] if variable.get("name")}
    record = model_domains.get(domain_upper)
    model_variables = {}
    if record is not None:
        model_variables = {variable.get("name"): variable for variable in record[1] if variable.get("name")}

    def class_lookup(variables, name):
        if name in variables:
            return variables[name]
        if name.startswith(domain_upper) and name != domain_upper:
            return variables.get("--" + name[len(domain_upper):])
        return None

    ordered = []
    if class_name in _OBSERVATIONAL:
        ordered.append((model_classes.get(class_name, []), False))
        if class_name == "FINDINGS ABOUT":
            ordered.append((model_classes.get("FINDINGS", []), False))
        ordered.append((model_classes.get("GENERAL OBSERVATIONS", []), True))

    def lookup(name):
        if name in ig_variables:
            return ig_variables[name]
        if name in model_variables:
            return model_variables[name]
        for variables, generic in ordered:
            indexed = {variable.get("name"): variable for variable in variables if variable.get("name")}
            value = class_lookup(indexed, name)
            if value is not None and (not generic or value.get("role") in ("Identifier", "Timing")):
                return value
        return {}

    return lookup

def _library_column_order(ig, model, domain, dataset_class):
    """`get_column_order_from_library` over the pinned IG/model documents."""
    ig_domains, model_domains, model_classes, domain_upper, class_name = _library_lookup_parts(
        ig, model, domain, dataset_class)
    entry = ig_domains.get(domain_upper)
    if entry is None:
        return []
    ig_variables = entry[1]
    observational = class_name in _OBSERVATIONAL
    if not observational:
        return _expand_dedupe(ig_variables, domain_upper)

    candidates = _model_candidates(
        model_domains, model_classes, domain_upper, class_name, include_domain=False)

    def expanded(variable):
        return _expanded_variable_name(variable, domain_upper)

    def same_name(left, right):
        def strip_domain(value):
            return value[len(domain_upper):] if value.startswith(domain_upper) else None
        if left == right:
            return True
        if left.startswith("--") and not right.startswith("--"):
            return strip_domain(right) == left[2:]
        if right.startswith("--") and not left.startswith("--"):
            return strip_domain(left) == right[2:]
        return False

    merged = list(candidates)
    for index, candidate in enumerate(merged):
        replacement = next((variable for variable in ig_variables
                            if same_name(variable.get("name", ""), candidate.get("name", ""))), None)
        if replacement is not None:
            merged[index] = replacement
    for variable in ig_variables:
        if any(same_name(existing.get("name", ""), variable.get("name", "")) for existing in merged):
            continue
        role = variable.get("role")
        if role == "Identifier":
            index = sum(1 for existing in merged if existing.get("role") == "Identifier")
        elif role == "Timing":
            index = len(merged)
        else:
            index = len(merged) - sum(1 for existing in merged if existing.get("role") == "Timing")
        merged.insert(index, variable)
    values, seen = [], set()
    for variable in merged:
        name = expanded(variable)
        if name is not None and name not in seen:
            seen.add(name)
            values.append(name)
    return values

def _model_column_order(ig, model, domain, dataset_class, *, kind=None, parent=None):
    """`get_model_column_order` for one target dataset, or None to abstain.

    The class resolves IG-domain first, then the model domain record, then
    the declared dataset class; only the four observational classes select
    class variables.  Associated-persons datasets read the parent domain's
    order and append the AP class variables expanded against ``AP``.
    """
    if not isinstance(domain, str) or not domain:
        return None
    ig_domains = _library_domains(ig)
    model_domains = _library_domains(model)
    model_classes = _library_classes(model)

    def class_of(domain_upper, declared):
        entry = ig_domains.get(domain_upper)
        if entry is not None:
            return entry[0]
        record = model_domains.get(domain_upper)
        if record is not None:
            return record[0]
        return _canonical_class(declared) if isinstance(declared, str) and declared.strip() else None

    if kind in ("associated_persons", "associated_persons_split"):
        if not isinstance(parent, str) or not parent.strip():
            return None
        parent_upper = parent.upper()
        candidates = _model_candidates(model_domains, model_classes, parent_upper, class_of(parent_upper, None))
        values = _expand_dedupe(candidates, parent_upper)
        seen = set(values)
        for variable in model_classes.get("ASSOCIATED PERSONS", []):
            name = variable.get("name")
            if not isinstance(name, str):
                continue
            expanded = "AP" + name[2:] if name.startswith("--") else name
            if expanded not in seen:
                seen.add(expanded)
                values.append(expanded)
        return values

    domain_upper = domain.upper()
    candidates = _model_candidates(
        model_domains, model_classes, domain_upper, class_of(domain_upper, dataset_class))
    return _expand_dedupe(candidates, domain_upper)


# ---------------------------------------------------------------------------
# CT package inputs
# ---------------------------------------------------------------------------

_CT_PACKAGE_ID = re.compile(r"[a-z0-9](?:[a-z0-9-]*[a-z0-9])?ct-\d{4}-\d{2}-\d{2}")


def _ct_package_id_valid(package):
    """The engine's package-id shape, including a real calendar date."""
    if not _CT_PACKAGE_ID.fullmatch(package):
        return False
    try:
        date(*(int(part) for part in package.rsplit("-", 3)[-3:]))
    except ValueError:
        return False
    return True


def _ct_selection(sheets):
    """The workbook Library sheet's CT package selection, in row order.

    Mirrors the runner's reading: rows after the header whose product
    and version validate contribute ``<product>-<version>`` once, in
    first-occurrence order; anything else is not a CT selection row.
    """
    rows = (sheets or {}).get("Library") or {}
    headers = {label: column for column, label in rows.get(1, {}).items()}
    selection = []
    for index, row in sorted(rows.items()):
        if index == 1 or not isinstance(row, dict):
            continue
        product = row.get(headers.get("Product"))
        version = row.get(headers.get("Version"))
        if not product:
            continue
        product = str(product).strip().lower()
        version = str(version).strip().replace(".", "-")
        if not re.fullmatch(r"[a-z][a-z0-9]*", product) or not re.fullmatch(r"\d+(?:-\d+)+", version):
            continue
        if not product.endswith("ct"):
            continue
        package = f"{product}-{version}"
        if _CT_PACKAGE_ID.fullmatch(package) and package not in selection:
            selection.append(package)
    return selection


def _ct_term_lists(path):
    """One CT package as ``[(codelist code, metadata)]`` in document order.

    Metadata carries the parsed ``extensible`` flag and ``(concept id,
    submission value)`` term pairs.  The same malformed identities and
    duplicate codes the engine's loader rejects make the body unreadable
    here: independent evaluation abstains rather than guessing.
    """
    try:
        document = json.loads(Path(path).read_text())
    except (OSError, ValueError):
        return None
    if not isinstance(document, dict) or not isinstance(document.get("codelists"), list):
        return None
    codelists = []
    seen_codes = set()
    for codelist in document["codelists"]:
        if not isinstance(codelist, dict):
            return None
        code = codelist.get("conceptId")
        submission = codelist.get("submissionValue")
        terms_raw = codelist.get("terms", [])
        if (not isinstance(code, str) or not code.strip() or code in seen_codes
                or not isinstance(submission, str) or not submission.strip()
                or not isinstance(terms_raw, list)):
            return None
        seen_codes.add(code)
        raw_extensible = codelist.get("extensible")
        if raw_extensible is None:
            extensible = None
        elif isinstance(raw_extensible, str) and raw_extensible.lower() in ("true", "false"):
            extensible = raw_extensible.lower() == "true"
        else:
            return None
        terms = []
        term_codes, term_values = set(), set()
        for term in terms_raw:
            if not isinstance(term, dict):
                return None
            concept, value = term.get("conceptId"), term.get("submissionValue")
            if (not isinstance(concept, str) or not concept.strip()
                    or not isinstance(value, str) or not value.strip()
                    or concept in term_codes or value in term_values):
                return None
            term_codes.add(concept)
            term_values.add(value)
            terms.append((concept, value))
        codelists.append((code, {"extensible": extensible, "submission": submission, "terms": terms}))
    return codelists


def _ct_bodies(references):
    """The CT package bodies among the pinned references, in record order.

    Reference entries are identified by the package-id shape the runner
    records.  Returns an ordered ``{package id: term lists}`` mapping,
    or None when a CT reference is duplicated, malformed, or unreadable
    — the runner could not have evaluated with it either.
    """
    root = Path(__file__).resolve().parent.parent
    bodies = {}
    for reference in references or []:
        if not isinstance(reference, dict) or not isinstance(reference.get("id"), str):
            continue
        package = reference["id"]
        if not _ct_package_id_valid(package):
            continue
        files = reference.get("files")
        if (not isinstance(files, list) or len(files) != 1 or not isinstance(files[0], str)
                or package in bodies):
            return None
        resolved = next(
            (candidate for candidate in (Path(files[0]), root / files[0]) if candidate.is_file()),
            None,
        )
        if resolved is None:
            return None
        codelists = _ct_term_lists(resolved)
        if codelists is None:
            return None
        bodies[package] = codelists
    return bodies


def _ct_context(sheets, references):
    """The ``(selection, bodies)`` a static CT read resolves against.

    `selection` is the workbook Library sheet's package choice in row
    order — empty when it declares none, in which case the engine reads
    every loaded body — and `bodies` the loaded packages in reference
    order.  None when any CT body is unavailable.
    """
    bodies = _ct_bodies(references)
    if bodies is None:
        return None
    return _ct_selection(sheets), bodies


def _ct_family(package):
    lowered = package.lower()
    family, separator, _ = lowered.rpartition("ct-")
    return family if separator else None


def _ct_conditions(operation):
    """Parse the adopted CT condition clauses, or None for a malformed one."""
    conditions = operation.get("ct_conditions", [])
    if not isinstance(conditions, list):
        return None
    parsed = []
    for item in conditions:
        if not isinstance(item, dict):
            return None
        for key, value in item.items():
            if key not in ("Codelist Code", "Extensible", "Standard Type"):
                return None
            if value is not None and not isinstance(value, str):
                return None
            if key == "Extensible" and value not in (None, "Yes", "No"):
                return None
            parsed.append((key, value))
    return parsed


def _ct_condition_matches(key, expected, package, code, codelist):
    if key == "Codelist Code":
        return expected is not None and expected == code
    if key == "Extensible":
        wanted = None if expected is None else expected == "Yes"
        return codelist["extensible"] == wanted
    family = _ct_family(package)
    return expected is not None and family is not None and family.lower() == expected.lower()


def _ct_attribute_values(packages, attribute, conditions):
    """The engine's ordered, first-occurrence-deduplicated CT attribute list."""
    values, seen = [], set()
    for package, codelists in packages:
        for code, codelist in codelists:
            if not all(_ct_condition_matches(key, expected, package, code, codelist)
                       for key, expected in conditions):
                continue
            if attribute == "Codelist Code":
                emitted = [code]
            elif attribute == "Term CCODE":
                emitted = [concept for concept, _ in codelist["terms"]]
            else:
                emitted = [value for _, value in codelist["terms"]]
            for value in emitted:
                if value not in seen:
                    seen.add(value)
                    values.append(value)
    return values


def _ct_matches_version(package, key):
    """Whether a row key names a package by date or full id, ASCII-folding the id."""
    if not isinstance(key, str):
        return False
    lowered = package.lower()
    _, separator, date = lowered.rpartition("ct-")
    if not separator:
        return False
    if key == date:
        return True
    return key.lower() == lowered


def _ct_packages_for_names(names, bodies):
    packages = []
    for package in names:
        if package not in bodies:
            return None
        packages.append((package, bodies[package]))
    return packages


def _ct_row_keyed_attributes(operation, ct, target, domain):
    """Row-keyed ``get_codelist_attributes`` under a dataset-version column.

    A registered date/full-id key selects every loaded matching body.  An
    unregistered, empty, or null key shares the workbook's explicit CT
    selection; with no explicit selection the engine's empty fallback is
    the empty list.  Registered keys never fall back, even when their
    conditioned result is empty.
    """
    if ct is None or set(operation) - {"operator", "id", "name", "ct_attribute", "version"}:
        return None
    key_name = operation.get("version")
    attribute = operation.get("ct_attribute")
    if (not isinstance(key_name, str) or key_name.startswith("$")
            or attribute not in ("Term Signification", "Term CCODE", "Codelist Code")
            or operation.get("ct_conditions") is not None):
        return None
    # A syntactic fixed date or package id is a static-version operation,
    # not the dynamic row-keyed form.
    lowered = key_name.lower()
    if re.fullmatch(r"\d{4}-\d{2}-\d{2}", lowered) or _CT_PACKAGE_ID.fullmatch(lowered):
        return None
    conditions = _ct_conditions(operation)
    if conditions is None:
        return None
    selection, bodies = ct
    key_column = _expand(key_name, domain)
    if target.column_names.count(key_column) != 1:
        return None
    field = target.schema.field(target.schema.get_field_index(key_column))
    if type_class(field.type) != TEXT:
        return None
    keys = target[key_column].to_pylist()
    cache = {}
    fallback_needed = any(
        key is None or not any(_ct_matches_version(package, key) for package in bodies)
        for key in keys if isinstance(key, str) or key is None
    )
    if any(key is not None and not isinstance(key, str) for key in keys):
        return None
    fallback = []
    if fallback_needed and selection:
        selected = _ct_packages_for_names(selection, bodies)
        if selected is None:
            return None
        fallback = _ct_attribute_values(selected, attribute, conditions)
    values = []
    for key in keys:
        if key is not None and key in cache:
            resolved = cache[key]
        else:
            matches = [package for package in bodies if key is not None and _ct_matches_version(package, key)]
            if matches:
                resolved = _ct_attribute_values(
                    [(package, bodies[package]) for package in matches], attribute, conditions)
            else:
                resolved = fallback
            if key is not None:
                cache[key] = resolved
        values.append(list(resolved))
    return {"kind": "row_lists", "values": values}


def _evaluate_ct_attributes(operation, ct):
    """One static ``get_codelist_attributes`` result, or None when unsupported.

    Only the workbook-selected form is independently supported here: no
    row-keyed or fixed version, no explicit package list, the
    ``Term Signification`` attribute, and ``Codelist Code`` conditions.
    The engine flattens the terms of every matching codelist in package
    then document order, first occurrence deduplicated — an empty
    selection of codelists is an empty list, never an abstention, and
    a repeated or explicit-null condition selects nothing.  A selected
    package with no loaded body is an engine reference error, so the
    evaluation abstains.
    """
    if ct is None:
        return None
    selection, bodies = ct
    if set(operation) - {"operator", "id", "name", "ct_attribute", "ct_conditions"}:
        return None
    if operation.get("ct_attribute") not in ("Term Signification", "Term CCODE", "Codelist Code"):
        return None
    conditions = _ct_conditions(operation)
    if conditions is None:
        return None
    if selection:
        packages = _ct_packages_for_names(selection, bodies)
        if packages is None:
            return None
    elif bodies:
        packages = list(bodies.items())
    else:
        return None
    return {"kind": "list", "values": _ct_attribute_values(
        packages, operation["ct_attribute"], conditions)}


def _ct_package_catalog(references):
    """The declared CT package-id catalog, or None when absent/malformed."""
    root = Path(__file__).resolve().parent.parent
    found = []
    for reference in references or []:
        if not isinstance(reference, dict) or reference.get("id") != "ct-package-id-catalog":
            continue
        files = reference.get("files")
        if not isinstance(files, list) or len(files) != 1 or not isinstance(files[0], str):
            return None
        resolved = next((candidate for candidate in (Path(files[0]), root / files[0]) if candidate.is_file()), None)
        if resolved is None:
            return None
        try:
            document = json.loads(resolved.read_text(encoding="utf-8-sig"))
        except (OSError, ValueError):
            return None
        ids = document.get("package_ids") if isinstance(document, dict) else None
        if (not isinstance(ids, list) or not ids
                or not all(isinstance(package, str) and _ct_package_id_valid(package.lower())
                           for package in ids)):
            return None
        found.append([package.lower() for package in ids])
    return found[0] if len(found) == 1 else None


def _ig_product(ig):
    """The IG product token from its canonical self link."""
    if not isinstance(ig, dict):
        return None
    href = (ig.get("_links") or {}).get("self", {}).get("href")
    if not isinstance(href, str):
        return None
    parts = href.rstrip("/").split("/")
    try:
        index = parts.index("mdr")
    except ValueError:
        return None
    return parts[index + 1] if index + 1 < len(parts) else None


# ---------------------------------------------------------------------------
# Operations
# ---------------------------------------------------------------------------

def _ordinal_number(item):
    try:
        return int(item.get("ordinal") or 0)
    except (TypeError, ValueError):
        return 0


def _ig_variables_in_domain_order(ig):
    """IG variables in the engine's class/domain/variable ordinal traversal."""
    if not isinstance(ig, dict):
        return []
    records = []
    classes = sorted(
        [cls for cls in ig.get("classes") or [] if isinstance(cls, dict)],
        key=_ordinal_number,
    )
    for cls in classes:
        datasets = sorted(
            [dataset for dataset in cls.get("datasets") or [] if isinstance(dataset, dict)],
            key=_ordinal_number,
        )
        for dataset in datasets:
            records.extend(_ordered_variables(dataset.get("datasetVariables") or []))
    return records


def _source_file(operation, target_file, metadata):
    domain = operation.get("domain")
    if domain is None:
        return target_file
    matches = [name for name, item in metadata.items() if item.get("domain") == domain]
    if len(matches) != 1:
        return None
    return matches[0]


def _columns(table, names):
    """Columns as Python lists when every name resolves to exactly one column."""
    if any(not isinstance(name, str) or table.column_names.count(name) != 1 for name in names):
        return None
    return {name: table[name].to_pylist() for name in dict.fromkeys(names)}


def _filter_mask(columns, rows, filter_spec, *, prefix_match):
    """Row indexes passing an ANDed byte-exact filter; nulls never match."""
    selected = []
    for index in range(rows):
        matched = True
        for key, wanted in filter_spec.items():
            cell = columns[key][index]
            if not isinstance(cell, str):
                matched = False
                break
            if prefix_match and wanted.endswith("&") and wanted[:-1]:
                if not cell.startswith(wanted[:-1]):
                    matched = False
                    break
            elif cell != wanted:
                matched = False
                break
        if matched:
            selected.append(index)
    return selected


def _filter_spec(operation, domain, *, allow_empty):
    raw = operation.get("filter") or {}
    if not isinstance(raw, dict):
        return None
    if any(not isinstance(key, str) or not isinstance(value, str)
           or (not value and not allow_empty) or value.endswith("%")
           for key, value in raw.items()):
        return None
    return {_expand(key, domain): value for key, value in raw.items()}


def _date_prefix(text):
    """The complete YYYY-MM-DD prefix a min/max_date scan competes with."""
    if not isinstance(text, str):
        return None
    head = re.split("[T ]", text, maxsplit=1)[0]
    if len(head) != 10 or head[4] != "-" or head[7] != "-":
        return None
    try:
        year, month, day = int(head[0:4]), int(head[5:7]), int(head[8:10])
        if not year:
            return None
        date(year, month, day)
    except ValueError:
        return None
    return head


def _key_tuples(columns, key_names, rows):
    keys = []
    for index in range(rows):
        key = tuple(columns[name][index] for name in key_names)
        if any(isinstance(part, bool) or (part is not None and type(part) not in (str, int))
               for part in key):
            return None
        keys.append(key)
    return keys


def project_numeric_distinct(binding, key_tuples):
    """Per-row member lists of a grouped numeric distinct for key tuples.

    The engine's numeric-membership projection never joins a key tuple
    carrying a null part, and a tuple the source never observed reads as
    the empty set — both project an empty member list.
    """
    values = []
    for key in key_tuples:
        if key is None or any(part is None for part in key):
            values.append([])
        else:
            values.append(list(binding["groups"].get(key, [])))
    return values


def _evaluate_grouped_text_distinct(operation, source, target, domain):
    """Per-key sorted text `distinct` values, aligned to target row keys.

    Every observed source key tuple materializes a group, including
    filtered-out and null-valued rows; members are the sorted non-null
    text values of filter-matching rows.  Key columns adopt the engine's
    text/integer key shape, and target rows absent from the source read
    the empty set.
    """
    key_names = [_expand(name, domain) for name in operation.get("group") or []]
    if not key_names or len(set(key_names)) != len(key_names):
        return None
    value_name = operation.get("name")
    if not isinstance(value_name, str) or value_name.startswith("$"):
        return None
    value_column_name = _expand(value_name, domain)
    filter_spec = _filter_spec(operation, domain, allow_empty=True)
    if filter_spec is None:
        return None
    names = list(key_names) + list(filter_spec) + [value_column_name]
    columns = _columns(source, names)
    target_columns = _columns(target, key_names)
    if columns is None or target_columns is None:
        return None
    schema_types = {}
    for name in dict.fromkeys(names):
        index = source.column_names.index(name)
        schema_types[name] = type_class(source.schema.field(index).type)
    if schema_types[value_column_name] != TEXT:
        return None
    if any(schema_types[name] not in (TEXT, INT) for name in key_names):
        return None
    source_keys = _key_tuples(columns, key_names, source.num_rows)
    target_keys = _key_tuples(target_columns, key_names, target.num_rows)
    if source_keys is None or target_keys is None:
        return None
    selected = set(_filter_mask(columns, source.num_rows, filter_spec, prefix_match=False))
    groups = {}
    for index in range(source.num_rows):
        key = source_keys[index]
        members = groups.setdefault(key, [])
        if index not in selected:
            continue
        cell = columns[value_column_name][index]
        if cell is None or not isinstance(cell, str):
            continue
        if cell not in members:
            members.append(cell)
    return {
        "kind": "grouped", "key_names": key_names,
        "groups": {key: sorted(members) for key, members in groups.items()},
        "missing": [], "keys": target_keys, "legacy_null": False,
    }


def _evaluate_grouped_numeric_distinct(operation, source, domain):
    """Source-side scan of a grouped numeric `distinct`.

    Members collect in first-occurrence order per composite group key
    over filter-matching rows; null and NaN values drop out while every
    observed key tuple — including null-keyed and filter-excluded ones —
    materializes a group.  Python's exact int/float equality mirrors the
    engine's NumericKey normalization for membership purposes.  The
    value column must be numeric: text distinct is a different engine
    surface this evaluation does not mirror, and non-text/non-numeric or
    non-text/non-integer key columns are engine errors — all abstain.
    """
    key_names = [_expand(name, domain) for name in operation.get("group") or []]
    if not key_names or len(set(key_names)) != len(key_names):
        return None
    value_name = operation.get("name")
    if not isinstance(value_name, str) or value_name.startswith("$"):
        return None
    value_column_name = _expand(value_name, domain)
    filter_spec = _filter_spec(operation, domain, allow_empty=True)
    if filter_spec is None:
        return None
    names = list(key_names) + list(filter_spec) + [value_column_name]
    columns = _columns(source, names)
    if columns is None:
        return None
    import pyarrow as pa
    from published_rowspace import type_class
    schema_types = {}
    for name in dict.fromkeys(names):
        index = source.column_names.index(name)
        schema_types[name] = type_class(source.schema.field(index).type)
    if schema_types[value_column_name] not in (INT, FLOAT):
        return None
    if any(schema_types[name] not in (TEXT, INT) for name in key_names):
        return None
    source_keys = _key_tuples(columns, key_names, source.num_rows)
    if source_keys is None:
        return None
    selected = _filter_mask(columns, source.num_rows, filter_spec, prefix_match=False)
    groups = {}
    for index in range(source.num_rows):
        key = source_keys[index]
        members = groups.setdefault(key, [])
        if index not in selected:
            continue
        cell = columns[value_column_name][index]
        if cell is None or cell != cell or isinstance(cell, bool):
            continue
        if not isinstance(cell, (int, float)):
            return None
        if cell not in members:
            members.append(cell)
    return {
        "kind": "grouped_numeric_distinct",
        "key_names": list(operation.get("group") or []),
        "expanded_keys": key_names,
        "key_types": [schema_types[name] for name in key_names],
        "groups": groups,
        "op_domain": operation.get("domain"),
        "keys": None,
    }


def _evaluate_grouped(operation, kind, source, source_file, target_file, target, domain):
    """Per-key grouped record_count/max/min_date/max_date over text or integer keys."""
    key_names = [_expand(name, domain) for name in operation.get("group") or []]
    if not key_names or len(set(key_names)) != len(key_names):
        return None
    filter_spec = _filter_spec(operation, domain, allow_empty=(kind != "record_count"))
    if filter_spec is None:
        return None
    value_name = operation.get("name")
    names = list(key_names) + list(filter_spec)
    if kind in ("max_date", "min_date", "max"):
        if not isinstance(value_name, str) or value_name.startswith("$"):
            return None
        names.append(_expand(value_name, domain))
    columns = _columns(source, names)
    target_columns = _columns(target, key_names)
    if columns is None or target_columns is None:
        return None
    source_keys = _key_tuples(columns, key_names, source.num_rows)
    target_keys = _key_tuples(target_columns, key_names, target.num_rows)
    if source_keys is None or target_keys is None:
        return None
    selected = _filter_mask(columns, source.num_rows, filter_spec, prefix_match=(kind == "record_count"))
    legacy_null = len(key_names) == 1 and source_file != target_file and kind == "record_count"
    groups = {}
    for index in selected:
        key = source_keys[index]
        if legacy_null and any(part is None for part in key):
            continue
        if kind == "record_count":
            groups[key] = groups.get(key, 0) + 1
            continue
        cell = columns[_expand(value_name, domain)][index]
        if kind == "max":
            candidate = cell if isinstance(cell, str) else None
            if cell is not None and not isinstance(cell, str):
                return None  # numeric grouped max is not yet needed
        else:
            candidate = _date_prefix(cell)
        if candidate is None:
            continue
        current = groups.get(key)
        if current is None or (candidate > current) == (kind in ("max_date", "max")):
            groups[key] = candidate
    missing = 0 if kind == "record_count" else (None if kind == "max" else "")
    return {
        "kind": "grouped", "key_names": key_names, "groups": groups,
        "missing": missing, "keys": target_keys, "legacy_null": legacy_null,
    }


def _evaluate_operation(operation, bound, target_file, tables, metadata, ig=None, ct=None, model=None, references=None, row_scan=False):
    """One data-only operation result, or None when not independently supported."""
    if not isinstance(operation, dict):
        return None
    kind = operation.get("operator")
    if not isinstance(operation.get("id"), str):
        return None
    target = tables[target_file]
    target_domain = metadata[target_file].get("domain")

    if kind == "valid_codelist_dates":
        # Deduped publication dates of catalog packages in the selected
        # families, byte-sorted in canonical YYYY-MM-DD form.
        if set(operation) - {"operator", "id", "ct_package_types"}:
            return None
        catalog = _ct_package_catalog(references)
        if catalog is None:
            return None
        package_types = operation.get("ct_package_types")
        if package_types is None:
            product = _ig_product(ig)
            if not isinstance(product, str):
                return None
            lowered = product.lower()
            families = [{"sdtmig": "sdtm", "sendig": "send", "cdashig": "cdash", "adamig": "adam"}.get(
                lowered, lowered)]
        elif (isinstance(package_types, list)
              and all(isinstance(family, str) for family in package_types)):
            families = [family.lower() for family in package_types]
        else:
            return None
        dates = []
        seen = set()
        for package in catalog:
            family, separator, date = package.rpartition("ct-")
            if not separator or family not in families or date in seen:
                continue
            seen.add(date)
            dates.append(date)
        return {"kind": "list", "values": sorted(dates)}

    if kind == "get_codelist_attributes":
        dynamic = _ct_row_keyed_attributes(operation, ct, target, target_domain)
        if dynamic is not None:
            return dynamic
        return _evaluate_ct_attributes(operation, ct)

    if kind == "label_referenced_variable_metadata":
        # Each row's exact label cell selects every IG variable carrying
        # that label, traversed in class/domain/variable ordinal order;
        # `role` omits variables without one, `name` never does.  There is
        # no fallback: unmatched and null keys are empty row lists.
        if (set(operation) - {"operator", "id", "name", "attribute_name"}
                or not isinstance(operation.get("name"), str)
                or operation.get("attribute_name", "role") not in ("role", "name")
                or ig is None):
            return None
        attribute = operation.get("attribute_name", "role")
        key_column = _expand(operation["name"], target_domain)
        if target.column_names.count(key_column) != 1:
            return None
        field = target.schema.field(target.schema.get_field_index(key_column))
        if type_class(field.type) != TEXT:
            return None
        variables = _ig_variables_in_domain_order(ig)
        values = []
        for key in target[key_column].to_pylist():
            selected = []
            if key is not None:
                for variable in variables:
                    if variable.get("label") != key:
                        continue
                    value = variable.get("name") if attribute == "name" else variable.get("role")
                    if value is not None:
                        selected.append(value)
            values.append(selected)
        return {"kind": "row_lists", "values": values}

    if kind == "get_parent_model_column_order":
        # Parent resolution deliberately ignores the supplemental child's
        # declared class: the parent IG/model record supplies its own class.
        if (set(operation) != {"operator", "id"} or ig is None or model is None):
            return None
        attributes = metadata[target_file].get("derived_attributes") or {}
        parent = (attributes.get("parent_domain") or {}).get("value")
        if not isinstance(parent, str) or not parent:
            return None
        values = _model_column_order(ig, model, parent, None)
        if values is None:
            return None
        return {"kind": "list", "values": values}

    if kind == "extract_metadata":
        # `dataset_name` is the uppercase stem of the target file name —
        # constant across rows, like every metadata scalar.
        if (set(operation) != {"operator", "id", "name"}
                or operation.get("name") != "dataset_name"):
            return None
        return {"kind": "scalar", "value": Path(target_file).stem.upper()}
    if set(operation) - {
        "operator", "id", "name", "domain", "group", "filter", "subtract", "case_sensitive",
        "key_name", "key_value", "external_dictionary_type",
    }:
        return None

    if kind == "get_column_order_from_dataset":
        # Declared schema order, ASCII-uppercased; even an empty typed table has one.
        if any(operation.get(key) for key in ("name", "domain", "filter", "group")):
            return None
        return {"kind": "list", "values": [_ascii_upper(name) for name in target.column_names]}

    if kind == "get_model_filtered_variables":
        if (operation.get("key_name") != "role" or not isinstance(operation.get("key_value"), str)
                or any(operation.get(key) for key in ("name", "domain", "filter", "group"))
                or ig is None or model is None or not isinstance(metadata[target_file].get("domain"), str)):
            return None
        ig_domains, model_domains, model_classes, domain_upper, class_name = _library_lookup_parts(
            ig, model, metadata[target_file].get("domain"), metadata[target_file].get("class"))
        candidates = _model_candidates(model_domains, model_classes, domain_upper, class_name)
        wanted = operation["key_value"]
        return {"kind": "list", "values": _collect_library_names(
            candidates, domain_upper, lambda variable, _: variable.get("role") == wanted)}

    if kind in ("expected_variables", "required_variables"):
        if (any(operation.get(key) for key in ("name", "domain", "filter", "group"))
                or ig is None or model is None or not isinstance(metadata[target_file].get("domain"), str)):
            return None
        return {"kind": "list", "values": _core_selected_variables(
            ig, model, metadata[target_file]["domain"], metadata[target_file].get("class"),
            expected=kind == "expected_variables")}

    if kind == "get_column_order_from_library":
        if (any(operation.get(key) for key in ("name", "domain", "filter", "group"))
                or ig is None or model is None or not isinstance(metadata[target_file].get("domain"), str)):
            return None
        return {"kind": "list", "values": _library_column_order(
            ig, model, metadata[target_file]["domain"], metadata[target_file].get("class"))}

    if kind == "get_model_column_order":
        # The target dataset's model column order — a constant list per
        # dataset.  Only the plain shape is adopted: a `domain` override or
        # filter/group keys have no documented meaning here.
        if any(operation.get(key) for key in ("name", "domain", "filter", "group")) \
                or ig is None or model is None:
            return None
        attributes = metadata[target_file].get("derived_attributes") or {}
        derived = lambda key: (attributes.get(key) or {}).get("value")
        values = _model_column_order(
            ig, model, metadata[target_file].get("domain"), metadata[target_file].get("class"),
            kind=derived("dataset_kind"), parent=derived("parent_domain"))
        if values is None:
            return None
        return {"kind": "list", "values": values}

    if kind == "domain_is_custom":
        # True exactly when the target domain is absent from the pinned IG.
        if operation.get("name") or operation.get("domain") or operation.get("filter") \
                or operation.get("group") or ig is None:
            return None
        domain = metadata[target_file].get("domain")
        if not isinstance(domain, str):
            return None
        names = {
            entry.get("name", "").upper()
            for cls in ig.get("classes") or []
            for entry in cls.get("datasets") or []
        }
        return {"kind": "scalar", "value": domain.upper() not in names}

    if kind == "max" and isinstance(operation.get("name"), str) and operation["name"].startswith("$"):
        source = bound.get(operation["name"])
        if source is None or operation.get("group") or operation.get("filter"):
            return None
        if source["kind"] == "scalar":
            values = [source["value"]]
        elif source["kind"] in ("set", "list"):
            values = list(source["values"])
        elif source["kind"] == "grouped":
            values = list(source["groups"].values())
        else:
            return None
        numeric = [value for value in values if isinstance(value, (int, float)) and not isinstance(value, bool)]
        if len(numeric) != len(values):
            return None
        return {"kind": "scalar", "value": max(numeric) if numeric else None}

    if kind == "domain_label":
        # The target domain's label as the IG declares it — a constant
        # scalar per target row; a domain the IG does not name is custom
        # and its label is null.
        if operation.get("name") or operation.get("domain") or operation.get("filter") \
                or operation.get("group") or ig is None:
            return None
        domain = metadata[target_file].get("domain")
        if not isinstance(domain, str):
            return None
        label = None
        for cls in ig.get("classes") or []:
            for entry in cls.get("datasets") or []:
                if entry.get("name", "").upper() == domain.upper():
                    label = entry.get("label")
                    break
            else:
                continue
            break
        return {"kind": "scalar", "value": label}

    if kind in ("minus", "intersect"):
        def operand(value):
            if isinstance(value, list) and all(isinstance(item, str) for item in value):
                return list(value)
            if isinstance(value, str) and value.startswith("$") and value in bound:
                if bound[value]["kind"] in ("set", "list"):
                    return list(bound[value]["values"])
            return None

        left = operand(operation.get("name"))
        right = operand(operation.get("subtract"))
        if left is None or right is None or operation.get("group") or operation.get("filter"):
            return None
        if row_scan and target.num_rows == 0:
            return {"kind": "list", "values": []}
        if operation.get("case_sensitive") is False:
            right_folded = [item.upper() for item in right]
            if kind == "minus":
                result, seen = [], set()
                for item in left:
                    folded = item.upper()
                    if folded not in right_folded and folded not in seen:
                        seen.add(folded)
                        result.append(folded)
            else:
                remaining, result = [], []
                for folded in right_folded:
                    if folded not in remaining:
                        remaining.append(folded)
                for item in left:
                    folded = item.upper()
                    if folded in remaining:
                        remaining.remove(folded)
                        result.append(folded)
            return {"kind": "list", "values": result}
        if kind == "minus":
            removed, result, seen = set(right), [], set()
            for item in left:
                if item not in removed and item not in seen:
                    seen.add(item)
                    result.append(item)
            return {"kind": "list", "values": result}
        remaining, result = [], []
        for item in right:
            if item not in remaining:
                remaining.append(item)
        for item in left:
            if item in remaining:
                remaining.remove(item)
                result.append(item)
        return {"kind": "list", "values": result}

    if kind == "dy":
        if (set(operation) != {"operator", "id", "name"}
                or not isinstance(operation.get("name"), str) or not operation["name"]):
            return None
        target_domain = metadata[target_file].get("domain")
        return {"kind": "dy", "target": _expand(operation["name"], target_domain)}

    if kind == "referenced_domain_variable_names":
        # The row-keyed variable-name list of each target row's RDOMAIN
        # cell: the first inventory entry in submission order whose
        # declared domain matches the cell ASCII case-insensitively
        # supplies its schema's field names uppercased, deduplicated in
        # declared order, minus the internal fields.  A null or empty
        # cell and an unmatched domain resolve the empty list; a target
        # with a present non-text or ambiguous RDOMAIN column is an
        # engine input/type failure, so the evaluation abstains.
        if (set(operation) != {"operator", "id", "name", "domain"}
                or operation.get("name") != "RDOMAIN"
                or not isinstance(operation.get("domain"), str)):
            return None
        rdomain_count = target.column_names.count("RDOMAIN")
        if rdomain_count == 0:
            # A missing scan input is not an empty row-keyed list: every row
            # is explicitly indeterminate, so consumers propagate row skips.
            return {"kind": "row_lists", "values": [None] * target.num_rows}
        if rdomain_count != 1:
            return None
        field = target.schema.field(target.schema.get_field_index("RDOMAIN"))
        if type_class(field.type) != TEXT:
            return None
        cells = target["RDOMAIN"].to_pylist()
        internal = ("id", "source_filename", "source_row_number", "source_ds")
        inventory = []
        for file in tables:
            domain = metadata[file].get("domain")
            if not isinstance(domain, str):
                continue
            fields = []
            seen = set()
            for column in tables[file].column_names:
                if column.startswith("__") or column.lower() in internal:
                    continue
                upper = column.upper()
                if upper not in seen:
                    seen.add(upper)
                    fields.append(upper)
            inventory.append((domain, fields))
        values = []
        for cell in cells:
            resolved = []
            if cell:
                upper = cell.upper()
                for domain, fields in inventory:
                    if domain.upper() == upper:
                        resolved = fields
                        break
            values.append(resolved)
        return {"kind": "row_lists", "values": values}

    if kind == "get_define_external_dictionary_version":
        family = operation.get("external_dictionary_type")
        if family not in ("loinc", "meddra") or operation.get("name"):
            return None
        value = _define_external_version(references, "LOINC" if family == "loinc" else "MedDRA")
        return None if value is None else {"kind": "scalar", "value": value}

    if kind == "get_external_dictionary_version":
        if operation.get("external_dictionary_type") != "loinc" or operation.get("name"):
            return None
        _csv_path, value = _loinc_reference(references)
        return None if value is None else {"kind": "scalar", "value": value}

    reference = next((item for item in references or ()
                      if item.get("kind") == "reference_table"
                      and item.get("id") == operation.get("domain")), None)
    if reference is not None:
        source_file, domain = None, None
        try:
            source = load_reference_table(Path(reference["files"][0]))
        except (OSError, ValueError, KeyError, IndexError, TypeError):
            return None
    else:
        source_file = _source_file(operation, target_file, metadata)
        if source_file is None or source_file not in tables:
            return None
        source = tables[source_file]
        domain = metadata[source_file].get("domain")

    if kind == "distinct":
        if operation.get("group"):
            name = operation.get("name")
            if not isinstance(name, str) or name.startswith("$"):
                return None
            column = _expand(name, domain)
            if source.column_names.count(column) != 1:
                return None
            field = source.schema.field(source.schema.get_field_index(column))
            if type_class(field.type) == TEXT:
                return _evaluate_grouped_text_distinct(operation, source, target, domain)
            return _evaluate_grouped_numeric_distinct(operation, source, domain)
        name = operation.get("name")
        if not isinstance(name, str):
            return None
        column = _expand(name, domain)
        filter_spec = _filter_spec(operation, domain, allow_empty=True)
        if filter_spec is None:
            return None
        columns = _columns(source, [column, *filter_spec])
        if columns is None:
            return None
        selected = _filter_mask(columns, source.num_rows, filter_spec, prefix_match=False)
        members = set()
        for index in selected:
            cell = columns[column][index]
            if cell is None or cell != cell or isinstance(cell, bool):  # nulls and NaN drop out
                continue
            if not isinstance(cell, (str, int, float)):
                return None
            members.add(cell)
        if any(isinstance(cell, float) for cell in members) and any(
                isinstance(cell, str) for cell in members):
            return None  # a column never mixes text and numeric cells in practice
        try:
            values = sorted(members)
        except TypeError:
            return None
        return {"kind": "set", "values": values}

    if kind == "record_count":
        if operation.get("group"):
            return _evaluate_grouped(operation, kind, source, source_file, target_file, target, domain)
        filter_spec = _filter_spec(operation, domain, allow_empty=False)
        if filter_spec is None:
            return None
        columns = _columns(source, list(filter_spec))
        if columns is None:
            return None
        return {"kind": "scalar", "value": len(_filter_mask(
            columns, source.num_rows, filter_spec, prefix_match=True))}

    if kind in ("min_date", "max_date", "max"):
        name = operation.get("name")
        if not isinstance(name, str) or name.startswith("$"):
            return None
        if operation.get("group"):
            return _evaluate_grouped(operation, kind, source, source_file, target_file, target, domain)
        column = _expand(name, domain)
        filter_spec = _filter_spec(operation, domain, allow_empty=True)
        if filter_spec is None:
            return None
        columns = _columns(source, [column, *filter_spec])
        if columns is None:
            return None
        selected = _filter_mask(columns, source.num_rows, filter_spec, prefix_match=False)
        best = None
        for index in selected:
            cell = columns[column][index]
            if kind == "max":
                if cell is not None and not isinstance(cell, str):
                    return None  # numeric scalar max is not yet needed
                candidate = cell
            else:
                candidate = _date_prefix(cell)
            if candidate is None:
                continue
            if best is None or (candidate > best) == (kind in ("max_date", "max")):
                best = candidate
        if kind == "max":
            return {"kind": "scalar", "value": best}
        return {"kind": "scalar", "value": best if best is not None else ""}
    return None



def _version_parts(text):
    parts = str(text).split(".")
    if not parts or any(not part or not part.isdigit() for part in parts):
        return None
    return parts


def _compare_versions(left, right):
    lparts, rparts = _version_parts(left), _version_parts(right)
    if lparts is None or rparts is None:
        return (str(left) > str(right)) - (str(left) < str(right))
    for left_part, right_part in zip(lparts, rparts):
        lnum, rnum = left_part.lstrip("0") or "0", right_part.lstrip("0") or "0"
        outcome = ((len(lnum), lnum) > (len(rnum), rnum)) - ((len(lnum), lnum) < (len(rnum), rnum))
        if outcome:
            return outcome
    return (len(lparts) > len(rparts)) - (len(lparts) < len(rparts))


def _version_lte(left, right):
    return _compare_versions(left, right) <= 0


def _define_external_version(references, family):
    paths = [path for ref in references or [] if ref.get("id") == "define" for path in ref.get("files", [])]
    if len(paths) != 1:
        return None
    try:
        root = ElementTree.parse(paths[0]).getroot()
    except (OSError, ElementTree.ParseError):
        return None
    versions = [node for node in root.iter() if node.tag.rsplit("}", 1)[-1] == "MetaDataVersion"]
    if len(versions) != 1:
        return None
    wanted = str(family).lower()
    for codelist in versions[0]:
        if codelist.tag.rsplit("}", 1)[-1] != "CodeList":
            continue
        for external in codelist:
            if external.tag.rsplit("}", 1)[-1] != "ExternalCodeList":
                continue
            dictionary = external.get("Dictionary")
            if not isinstance(dictionary, str) or dictionary.lower() != wanted:
                continue
            # The first recognized declaration wins even when its Version is empty.
            version = external.get("Version")
            return version if version else None
    return None


def _loinc_reference(references):
    def normalized(path):
        return str(path).replace("\\", "/")

    def is_csv(path):
        value = normalized(path)
        return (value == "Loinc.csv" or value == "LoincTable/Loinc.csv"
                or value.endswith("/LoincTable/Loinc.csv") or Path(value).name == "Loinc.csv")

    def report_version(path):
        name = Path(normalized(path)).name
        if not (name.startswith("Loinc_") and name.endswith("_DifferenceReport.pdf")):
            return None
        match = re.search(r"\d+(?:\.\d+)+", name)
        return match.group(0) if match else None

    for ref in references or []:
        if not str(ref.get("id", "")).lower().startswith("loinc"):
            continue
        files = ref.get("files") or []
        csv_paths = [path for path in files if is_csv(path)]
        if len(csv_paths) != 1:
            continue
        report_versions = {version for path in files
                           if (version := report_version(path)) is not None}
        version = next(iter(report_versions)) if len(report_versions) == 1 else None
        explicit = None
        match = re.fullmatch(r"loinc-(.+)", str(ref.get("id", "")), re.IGNORECASE)
        if match:
            explicit = match.group(1)
        if version is not None and explicit is not None and version != explicit:
            version = None
        elif version is None:
            version = explicit
        path = Path(csv_paths[0])
        if not path.is_file():
            path = Path(__file__).resolve().parent.parent / csv_paths[0]
        return path, version
    return None, None


def _loinc_rows(path):
    rows = {}
    required = ("LOINC_NUM", "COMPONENT", "STATUS", "VersionLastChanged")
    try:
        with path.open(newline="", encoding="utf-8-sig") as handle:
            reader = csv.DictReader(handle)
            if reader.fieldnames is None or any(name not in reader.fieldnames for name in required):
                return None
            for row in reader:
                if any(row.get(name) is None for name in required):
                    return None
                code = row.get("LOINC_NUM") or None
                if code is not None:
                    rows.setdefault(code, []).append({
                        "status": row.get("STATUS") or None,
                        "version": row.get("VersionLastChanged") or None,
                    })
    except (OSError, csv.Error, UnicodeError):
        return None
    return rows


def _dictionary_reference(references, family):
    """The file list of the supplied dictionary reference for one family."""
    prefix = family.lower() + "-"
    for reference in references or []:
        if not isinstance(reference, dict):
            continue
        if not str(reference.get("id", "")).lower().startswith(prefix):
            continue
        files = reference.get("files") or []
        if files and all(isinstance(path, str) for path in files):
            return tuple(files)
    return None


def _existing_file(path):
    candidate = Path(path)
    if candidate.is_file():
        return candidate
    fallback = Path(__file__).resolve().parent.parent / path
    return fallback if fallback.is_file() else None


def _split_dictionary_terms(term):
    return [part.strip(" ") for part in re.split(r"[,;]", term)]


def _new_text_index():
    return {"exact": {}, "insensitive": {}}


def _index_insert(index, key, row):
    index["exact"].setdefault(key, []).append(row)
    index["insensitive"].setdefault(key.lower(), []).append(row)


def _index_rows(index, key, case_insensitive):
    if case_insensitive:
        return index["insensitive"].get(key.lower(), [])
    return index["exact"].get(key, [])


def _meddra_code_cell(cell):
    if isinstance(cell, str):
        return cell
    if type(cell) is int:
        return str(cell)
    if type(cell) is float and cell == cell and cell not in (float("inf"), float("-inf")) and cell.is_integer():
        return "0" if cell == 0 else f"{cell:.0f}"
    return None


@cache
def _parse_meddra_files(files_key):
    """MedDRA hierarchy rows and lookup indexes mirroring the engine reader."""
    paths = [_existing_file(path) for path in files_key]
    if any(path is None for path in paths):
        return None
    by_name = {path.name: path for path in paths}
    if "meddra_release.asc" not in by_name:
        return None
    rows = []
    code_index, term_index = _new_text_index(), _new_text_index()
    for term_type, filename in (
            ("LLT", "llt.asc"), ("PT", "pt.asc"), ("HLT", "hlt.asc"),
            ("HLGT", "hlgt.asc"), ("SOC", "soc.asc")):
        path = by_name.get(filename)
        if path is None:
            continue
        try:
            with path.open(newline="", encoding="utf-8-sig") as handle:
                for record in csv.reader(handle, delimiter="$"):
                    if not record or all(not field for field in record):
                        continue
                    if len(record) < 2:
                        return None
                    code = record[0] or None
                    term = record[1] if len(record) > 1 and record[1] != "" else None
                    row = {"code": code, "terms": [term] if term is not None else [],
                           "term_type": term_type, "levels": ()}
                    rows.append(row)
                    if code is not None:
                        _index_insert(code_index, code, row)
                    for term_value in row["terms"]:
                        for candidate in _split_dictionary_terms(term_value):
                            _index_insert(term_index, candidate, row)
        except (OSError, csv.Error, UnicodeError):
            return None
    return {"rows": rows, "code": code_index, "term": term_index, "level": _new_text_index()}


def _read_whodrug_multimap(path, key_index, value_index):
    result = {}
    required = max(key_index, value_index) + 1
    try:
        with path.open(newline="", encoding="utf-8-sig") as handle:
            for record in csv.reader(handle):
                if not record or all(not field for field in record):
                    continue
                if len(record) < required:
                    return None
                key, value = record[key_index].strip(), record[value_index].strip()
                if not key or not value:
                    continue
                result.setdefault(key, set()).add(value)
    except (OSError, csv.Error, UnicodeError):
        return None
    return result


@cache
def _parse_whodrug_files(files_key):
    """WHODrug C3 rows and lookup indexes mirroring the engine reader."""
    paths = [_existing_file(path) for path in files_key]
    if any(path is None for path in paths):
        return None
    by_name = {path.name: path for path in paths}
    if "Version.csv" not in by_name or "ATC.csv" not in by_name:
        return None
    entries = []
    try:
        with by_name["ATC.csv"].open(newline="", encoding="utf-8-sig") as handle:
            for record in csv.reader(handle):
                if not record or all(not field for field in record):
                    continue
                if len(record) < 3:
                    return None
                entries.append({
                    "code": record[0].strip() or None,
                    "level": record[1],
                    "text": record[2].strip() or None,
                })
    except (OSError, csv.Error, UnicodeError):
        return None
    links = names = None
    if "ThG.csv" in by_name:
        links = _read_whodrug_multimap(by_name["ThG.csv"], 1, 4)
        if links is None:
            return None
    if "MP.csv" in by_name:
        names = _read_whodrug_multimap(by_name["MP.csv"], 0, 8)
        if names is None:
            return None
    code_to_text = {}
    for entry in entries:
        if entry["code"] is not None and entry["text"] is not None:
            code_to_text.setdefault(entry["code"], entry["text"])
    rows, code_index, term_index, level_index = [], _new_text_index(), _new_text_index(), _new_text_index()
    for entry in entries:
        if entry["level"] != "4" or entry["code"] is None:
            continue
        code = entry["code"]
        levels = []
        for width in (1, 3, 4, 5):
            if len(code) < width:
                continue
            text = code_to_text.get(code[:width])
            if text is not None:
                levels.append(text)
        terms = []
        seen = set()
        if links is not None and names is not None:
            for drug_id in links.get(code, ()):
                for name in names.get(drug_id, ()):
                    if name not in seen:
                        seen.add(name)
                        terms.append(name)
        row = {"code": code, "terms": terms, "term_type": None, "levels": levels}
        rows.append(row)
        _index_insert(code_index, code, row)
        for term in terms:
            for candidate in _split_dictionary_terms(term):
                _index_insert(term_index, candidate, row)
        for level in levels:
            _index_insert(level_index, level, row)
    return {"rows": rows, "code": code_index, "term": term_index, "level": level_index,
            "has_term_files": links is not None and names is not None}


def _parsed_external_dictionary(references, family):
    files = _dictionary_reference(references, family)
    if files is None:
        return None
    if family == "meddra":
        return _parse_meddra_files(files)
    if family == "whodrug":
        return _parse_whodrug_files(files)
    return None


def _external_dictionary_match(dictionary, family, target, cell, case_insensitive, node):
    """One external-dictionary cell lookup, or None for an unsupported cell type."""
    if cell is None:
        return False
    if target == "code" and family == "meddra":
        cell = _meddra_code_cell(cell)
        if cell is None:
            return False  # non-finite and non-integral numerics simply never match
    elif not isinstance(cell, str):
        return None
    if family == "whodrug" and target in ("code", "term") and cell == "MULTIPLE":
        return True
    key = cell.lower() if case_insensitive else cell
    rows = _index_rows(dictionary[target], key, case_insensitive)
    attribute, filter_value = node.get("filter_attribute"), node.get("filter_value")
    if attribute is None:
        return bool(rows)
    if family == "meddra" and attribute == "term_type":
        return any(row["term_type"] == filter_value for row in rows)
    return None


def _rewrite_loinc_leaves(node, domain, rowspace, references):
    """Evaluate LOINC dictionary leaves into synthetic Boolean columns."""
    if isinstance(node, dict) and len(node) == 1 and next(iter(node)) in ("all", "any"):
        mode, children = next(iter(node.items()))
        if not isinstance(children, list):
            return None
        rewritten = [_rewrite_loinc_leaves(child, domain, rowspace, references) for child in children]
        if any(child is None for child in rewritten):
            return None
        additions = {}
        for child in rewritten:
            additions.update(child[1])
        return {mode: [child[0] for child in rewritten]}, additions
    if isinstance(node, dict) and len(node) == 1 and "not" in node:
        rewritten = _rewrite_loinc_leaves(node["not"], domain, rowspace, references)
        return None if rewritten is None else ({"not": rewritten[0]}, rewritten[1])
    dictionary_operators = {
        "is_valid_loinc_code_reference", "is_not_valid_loinc_code_reference",
        "is_not_valid_meddra_code_reference", "is_not_valid_meddra_term_reference",
        "is_not_valid_whodrug_code_reference", "is_not_valid_whodrug_level_reference",
        "is_not_valid_whodrug_term_reference",
    }
    if not isinstance(node, dict) or node.get("operator") not in dictionary_operators:
        return node, {}
    operator = node["operator"]
    family = next((part for part in ("meddra", "whodrug") if f"_{part}_" in operator), None)
    if family is not None:
        target = "level" if "_level_reference" in operator else "term" if "_term_reference" in operator else "code"
        name = node.get("name")
        if not isinstance(name, str):
            return None
        expanded = _expand(name, domain)
        if expanded not in rowspace.columns:
            return node, {}  # ordinary missing-column semantics
        dictionary = _parsed_external_dictionary(references, family)
        if dictionary is None:
            return None
        if family == "whodrug" and target == "term" and not dictionary.get("has_term_files"):
            return None
        attribute, filter_value = node.get("filter_attribute"), node.get("filter_value")
        if (attribute is None) != (filter_value is None):
            return None
        if attribute is not None and not (family == "meddra" and attribute == "term_type"):
            return None
        if target == "level" and node.get("case_insensitive"):
            return None
        synthetic = f"$__{family}_{id(node)}"
        values = []
        for cell in rowspace.columns[expanded].values:
            matched = _external_dictionary_match(
                dictionary, family, target, cell, bool(node.get("case_insensitive")), node)
            if matched is None:
                return None
            violation = not matched  # the published MedDRA/WHODrug leaves are negative lookups
            values.append(1 if violation else 0)
        return {"name": synthetic, "operator": "equal_to", "value": 1}, {synthetic: values}
    name = node.get("name")
    if not isinstance(name, str):
        return None
    expanded = _expand(name, domain)
    if expanded not in rowspace.columns:
        return node, {}  # ordinary missing-column semantics
    csv_path, _version = _loinc_reference(references)
    rows = _loinc_rows(csv_path) if csv_path else None
    if rows is None:
        return None
    attribute, filter_value = node.get("filter_attribute"), node.get("filter_value")
    if (attribute is None) != (filter_value is None) or attribute not in (None, "status", "version"):
        return None
    if isinstance(filter_value, str) and filter_value.startswith("$"):
        binding = rowspace.columns.get(filter_value)
        if binding is None or not binding.values:
            return None
        filter_value = binding.values[0]
    synthetic = f"$__loinc_{id(node)}"
    values = []
    for cell in rowspace.columns[expanded].values:
        matched = False
        if isinstance(cell, str) and cell:
            for row in rows.get(cell, []):
                if attribute is None:
                    matched = True
                elif attribute == "status":
                    matched = row["status"] == filter_value
                else:
                    matched = (row["version"] is not None and isinstance(filter_value, str)
                               and _version_lte(row["version"], filter_value))
                if matched:
                    break
        violation = matched if node["operator"] == "is_valid_loinc_code_reference" else not matched
        values.append(1 if violation else 0)
    return {"name": synthetic, "operator": "equal_to", "value": 1}, {synthetic: values}

def evaluate_operations(operations, target_file, tables, metadata, ig=None, ct=None, model=None, references=None, row_scan=False):
    """Bind every data-only operation for one target dataset.

    Returns the `{id: binding}` mapping, or `None` when any item uses a
    kind or shape this independent evaluation does not support.  Items
    are resolved in dependency order so a `minus`/`intersect` can read a
    `distinct` declared before or after it.  `ct` is the `(selection,
    bodies)` pair `_ct_context` derives from the workbook and the pinned
    references; without it a codelist-attribute read abstains.
    """
    if not operations:
        return {}
    pending = {}
    for operation in operations:
        if not isinstance(operation, dict) or not isinstance(operation.get("id"), str) \
                or operation["id"] in pending:
            return None
        pending[operation["id"]] = operation
    bound = {}
    while pending:
        progressed = False
        for op_id, operation in list(pending.items()):
            dependency_names = [operation.get("subtract")]
            # CT attribute reads accept `name` as a label and ignore it
            # entirely — including a `$`-spelled label — so it never binds
            # an operation dependency.  Other operations use `$name` as an
            # input result reference.
            if operation.get("operator") not in ("get_codelist_attributes", "valid_codelist_dates"):
                dependency_names.insert(0, operation.get("name"))
            dependencies = [
                value for value in dependency_names
                if isinstance(value, str) and value.startswith("$")
            ]
            if any(value in pending for value in dependencies):
                continue
            if any(value not in bound for value in dependencies):
                return None
            result = _evaluate_operation(operation, bound, target_file, tables, metadata, ig, ct, model, references, row_scan)
            if result is None:
                return None
            bound[op_id] = result
            del pending[op_id]
            progressed = True
        if not progressed:
            return None
    return bound


def operation_columns(bindings, num_rows):
    """`$id` operation results as virtual columns aligned to row indexes.

    Scalar and set/list bindings repeat one value on every row; grouped
    bindings look their row's key tuple up in the group index.  The
    columns are virtual — their type class is inferred from the values
    because operation results carry no static schema here.
    """
    columns = {}
    for op_id, binding in bindings.items():
        if binding["kind"] == "scalar":
            values = [binding["value"]] * num_rows
        elif binding["kind"] in ("set", "list"):
            values = [list(binding["values"]) for _ in range(num_rows)]
        elif binding["kind"] == "row_lists":
            if len(binding["values"]) != num_rows:
                return None
            values = binding["values"]
        elif binding["kind"] == "dy":
            return None
        elif binding["kind"] == "grouped_numeric_distinct":
            if binding.get("keys") is None:
                return None
            values = project_numeric_distinct(binding, binding["keys"])
        else:
            values = []
            for index in range(num_rows):
                key = binding["keys"][index]
                if binding.get("legacy_null") and any(part is None for part in key):
                    values.append(binding["missing"])
                else:
                    values.append(binding["groups"].get(key, binding["missing"]))
        columns[op_id] = Column(
            values, LIST if binding["kind"] == "row_lists" else infer_type(values)
        )
    return columns


# ---------------------------------------------------------------------------
# Date operands
# ---------------------------------------------------------------------------

_ISO_DATE = re.compile(r"(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?)?\Z")
_ISO_YEAR = re.compile(r"\d{4}\Z")
_ISO_YEAR_MONTH = re.compile(r"(\d{4})-(\d{2})\Z")


_DURATION_PATTERN = re.compile(
    r"\AP(?:"
    r"(?:(?:[0-9]+(?:[.,][0-9]*)?Y)?[,]?(?:[0-9]+(?:[.,][0-9]*)?M)?[,]?"
    r"(?:[0-9]+(?:[.,][0-9]*)?D)?[,]?(?:T(?:[0-9]+(?:[.,][0-9]*)?H)?[,]?"
    r"(?:[0-9]+(?:[.,][0-9]*)?M)?[,]?(?:[0-9]+(?:[.,][0-9]*)?S)?)?)?"
    r"|[0-9]+(?:[.,][0-9]*)?W)\Z"
)
_BROAD_DATE_PATTERN = re.compile(
    r"^("
    r"(?P<year>-?[0-9]{4}|-)(-{1,2}(?P<month>1[0-2]|0[1-9]|-))?"
    r"(-{1,2}(?P<day>3[01]|0[1-9]|[12][0-9]|-))?"
    r"(T(?P<hour>2[0-3]|[01][0-9]|-)(:((?P<minute>[0-5][0-9]|-))"
    r"(:((?P<second>[0-5][0-9]|-))?(\.(?P<microsecond>[0-9]+))?)?)?"
    r"(?P<timezone>Z|[+-](2[0-3]|[01][0-9]):[0-5][0-9])?)?"
    r"(\/"
    r"(?P<interval_year>-?[0-9]{4}|-)(-{1,2}(?P<interval_month>1[0-2]|0[1-9]|-))?"
    r"(-{1,2}(?P<interval_day>3[01]|0[1-9]|[12][0-9]|-))?"
    r"(T(?P<interval_hour>2[0-3]|[01][0-9]|-)(:((?P<interval_minute>[0-5][0-9]|-))"
    r"(:((?P<interval_second>[0-5][0-9]|-))?(\.(?P<interval_microsecond>[0-9]+))?)?)?"
    r"(?P<interval_timezone>Z|[+-](2[0-3]|[01][0-9]):[0-5][0-9])?)?"
    r")?"
    r"|"
    r"-{4,8}T(?P<timeonly_hour>2[0-3]|[01][0-9]|-)(:((?P<timeonly_minute>[0-5][0-9]|-))"
    r"(:((?P<timeonly_second>[0-5][0-9]|-))?(\.(?P<timeonly_microsecond>[0-9]+))?)?)?"
    r"(?P<timeonly_timezone>Z|[+-](2[0-3]|[01][0-9]):[0-5][0-9])?"
    r")$"
)

_INTERVAL_DATE_PATTERN = re.compile(
    r"\A(?P<year>-?[0-9]{4})"
    r"(?:--|-(?P<month>[0-9]{2})"
    r"(?:(?P<unknown_day>--)|-(?P<day>[0-9]{2})"
    r"(?:T(?:[01][0-9]|2[0-3]):[0-5][0-9](?::[0-5][0-9])?(?:\.[0-9]+)?"
    r"(?:Z|[+-](?:[0-9]{4}|[0-9]{2}:[0-5][0-9]))?)?)?)?\Z"
)


def _valid_duration(text, negative=False):
    if not isinstance(text, str):
        return False
    body = text[1:] if negative and text.startswith("-") else text
    if not body.startswith("P") or len(body) == 1:
        return False
    separators = [char for char in body if char in ".,"]
    if len(separators) > 1:
        return False
    for index, char in enumerate(body):
        if char == "T" and (index + 1 >= len(body) or not body[index + 1].isdigit()):
            return False
    return _DURATION_PATTERN.fullmatch(body) is not None


def _valid_interval_date(text):
    if not isinstance(text, str) or "-:" in text:
        return False
    match = _INTERVAL_DATE_PATTERN.fullmatch(text)
    if match is None:
        return False
    year_text = match.group("year")
    month_text = match.group("month")
    if month_text is None or match.group("unknown_day") is not None:
        return True
    month = int(month_text)
    day_text = match.group("day")
    if day_text is None:
        return 1 <= month <= 12
    if year_text.startswith("-"):
        return False
    try:
        date(int(year_text), month, int(day_text))
    except ValueError:
        return False
    return True


def _valid_date_interval(text):
    if not isinstance(text, str) or text.count("/") != 1:
        return False
    start, end = text.split("/", 1)
    if not start or not end:
        return False
    start_date = _valid_interval_date(start)
    end_date = _valid_interval_date(end)
    return ((start_date and end_date)
            or (start_date and _valid_duration(end, False))
            or (_valid_duration(start, False) and end_date))


def _valid_date_text(text):
    if not isinstance(text, str) or not text or _BROAD_DATE_PATTERN.fullmatch(text) is None:
        return False
    if "/" in text or "--" in text or "-:" in text:
        return True
    if _parse_date_operand(text) not in (None, "unsupported"):
        return True
    match = re.fullmatch(
        r"(\d{4})(?:-(\d{2})(?:-(\d{2})(?:T(\d{2})(?::(\d{2})(?::(\d{2})(?:\.\d+)?)?)?"
        r"(?:Z|[+-]\d{2}:\d{2})?)?)?)?",
        text,
    )
    if match is None:
        return False
    year, month, day, hour, minute, second = match.groups()
    try:
        date(int(year), int(month or 1), int(day or 1))
    except ValueError:
        return False
    return ((hour is None or int(hour) <= 23)
            and (minute is None or int(minute) <= 59)
            and (second is None or int(second) <= 59))


def _parse_date_operand(text):
    """Parse a plain ISO date/datetime into (precision, components).

    Precision indexes the components year(0)..microsecond(6); missing
    trailing parts carry the defaults month/day 1 and time 0.  Forms
    outside the plain padded shape — uncertainty markers, intervals,
    offsets, basic-format times — yield the string "unsupported", while
    invalid or malformed text yields None.
    """
    if not isinstance(text, str) or not text:
        return None
    if any(marker in text for marker in ("/", "--", "Z")) or "+" in text:
        return "unsupported"
    match = _ISO_DATE.fullmatch(text)
    if match:
        year, month, day, hour, minute, second, fraction = match.groups()
        try:
            parts = [int(year), int(month), int(day)]
            date(*parts)
        except ValueError:
            return None
        precision = 2
        if hour is not None:
            if int(hour) > 23 or int(minute) > 59 or (second is not None and int(second) > 59):
                return None
            parts += [int(hour), int(minute)]
            precision = 4
            if second is not None:
                parts.append(int(second))
                precision = 5
                if fraction is not None:
                    parts.append(int(fraction.ljust(6, "0")[:6]))
                    precision = 6
        while len(parts) < 7:
            parts.append(1 if len(parts) < 3 else 0)
        return precision, tuple(parts)
    if _ISO_YEAR.fullmatch(text):
        year = int(text)
        if not year:
            return None
        return 0, (year, 1, 1, 0, 0, 0, 0)
    match = _ISO_YEAR_MONTH.fullmatch(text)
    if match:
        try:
            date(int(match[1]), int(match[2]), 1)
        except ValueError:
            return None
        if not int(match[1]):
            return None
        return 1, (int(match[1]), int(match[2]), 1, 0, 0, 0, 0)
    return None


def _study_day_date(text):
    """The ``(date, precision)`` of one strict ``dy`` operand.

    Precision is the date-text length (4, 7, or 10).  A strict ISO time
    may follow ``T`` or a space; its offset is validated but the local
    calendar date is retained, matching the engine's study-day contract.
    """
    if not isinstance(text, str) or not text:
        return None
    split = re.split("[T ]", text, maxsplit=1)
    date_text = split[0]
    time_text = split[1] if len(split) == 2 else None
    if len(date_text) == 4 and re.fullmatch(r"\d{4}", date_text):
        year, month, day = int(date_text), 1, 1
    elif len(date_text) == 7 and re.fullmatch(r"\d{4}-\d{2}", date_text):
        year, month, day = int(date_text[:4]), int(date_text[5:7]), 1
    elif len(date_text) == 10 and re.fullmatch(r"\d{4}-\d{2}-\d{2}", date_text):
        year, month, day = int(date_text[:4]), int(date_text[5:7]), int(date_text[8:10])
    else:
        return None
    try:
        local_date = date(year, month, day)
    except ValueError:
        return None
    if time_text is not None:
        if len(date_text) != 10:
            return None
        offset = re.search(r"(?:Z|[+-]\d{2}:?\d{2})\Z", time_text)
        body = time_text[:offset.start()] if offset else time_text
        if offset:
            token = offset[0]
            if token != "Z":
                digits = token[1:].replace(":", "")
                if len(digits) != 4 or int(digits[:2]) > 23 or int(digits[2:]) > 59:
                    return None
        time_match = re.fullmatch(
            r"(\d{2})(?::(\d{2})(?::(\d{2})(?:\.(\d+))?)?)?", body)
        if (time_match is None or int(time_match[1]) > 23
                or time_match[2] is not None and int(time_match[2]) > 59
                or time_match[3] is not None and int(time_match[3]) > 59
                or time_match[4] is not None and time_match[3] is None):
            return None
    return local_date, len(date_text)


def study_day_difference(target, reference):
    """The CDISC ``--DY`` difference of two strict ISO date texts."""
    parsed_target = _study_day_date(target)
    parsed_reference = _study_day_date(reference)
    if parsed_target is None or parsed_reference is None:
        return None
    (target_date, target_precision), (reference_date, reference_precision) = (
        parsed_target, parsed_reference)
    precision = min(target_precision, reference_precision)
    def truncate(value):
        if precision == 4:
            return date(value.year, 1, 1)
        if precision == 7:
            return date(value.year, value.month, 1)
        return value
    difference = (truncate(target_date) - truncate(reference_date)).days
    return difference + 1 if difference >= 0 else difference


def _complete_time(text):
    """The engine's ISO-time completeness grammar after a date prefix."""
    if not text or not text.isascii():
        return False
    positions = [text.find(char) for char in "Z+-"]
    positions = [position for position in positions if position >= 0]
    index = min(positions) if positions else -1
    if index >= 0:
        body, tail = text[:index], text[index:]
        if tail == "Z":
            offset = None
        elif tail.startswith(("+", "-")):
            offset = tail[1:]
        else:
            return False
    else:
        body, offset = text, None

    def digits(value):
        return bool(value) and value.isascii() and value.isdigit()

    def split_fraction(value):
        points = [value.find(char) for char in ".,"]
        points = [point for point in points if point >= 0]
        if not points:
            return value, None
        point = min(points)
        return value[:point], value[point + 1:]

    def hm_parts(value):
        if len(value) in (2, 4, 6) and digits(value):
            return (int(value[:2]),
                    int(value[2:4]) if len(value) >= 4 else 0,
                    int(value[4:6]) if len(value) == 6 else 0)
        if len(value) in (5, 8):
            parts = value.split(":")
            expected = 2 if len(value) == 5 else 3
            if len(parts) == expected and all(len(part) == 2 and digits(part) for part in parts):
                return (int(parts[0]), int(parts[1]), int(parts[2]) if expected == 3 else 0)
        return None

    hm, fraction = split_fraction(body)
    if fraction is not None and not digits(fraction):
        return False
    parts = hm_parts(hm)
    if parts is None or parts[0] > 23 or parts[1] > 59 or parts[2] > 59:
        return False
    if offset is None:
        return True
    offset_hm, offset_fraction = split_fraction(offset)
    if offset_fraction is not None and not digits(offset_fraction):
        return False
    parts = hm_parts(offset_hm)
    return parts is not None and parts[0] * 3600 + parts[1] * 60 + parts[2] < 86400


def _complete_date_prefix(text):
    """Length of a complete ISO date prefix, or None when absent/invalid."""
    def digit_range(start, stop):
        return len(text) >= stop and text[start:stop].isascii() and text[start:stop].isdigit()

    def year(value):
        try:
            number = int(value)
        except ValueError:
            return None
        return number if 1 <= number <= 9999 else None

    try:
        if len(text) >= 10 and digit_range(0, 4) and text[4] == "-" and digit_range(5, 7) \
                and text[7] == "-" and digit_range(8, 10):
            date(int(text[:4]), int(text[5:7]), int(text[8:10]))
            return 10
        if len(text) >= 10 and digit_range(0, 4) and text[4] == "-" and text[5] == "W" \
                and digit_range(6, 8) and text[8] == "-" and text[9].isdigit():
            date.fromisocalendar(int(text[:4]), int(text[6:8]), int(text[9]))
            return 10
        if len(text) >= 8 and digit_range(0, 8):
            date(int(text[:4]), int(text[4:6]), int(text[6:8]))
            return 8
        if len(text) >= 8 and digit_range(0, 4) and text[4] == "-" and text[5] == "W" \
                and digit_range(6, 8):
            date.fromisocalendar(int(text[:4]), int(text[6:8]), 1)
            return 8
        if len(text) >= 7 and digit_range(0, 4) and text[4] == "W" and digit_range(5, 7):
            weekday = int(text[7]) if len(text) >= 8 and text[7].isdigit() else 1
            if weekday > 7:
                return None
            date.fromisocalendar(int(text[:4]), int(text[5:7]), weekday)
            return 8 if len(text) >= 8 and text[7].isdigit() else 7
    except (ValueError, IndexError):
        return None
    return None


def _is_complete_date(text):
    """Whether text is a complete ISO date/datetime in the adopted grammar."""
    if not isinstance(text, str) or not text:
        return False
    prefix = _complete_date_prefix(text)
    if prefix is None:
        return False
    rest = text[prefix:]
    return not rest or _complete_time(rest[1:])


def _compare_dates(left, right, operator):
    """Fail-on-condition date comparison at shared precision.

    Returns True/False, or None when a value form is not independently
    supported.
    """
    def missing(value):
        return value is None or value == ""

    if missing(left) and missing(right):
        return False
    parsed_left = None if missing(left) else _parse_date_operand(left)
    parsed_right = None if missing(right) else _parse_date_operand(right)
    if parsed_left == "unsupported" or parsed_right == "unsupported":
        return None
    comparable = (not missing(left) and parsed_left is not None
                  and not missing(right) and parsed_right is not None)
    if not comparable:
        return operator == "date_not_equal_to"
    precision = min(parsed_left[0], parsed_right[0])
    shared_left = parsed_left[1][:precision + 1]
    shared_right = parsed_right[1][:precision + 1]
    if operator == "date_equal_to":
        return shared_left == shared_right
    if operator == "date_not_equal_to":
        return shared_left != shared_right
    if operator == "date_less_than":
        return shared_left < shared_right
    if operator == "date_less_than_or_equal_to":
        return shared_left <= shared_right
    if operator == "date_greater_than":
        return shared_left > shared_right
    if operator == "date_greater_than_or_equal_to":
        return shared_left >= shared_right
    return None



def _enumerated_suffix(base, column):
    """The ASCII-numeric series suffix of column under base, including '' for base."""
    if not isinstance(base, str) or not isinstance(column, str) or len(column) < len(base):
        return None
    if not column[:len(base)].lower() == base.lower():
        return None
    suffix = column[len(base):]
    return suffix if suffix == "" or suffix.isdigit() else None


def _enumerated_members(base, cells):
    """Series member names in the engine's base-first numeric suffix order."""
    members = []
    seen = set()
    for name in cells:
        suffix = _enumerated_suffix(base, name)
        if suffix is None:
            continue
        if suffix in seen:
            return None
        seen.add(suffix)
        members.append((name, suffix))
    def key(item):
        suffix = item[1]
        trimmed = suffix.lstrip("0")
        return (suffix != "", len(trimmed), trimmed, suffix)
    return [name for name, _ in sorted(members, key=key)]

# ---------------------------------------------------------------------------
# Leaf evaluation
# ---------------------------------------------------------------------------

class _Operand:
    """A leaf operand resolved per row: a row-space column or an absence."""

    def __init__(self, present, column, num_rows):
        self.present = present
        self.column = column
        self.values = column.values if column is not None else [None] * num_rows

    def cell(self, row):
        return self.values[row]


def _operand(name, domain, rowspace):
    """Resolve a leaf name to a row-space column; None for an unknown `$id`."""
    expanded = _expand(name, domain)
    if expanded in rowspace.columns:
        return _Operand(True, rowspace.columns[expanded], rowspace.num_rows)
    if expanded.startswith("$"):
        return None
    return _Operand(False, None, rowspace.num_rows)


def _absent(value):
    return value is None or value == ""


def _numeric(value):
    return type(value) in (int, float) and not isinstance(value, bool)


def _missing_column_states(leaf, domain, guards, rowspace):
    expanded = _expand(leaf["name"], domain)
    if expanded in rowspace.absent:
        if leaf["operator"] == "empty":
            return [True] * rowspace.num_rows
        if leaf["operator"] == "non_empty":
            return [False] * rowspace.num_rows
    if expanded in guards:
        return [False] * rowspace.num_rows
    return [None] * rowspace.num_rows


def _like_regex(needle):
    """Compile the LIKE pattern '%' + needle + '%' with '\\' escapes."""
    like = "%" + needle + "%"
    out = []
    index = 0
    while index < len(like):
        char = like[index]
        if char == "\\" and index + 1 < len(like):
            out.append(re.escape(like[index + 1]))
            index += 2
        elif char == "%":
            out.append(".*")
            index += 1
        elif char == "_":
            out.append(".")
            index += 1
        else:
            out.append(re.escape(char))
            index += 1
    try:
        return re.compile("".join(out), re.DOTALL)
    except re.error:
        return None


def _reference_operand(value, domain, rowspace, *, literal):
    """Resolve a leaf `value` operand: literal scalar, `$id`, or column."""
    if literal:
        return _Operand(True, Column([value] * rowspace.num_rows, infer_type([value])), rowspace.num_rows)
    if isinstance(value, str):
        return _operand(value, domain, rowspace)
    if isinstance(value, bool) or _numeric(value):
        return _Operand(True, Column([value] * rowspace.num_rows, infer_type([value])), rowspace.num_rows)
    return None


def _enumerated_populated(column, row):
    """Type-driven population, mirroring the engine's per-type scan."""
    value = column.values[row]
    if value is None:
        return False
    if column.type == TEXT:
        return value != ""
    if column.type == FLOAT:
        return value == value  # NaN is not populated
    return True


# ---------------------------------------------------------------------------
# Whole-table counting constraints
# ---------------------------------------------------------------------------

_MISSING = object()  # hashable key sentinel for null, NaN, and folded empty


def _key_cell(value, fold_empty):
    """One key cell, mirroring the engine's `cell_at` conversion.

    Null and NaN are missing; an empty text cell folds to missing only
    for the uniqueness operators.  Values inside one column share one
    static type, so Python equality within a tuple position never mixes
    int with float.
    """
    if value is None or value != value:
        return _MISSING
    if fold_empty and value == "":
        return _MISSING
    return value


def count_constraint_states(key_columns, num_rows, *, threshold, negated, fold_empty):
    """Per-row violation states of the engine's tuple-counting leaves.

    Every key tuple counts globally — including tuples with missing
    cells — and every occurrence of a tuple whose count crosses the
    threshold fails: `count > threshold` plain, `count <= threshold`
    negated.  Abstains (None) when any key column falls outside the
    engine's accepted types, since that is an evaluation error there.
    """
    if any(column.type not in (TEXT, INT, FLOAT) for column in key_columns):
        return None
    tuples = [
        tuple(_key_cell(column.values[row], fold_empty) for column in key_columns)
        for row in range(num_rows)
    ]
    from collections import Counter
    counts = Counter(tuples)
    return [
        counts[key] <= threshold if negated else counts[key] > threshold
        for key in tuples
    ]


def relationship_states(key_columns, num_rows):
    """Per-row violation states of the engine's `is_not_unique_relationship` leaf.

    The key is the `name` cell plus the `value` column tuple, with null,
    NaN, and empty text folded into one missing component like the other
    uniqueness operator.  A `name` cell pairing with different value
    tuples, or a value tuple pairing with different `name` cells, fails
    every involved row in either direction; rows repeating an identical
    pair do not collide.  Abstains (None) when any key column falls
    outside the engine's accepted types, since that is an evaluation
    error there.
    """
    if any(column.type not in (TEXT, INT, FLOAT) for column in key_columns):
        return None
    tuples = [
        tuple(_key_cell(column.values[row], fold_empty=True) for column in key_columns)
        for row in range(num_rows)
    ]
    forward, reverse = {}, {}
    for key in tuples:
        first, rest = key[0], key[1:]
        if first in forward:
            if forward[first][0] != rest:
                forward[first][1] = True
        else:
            forward[first] = [rest, False]
        if rest in reverse:
            if reverse[rest][0] != first:
                reverse[rest][1] = True
        else:
            reverse[rest] = [first, False]
    return [
        forward[key[0]][1] or reverse[key[1:]][1]
        for key in tuples
    ]


def table_relationship_leaf(leaf, domain):
    """Decode an `is_not_unique_relationship` leaf to its key column names.

    `value` is required and non-empty — a scalar adds one column, a list
    several in order.  A missing, empty, or non-string `value` and any
    extra leaf key are engine definition errors, so they decode to
    nothing here.
    """
    if not isinstance(leaf, dict) or not isinstance(leaf.get("name"), str):
        return None
    if leaf.get("operator") != "is_not_unique_relationship":
        return None
    if not set(leaf) <= {"name", "operator", "value"} or "value" not in leaf:
        return None
    value = leaf["value"]
    rest = [value] if isinstance(value, str) else value
    if (not isinstance(rest, list) or not rest
            or not all(isinstance(column, str) and column for column in rest)):
        return None
    return [_expand(leaf["name"], domain)] + [_expand(column, domain) for column in rest]


def table_count_leaf(leaf, domain):
    """Decode a tuple-counting leaf to (key column names, threshold, negated, fold_empty).

    Returns None when the leaf is not one of the supported counting
    forms or its shape is off — `is_not_unique_set` keys on `name` plus
    the `value` column sequence with empty text folded, while the
    multiple-rows forms key on `name` plus the single `within` column
    with an optional positive-integer `value` threshold.
    """
    if not isinstance(leaf, dict) or not isinstance(leaf.get("name"), str):
        return None
    operator = leaf.get("operator")
    if operator == "is_not_unique_set":
        if not set(leaf) <= {"name", "operator", "value"} or "value" not in leaf:
            return None
        value = leaf["value"]
        rest = [value] if isinstance(value, str) else value
        if (not isinstance(rest, list) or not rest
                or not all(isinstance(column, str) for column in rest)):
            return None
        names = [_expand(leaf["name"], domain)] + [_expand(column, domain) for column in rest]
        return names, 1, False, True
    if operator in ("present_on_multiple_rows_within", "not_present_on_multiple_rows_within"):
        if not set(leaf) <= {"name", "operator", "value", "within"} \
                or not isinstance(leaf.get("within"), str):
            return None
        threshold = leaf.get("value", 1)
        if not isinstance(threshold, int) or isinstance(threshold, bool) or threshold < 1:
            return None
        names = [_expand(leaf["name"], domain), _expand(leaf["within"], domain)]
        return names, threshold, operator == "not_present_on_multiple_rows_within", False
    return None


def direct_count_states(leaf, domain, rowspace):
    """Evaluate a counting leaf directly over the given row space.

    This is the correct scope for plain tables and the SUPP pivot, where
    the row space is the original table.  A missing key column is an
    engine evaluation error, so the evaluation abstains.
    """
    decoded = table_count_leaf(leaf, domain)
    if decoded is None:
        return None
    names, threshold, negated, fold_empty = decoded
    if any(name not in rowspace.columns for name in names):
        return None
    return count_constraint_states(
        [rowspace.columns[name] for name in names], rowspace.num_rows,
        threshold=threshold, negated=negated, fold_empty=fold_empty,
    )


def _rust_f64_display(value):
    """Rust's `Display` for f64: shortest round-trip digits in positional
    decimal notation, never scientific.  `-0.0` reaches here already
    normalized to `0.0` by the engine's bit normalization.
    """
    import math
    if value != value:
        return "NaN"
    if math.isinf(value):
        return "inf" if value > 0 else "-inf"
    if value == 0.0:
        return "0"
    sign = "-" if value < 0 else ""
    text = repr(abs(value))
    if "e" in text:
        mantissa, _, exponent = text.partition("e")
        exponent = int(exponent)
    else:
        mantissa, exponent = text, 0
    digits = mantissa.replace(".", "")
    point = len(mantissa.split(".")[0]) + exponent
    if point <= 0:
        out = "0." + "0" * (-point) + digits
    elif point >= len(digits):
        out = digits + "0" * (point - len(digits))
    else:
        out = digits[:point] + "." + digits[point:]
    if "." in out:
        out = out.rstrip("0").rstrip(".")
    return sign + out


_UNSIGNED_DECIMAL = re.compile(r"[0-9]+(\.[0-9]+)?")


def _ordered_render(value):
    """The text a non-missing ordered-set target compares through."""
    if isinstance(value, str):
        return value
    if type(value) is int:
        return str(value)
    if type(value) is float:
        return _rust_f64_display(value)
    return ""


def _ordered_set_cmp(left, right):
    """The engine's ordered-set comparison as -1/0/1: numeric when both
    sides render as unsigned decimals — integer length after trimming
    leading zeros, then integer bytes, then the fraction after trimming
    trailing zeros — and a plain byte-order text comparison otherwise.
    """
    left_text = _ordered_render(left)
    right_text = _ordered_render(right)
    if _UNSIGNED_DECIMAL.fullmatch(left_text) and _UNSIGNED_DECIMAL.fullmatch(right_text):
        left_integer, _, left_fraction = left_text.partition(".")
        right_integer, _, right_fraction = right_text.partition(".")
        left_integer = left_integer.lstrip("0")
        right_integer = right_integer.lstrip("0")
        for pair in ((len(left_integer), len(right_integer)),
                     (left_integer, right_integer),
                     (left_fraction.rstrip("0"), right_fraction.rstrip("0"))):
            if pair[0] != pair[1]:
                return 1 if pair[0] > pair[1] else -1
        return 0
    if left_text == right_text:
        return 0
    return 1 if left_text > right_text else -1


def ordered_set_states(target_column, key_columns, num_rows):
    """Per-row violations of `is_not_ordered_set` over one original table.

    Rows scan in input order; within each group key the target is
    compared against its immediate predecessor whenever both are
    nonmissing, and one descending pair fails the whole group.  A missing
    target rewrites the predecessor, so the chain breaks across nulls.
    A present NaN participates as the text "NaN".  In the output pass
    rows whose target is missing or empty text are skipped; every other
    row of a failed group fails.  Unsupported column types are an engine
    evaluation error, so the evaluation abstains.
    """
    if target_column.type not in (TEXT, INT, FLOAT) or any(
            column.type not in (TEXT, INT, FLOAT) for column in key_columns):
        return None

    def key_cell(value):
        return _MISSING if value is None or value != value else value

    def target_cell(value):
        if value is None:
            return _MISSING
        if isinstance(value, float) and value != value:
            return "NaN"
        return value

    groups = {}
    for row in range(num_rows):
        target = target_cell(target_column.values[row])
        key = tuple(key_cell(column.values[row]) for column in key_columns)
        previous, failed = groups.get(key, (_MISSING, False))
        if not failed and previous is not _MISSING and target is not _MISSING:
            failed = _ordered_set_cmp(previous, target) > 0
        groups[key] = (target, failed)
    states = []
    for row in range(num_rows):
        target = target_cell(target_column.values[row])
        if target is _MISSING or target == "":
            states.append(False)
            continue
        key = tuple(key_cell(column.values[row]) for column in key_columns)
        states.append(groups[key][1])
    return states


_STRICT_ERROR = object()
_ASCII_WHITESPACE = " \t\n\r\x0c"
_STRICT_INTEGER = re.compile(r"[+-]?[0-9]+")


def _strict_target(value, column_type, regex):
    """One parsed strict target: an int within the SQL INTEGER range,
    _MISSING for real nulls and nonparticipating captures, or
    _STRICT_ERROR — an engine evaluation error, never a pass.
    """
    if value is None:
        return _MISSING
    if column_type == INT:
        return value if -(2 ** 31) <= value < 2 ** 31 else _STRICT_ERROR
    if column_type == FLOAT:
        import math
        if value != value or not math.isfinite(value):
            return _STRICT_ERROR
        if value == int(value) and -(2 ** 31) <= value < 2 ** 31:
            return int(value)
        return _STRICT_ERROR
    text = value
    if regex is not None:
        match = regex.search(text)
        capture = match.group(1) if match is not None else None
        if capture is None:
            return _MISSING
        if capture == "":
            return _STRICT_ERROR
        text = capture
    text = text.strip(_ASCII_WHITESPACE)
    if not _STRICT_INTEGER.fullmatch(text):
        return _STRICT_ERROR
    number = int(text)
    return number if -(2 ** 31) <= number < 2 ** 31 else _STRICT_ERROR


def _compare_cells(left, right):
    """Typed cell order for group and sort keys: missing first, then the
    column's own type order.  One column carries one static type, so a
    cross-type pair cannot arise inside a comparison position.
    """
    if left is _MISSING and right is _MISSING:
        return 0
    if left is _MISSING:
        return -1
    if right is _MISSING:
        return 1
    if left == right:
        return 0
    return 1 if left > right else -1


def strict_sorted_states(target_column, key_columns, sort_columns, num_rows, regex):
    """Per-row violations of strict `target_is_not_sorted_by`.

    Rows rank inside each `within` group by the declared sort keys —
    per-key direction with null placement independent of direction, ties
    in original input order — and the 1-based rank must equal the parsed
    decimal-integer target.  Null and nonmatching targets still occupy a
    rank but pass.  Any unparsable participating target is an engine
    evaluation error, so the evaluation abstains as a whole.
    """
    participants = [target_column] + key_columns + [column for column, _, _ in sort_columns]
    if any(column.type not in (TEXT, INT, FLOAT) for column in participants):
        return None
    if regex is not None and target_column.type != TEXT:
        return None
    targets = []
    for row in range(num_rows):
        parsed = _strict_target(target_column.values[row], target_column.type, regex)
        if parsed is _STRICT_ERROR:
            return None
        targets.append(parsed)

    def cell(value):
        return _MISSING if value is None or value != value else value

    import functools

    def compare(first_row, second_row):
        for column in key_columns:
            order = _compare_cells(cell(column.values[first_row]), cell(column.values[second_row]))
            if order:
                return order
        for column, descending, nulls_first in sort_columns:
            first = cell(column.values[first_row])
            second = cell(column.values[second_row])
            if first is _MISSING and second is _MISSING:
                continue
            if first is _MISSING:
                return -1 if nulls_first else 1
            if second is _MISSING:
                return 1 if nulls_first else -1
            order = _compare_cells(first, second)
            if descending:
                order = -order
            if order:
                return order
        return first_row - second_row

    rows = sorted(range(num_rows), key=functools.cmp_to_key(compare))
    states = [False] * num_rows
    rank = 0
    previous_key = None
    started = False
    for row in rows:
        key = tuple(cell(column.values[row]) for column in key_columns)
        if not started or key != previous_key:
            rank = 0
            previous_key = key
            started = True
        rank += 1
        target = targets[row]
        if isinstance(target, int) and target != rank:
            states[row] = True
    return states


def table_order_leaf(leaf, domain):
    """Decode a group-order leaf to (kind, target, group names, sort keys, regex).

    `is_not_ordered_set` keys its groups on the `value` column sequence;
    strict `target_is_not_sorted_by` groups on `within` and sorts by the
    `value` key declarations.  The non-strict form is unadopted in the
    engine — a definition diagnostic rather than a check — so a missing
    or false `strict_incremental_ordering` decodes to nothing here.
    """
    if not isinstance(leaf, dict) or not isinstance(leaf.get("name"), str):
        return None
    operator = leaf.get("operator")
    if operator == "is_not_ordered_set":
        if not set(leaf) <= {"name", "operator", "value"} or "value" not in leaf:
            return None
        value = leaf["value"]
        rest = [value] if isinstance(value, str) else value
        if (not isinstance(rest, list) or not rest
                or not all(isinstance(column, str) for column in rest)):
            return None
        return ("set", _expand(leaf["name"], domain),
                [_expand(column, domain) for column in rest], None, None)
    if operator == "target_is_not_sorted_by":
        if not set(leaf) <= {"name", "operator", "value", "within", "regex",
                             "strict_incremental_ordering"}:
            return None
        if leaf.get("strict_incremental_ordering") is not True:
            return None
        within = leaf.get("within")
        rest = [within] if isinstance(within, str) else within
        if (not isinstance(rest, list) or not rest
                or not all(isinstance(column, str) for column in rest)):
            return None
        value = leaf.get("value")
        if not isinstance(value, list) or not value:
            return None
        sort_keys = []
        for item in value:
            if not isinstance(item, dict) or not isinstance(item.get("name"), str):
                return None
            if item.get("sort_order") not in ("asc", "desc"):
                return None
            null_position = item.get("null_position", "last")
            if null_position not in ("first", "last"):
                return None
            sort_keys.append((_expand(item["name"], domain),
                              item["sort_order"] == "desc", null_position == "first"))
        regex = None
        if "regex" in leaf:
            if not isinstance(leaf["regex"], str):
                return None
            try:
                regex = re.compile(leaf["regex"])
            except re.error:
                return None
            if regex.groups < 1:
                return None
        return ("strict", _expand(leaf["name"], domain),
                [_expand(column, domain) for column in rest], sort_keys, regex)
    return None


TABLE_LEAF_OPERATORS = frozenset({
    "is_not_unique_set", "is_not_unique_relationship", "present_on_multiple_rows_within",
    "not_present_on_multiple_rows_within", "is_not_ordered_set",
    "target_is_not_sorted_by",
})


def table_leaf_column_names(leaf, domain):
    """Every column name a supported whole-table leaf references."""
    decoded = table_count_leaf(leaf, domain)
    if decoded is not None:
        return decoded[0]
    decoded = table_relationship_leaf(leaf, domain)
    if decoded is not None:
        return decoded
    decoded = table_order_leaf(leaf, domain)
    if decoded is not None:
        _, target, groups, sort_keys, _ = decoded
        return [target] + groups + [name for name, _, _ in (sort_keys or [])]
    return None


def evaluate_table_leaf(leaf, domain, columns, num_rows):
    """Evaluate a whole-table leaf over resolved columns of one table.

    `columns` maps the leaf's own (expanded) names to Column objects.
    `$` operation results are not source columns in the engine, type
    mismatches are evaluation errors, and a strict target that does not
    parse errors the whole evaluation — all three abstain. A missing
    required column causes a row skip. A relationship uses the
    comparison columns present on its value side.
    """
    decoded = table_count_leaf(leaf, domain)
    if decoded is not None:
        names, threshold, negated, fold_empty = decoded
        if any(name.startswith("$") for name in names):
            return None
        if any(name not in columns for name in names):
            return [None] * num_rows
        return count_constraint_states(
            [columns[name] for name in names], num_rows,
            threshold=threshold, negated=negated, fold_empty=fold_empty,
        )
    decoded = table_relationship_leaf(leaf, domain)
    if decoded is not None:
        if any(name.startswith("$") for name in decoded):
            return None
        names = relationship_columns(decoded, columns)
        if names is None:
            return [None] * num_rows
        return relationship_states([columns[name] for name in names], num_rows)
    decoded = table_order_leaf(leaf, domain)
    if decoded is not None:
        kind, target, groups, sort_keys, regex = decoded
        names = [target] + groups + [name for name, _, _ in (sort_keys or [])]
        if any(name.startswith("$") for name in names):
            return None
        if any(name not in columns for name in names):
            return [None] * num_rows
        if kind == "set":
            return ordered_set_states(
                columns[target], [columns[name] for name in groups], num_rows)
        sort_columns = [(columns[name], descending, nulls_first)
                        for name, descending, nulls_first in sort_keys]
        return strict_sorted_states(
            columns[target], [columns[name] for name in groups], sort_columns, num_rows, regex)
    return None


def direct_table_states(leaf, domain, rowspace):
    """Evaluate a whole-table leaf directly over the given row space.

    This is the correct scope for plain tables and the SUPP pivot, where
    the row space is the original table.
    """
    return evaluate_table_leaf(leaf, domain, rowspace.columns, rowspace.num_rows)


_MEDDRA_RELEASES = [
    ("29.0", (2026, 3, 1)), ("28.1", (2025, 9, 1)), ("28.0", (2025, 3, 1)),
    ("27.1", (2024, 9, 1)), ("27.0", (2024, 3, 1)), ("26.1", (2023, 9, 1)),
    ("26.0", (2023, 3, 1)), ("25.1", (2022, 9, 1)), ("25.0", (2022, 3, 1)),
    ("24.1", (2021, 9, 1)), ("24.0", (2021, 3, 1)), ("23.1", (2020, 9, 1)),
]
_STUDY_START_ISO = re.compile(
    r"(\d{4})-(\d{2})-(\d{2})"
    r"(?:T(\d{2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?(?:Z|[+-]\d{2}:\d{2})?)?\Z"
)


def _study_start_date(text):
    """The local calendar date of a complete ISO date/time, or no evidence."""
    if not isinstance(text, str):
        return ...
    match = _STUDY_START_ISO.fullmatch(text)
    if match is None:
        return ...
    year, month, day, hour, minute, second = match.groups()
    try:
        if hour is not None and not (0 <= int(hour) <= 23 and 0 <= int(minute) <= 59
                                     and (second is None or 0 <= int(second) <= 59)):
            return ...
        import datetime
        return datetime.date(int(year), int(month), int(day))
    except (TypeError, ValueError):
        return ...


def _meddra_version_violation(start, declared):
    """The fixed MedDRA release-schedule comparison for one row."""
    latest = None
    if start is not None:
        for version, (year, month, day) in _MEDDRA_RELEASES:
            import datetime
            release = datetime.date(year, month, day)
            if release <= start:
                latest = version
                break
    return latest != declared


def _meddra_version_states(leaf, domain, rowspace):
    """Evaluate `is_not_latest_available_external_dictionary_version`."""
    allowed = {"name", "operator", "external_dictionary_type", "version", "value_is_literal",
               "_meddra_guard"}
    if (not isinstance(leaf, dict) or set(leaf) - allowed
            or not {"name", "operator", "external_dictionary_type", "version"} <= set(leaf)
            or leaf.get("external_dictionary_type") != "meddra"):
        return None
    name = leaf["name"]
    operand = _operand(name, domain, rowspace)
    if operand is None or not operand.present or operand.column.type != TEXT:
        return None
    version = leaf.get("version")
    if not isinstance(version, str):
        return None
    per_row_version = None
    if leaf.get("value_is_literal") is True:
        declared = version
        if not declared.strip():
            return None
    elif version.startswith("$"):
        binding = _operand(version, domain, rowspace)
        if binding is None or not binding.present:
            return None
        values = binding.column.values
        if not values or any(not isinstance(value, str) or not value for value in values):
            return None
        if len(set(values)) != 1:
            return None
        declared = values[0]
    else:
        per_row_version = _operand(version, domain, rowspace)
        if per_row_version is None or not per_row_version.present or per_row_version.column.type != TEXT:
            return None
        declared = None
    guard = leaf.get("_meddra_guard")
    guard_column = None
    if guard is not None:
        if (not isinstance(guard, tuple) or len(guard) != 2
                or not all(isinstance(part, str) for part in guard)):
            return None
        guard_column = _operand(guard[0], domain, rowspace)
        if guard_column is None or not guard_column.present or guard_column.column.type != TEXT:
            return None
    states = []
    for row in range(rowspace.num_rows):
        if guard_column is not None and guard_column.cell(row) != guard[1]:
            states.append(False)
            continue
        row_declared = declared if per_row_version is None else per_row_version.cell(row)
        if not isinstance(row_declared, str) or not row_declared:
            return None  # the engine reports MissingReference rather than a row outcome
        start = _study_start_date(operand.cell(row)) if operand.cell(row) is not None else None
        if start is ...:
            return None  # malformed input is an engine IncompatibleTypes error
        states.append(_meddra_version_violation(start, row_declared))
    return states


def _with_meddra_applicability(check):
    """Attach the root-`all` TSPARMCD guard exactly as the typed plan does."""
    if not isinstance(check, dict) or set(check) != {"all"} or not isinstance(check["all"], list):
        return check
    children = check["all"]
    guard = None
    for child in children:
        if not isinstance(child, dict):
            continue
        name = child.get("name")
        if (child.get("operator") == "equal_to" and isinstance(name, str)
                and (name == "TSPARMCD" or name.rsplit(".", 1)[-1] == "TSPARMCD")
                and child.get("value_is_literal") is True
                and isinstance(child.get("value"), str) and child["value"]):
            guard = (name, child["value"])
            break
    if guard is None:
        return check
    rewritten = []
    for child in children:
        if isinstance(child, dict) and child.get("operator") == "is_not_latest_available_external_dictionary_version":
            child = {**child, "_meddra_guard": guard}
        rewritten.append(child)
    return {"all": rewritten}


def _leaf_states(leaf, domain, rowspace, guards, table_eval=None):
    """Per-row violation booleans for one leaf, or None when unsupported."""
    if not isinstance(leaf, dict) or not isinstance(leaf.get("name"), str) \
            or not isinstance(leaf.get("operator"), str):
        return None
    if leaf.get("operator") in TABLE_LEAF_OPERATORS:
        if table_eval is not None:
            return table_eval(leaf, domain)
        names = table_leaf_column_names(leaf, domain)
        if names is not None and rowspace is not None:
            # Presence guards cover a whole-table leaf only when every key
            # column absent from the dataset is itself guard-tested; then
            # the leaf cannot contribute a violation and folds to pass.
            absent = [column for column in names if not column.startswith("$") and column not in rowspace.columns]
            if (leaf["operator"] == "is_not_unique_relationship"
                    and relationship_columns(names, rowspace.columns) is not None):
                absent = []
            if absent and all(column in guards for column in absent):
                return [False] * rowspace.num_rows
        return direct_table_states(leaf, domain, rowspace)
    name, operator = leaf["name"], leaf["operator"]
    if operator == "is_not_latest_available_external_dictionary_version":
        return _meddra_version_states(leaf, domain, rowspace)
    if set(leaf) - {"name", "operator", "value", "value_is_literal", "prefix", "suffix", "regex", "where_populated", "where_populated_columns", "negative"}:
        return None
    num_rows = rowspace.num_rows
    operand = _operand(name, domain, rowspace)
    if operand is None:
        return None
    is_id = _expand(name, domain).startswith("$")
    value = leaf.get("value")
    literal = leaf.get("value_is_literal") is True

    if operator in ("inconsistent_enumerated_columns", "not_in_enumerated_columns"):
        if is_id or (operator == "not_in_enumerated_columns" and ("value" not in leaf or not literal)):
            return None
        base = _expand(name, domain)
        members = _enumerated_members(base, rowspace.columns)
        if members is None:
            return None
        # The engine gates membership statically on each member column's
        # type: a member outside the accepted types is an evaluation error
        # regardless of the values it holds, so independent evaluation
        # abstains even for an all-null numeric member.
        types = [rowspace.columns[member].type for member in members]
        if operator == "inconsistent_enumerated_columns":
            if any(member_type not in (TEXT, INT, FLOAT) for member_type in types):
                return None
            if len(members) < 2:
                return [False] * num_rows
            states = []
            for row in range(num_rows):
                populated = [
                    _enumerated_populated(rowspace.columns[member], row) for member in members
                ]
                states.append(any(later and not earlier for earlier, later in zip(populated, populated[1:])))
            return states
        if any(member_type != TEXT for member_type in types):
            return None
        if not isinstance(value, str):
            return None
        if not members or value == "":
            return [True] * num_rows
        states = []
        for row in range(num_rows):
            found = False
            for member in members:
                if rowspace.columns[member].values[row] == value:
                    found = True
                    break
            states.append(not found)
        return states

    if set(leaf) == {"name", "operator"} and operator in ("exists", "not_exists"):
        if is_id:
            return None
        state = operand.present if operator == "exists" else not operand.present
        return [state] * num_rows

    if set(leaf) == {"name", "operator"} and operator in ("is_complete_date", "is_incomplete_date"):
        if is_id:
            return None
        if not operand.present:
            return [None] * num_rows
        if operand.column.type != TEXT:
            return None
        complete = [_is_complete_date(operand.cell(row)) for row in range(num_rows)]
        if operator == "is_incomplete_date":
            complete = [not value for value in complete]
        return complete

    if set(leaf) == {"name", "operator"} and operator in ("empty", "non_empty"):
        if not operand.present:
            return _missing_column_states(leaf, domain, guards, rowspace)
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            empty = not cell if isinstance(cell, list) else _absent(cell)
            states.append(empty if operator == "empty" else not empty)
        return states

    if operator in ("equal_to", "not_equal_to", "equal_to_case_insensitive",
                    "not_equal_to_case_insensitive"):
        if "value" not in leaf:
            return None
        if not operand.present:
            return _missing_column_states(leaf, domain, guards, rowspace)
        if literal and not isinstance(value, (str, int, float)):
            return None
        right = _reference_operand(value, domain, rowspace, literal=literal)
        if right is None:
            return None
        fold = operator.endswith("case_insensitive")
        positive = operator.startswith("equal_to")
        states = []
        for row in range(num_rows):
            left_cell = operand.cell(row)
            right_cell = right.cell(row) if right.present else None
            if isinstance(left_cell, list) or isinstance(right_cell, list):
                return None
            if _absent(left_cell) or _absent(right_cell):
                states.append(not positive and not (_absent(left_cell) and _absent(right_cell)))
                continue
            if isinstance(left_cell, str) and isinstance(right_cell, str):
                if fold:
                    same = left_cell.lower() == right_cell.lower()
                else:
                    same = left_cell == right_cell
            elif _numeric(left_cell) and _numeric(right_cell):
                same = left_cell == right_cell
            else:
                same = type(left_cell) is type(right_cell) and left_cell == right_cell
            states.append(same if positive else not same)
        return states

    if operator in ("greater_than", "greater_than_or_equal_to", "less_than", "less_than_or_equal_to"):
        if "value" not in leaf or not operand.present:
            return [None] * num_rows if not operand.present else None
        right = _reference_operand(value, domain, rowspace, literal=False)
        if right is None:
            return None
        states = []
        for row in range(num_rows):
            left_cell = operand.cell(row)
            right_cell = right.cell(row) if right.present else None
            if not _numeric(left_cell) or not _numeric(right_cell):
                if (isinstance(left_cell, str) and isinstance(right_cell, str)
                        and _expand(name, domain).startswith("$")
                        and isinstance(value, str) and value.startswith("$")
                        and _version_parts(left_cell) is not None and _version_parts(right_cell) is not None):
                    outcome = _compare_versions(left_cell, right_cell)
                    relations = {
                        "greater_than": outcome > 0,
                        "greater_than_or_equal_to": outcome >= 0,
                        "less_than": outcome < 0,
                        "less_than_or_equal_to": outcome <= 0,
                    }
                    states.append(relations[operator])
                else:
                    states.append(False)
                continue
            if left_cell != left_cell or right_cell != right_cell:  # NaN
                states.append(False)
                continue
            relations = {
                "greater_than": left_cell > right_cell,
                "greater_than_or_equal_to": left_cell >= right_cell,
                "less_than": left_cell < right_cell,
                "less_than_or_equal_to": left_cell <= right_cell,
            }
            states.append(relations[operator])
        return states

    if operator in ("is_contained_by", "is_not_contained_by",
                    "is_contained_by_case_insensitive", "is_not_contained_by_case_insensitive"):
        if "value" not in leaf:
            return None
        if not operand.present:
            return _missing_column_states(leaf, domain, guards, rowspace)
        per_row = None
        if isinstance(value, list) and value and all(isinstance(item, str) for item in value):
            members = list(value)
        elif isinstance(value, str) and not literal:
            bound = _operand(value, domain, rowspace)
            if bound is None or not bound.present or bound.column.type != LIST:
                return None
            members = []
            # Grouped bindings carry each row's own member list; ungrouped
            # results repeat one list on every row, which per-row reading
            # preserves exactly.  A null member list is explicit scan-input
            # indeterminacy, not the empty list.
            per_row = bound
        else:
            return None
        positive = operator.startswith("is_contained")
        insensitive = operator.endswith("case_insensitive")
        if insensitive:
            if any(not isinstance(item, str) for item in members):
                return None  # numeric sets have no case-insensitive membership
        states = []
        for row in range(num_rows):
            if per_row is not None:
                members = per_row.cell(row)
                if members is None:
                    states.append(None)
                    continue
                if not isinstance(members, list):
                    return None
            if insensitive and any(not isinstance(item, str) for item in members):
                return None
            member_set = ({item.lower() for item in members} if insensitive
                          else set(members))
            cell = operand.cell(row)
            if isinstance(cell, list):
                if positive or insensitive:
                    return None
                states.append(any(isinstance(member, str) and member and member not in member_set
                                  for member in cell))
                continue
            if cell is None or cell == "" or cell != cell:
                # Null, empty, and NaN cells pass positive membership and
                # fail negative membership.
                states.append(not positive)
                continue
            if insensitive:
                if not isinstance(cell, str):
                    return None
                inside = cell.lower() in member_set
            elif isinstance(cell, str):
                inside = cell in member_set
            elif _numeric(cell):
                if any(isinstance(item, str) for item in member_set):
                    return None
                # Python's int/float equality is exact across the two types.
                inside = cell in member_set
            else:
                return None
            states.append(inside if positive else not inside)
        return states

    if operator == "is_inconsistent_across_dataset":
        keys = value if isinstance(value, list) else [value]
        required_names = leaf.get("where_populated_columns", [])
        populated_only = leaf.get("where_populated", False)
        if (not keys or not all(isinstance(key, str) for key in keys)
                or not isinstance(required_names, list) or not all(isinstance(key, str) for key in required_names)
                or (required_names == [] and "where_populated_columns" in leaf)
                or populated_only not in (True, False)):
            return None
        target_name = _expand(name, domain)
        key_names = [_expand(key, domain) for key in keys]
        required = [_expand(key, domain) for key in required_names]
        names = [target_name, *key_names, *required]
        if any(column.startswith("$") for column in names):
            return None
        key_names = [key for key in key_names if key in rowspace.columns]
        if target_name not in rowspace.columns or not key_names:
            return [None] * num_rows
        required = [key for key in required if key in rowspace.columns]
        if required_names and not required and not populated_only:
            return None
        groups = {}
        participating = []
        for row in range(num_rows):
            included = True
            if populated_only:
                included = all(
                    _enumerated_populated(rowspace.columns[column], row)
                    for column in [target_name, *key_names]
                )
            if included and required:
                included = all(_enumerated_populated(rowspace.columns[column], row) for column in required)
            if not included:
                participating.append(False)
                continue
            participating.append(True)
            key = tuple(rowspace.columns[column].values[row] for column in key_names)
            groups.setdefault(key, []).append(row)
        inconsistent = set()
        for rows in groups.values():
            if len({rowspace.columns[target_name].values[row] for row in rows}) > 1:
                inconsistent.update(rows)
        return [participating[row] and row in inconsistent for row in range(num_rows)]

    if operator == "does_not_equal_string_part":
        pattern_text = leaf.get("regex")
        if not isinstance(pattern_text, str) or "value" not in leaf:
            return None
        try:
            pattern = re.compile(pattern_text)
        except re.error:
            return None
        right = _reference_operand(value, domain, rowspace, literal=literal)
        if right is None:
            return None
        if not operand.present:
            return [None] * num_rows
        states = []
        for row in range(num_rows):
            left_cell = operand.cell(row)
            right_cell = right.cell(row) if right.present else None
            if not isinstance(left_cell, str) or not left_cell \
                    or not isinstance(right_cell, str) or not right_cell:
                states.append(False)
                continue
            match = pattern.search(right_cell)
            part = match.group(1) if match is not None and match.re.groups >= 1 else None
            states.append(part is not None and left_cell != part)
        return states

    if operator == "prefix_not_equal_to":
        width = leaf.get("prefix")
        if type(width) is not int or width < 1 or not isinstance(value, str):
            return None
        right = _reference_operand(value, domain, rowspace, literal=literal)
        if right is None:
            return None
        if not operand.present:
            return [None] * num_rows
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            operand_cell = right.cell(row) if right.present else None
            if not isinstance(cell, str) or not cell or not isinstance(operand_cell, str):
                states.append(True)
                continue
            states.append(cell[:width].lower() != operand_cell.lower())
        return states

    if operator == "suffix_is_not_contained_by":
        width = leaf.get("suffix")
        if type(width) is not int or width < 1 or "value" not in leaf:
            return None
        members = None
        per_row = None
        if isinstance(value, str) and value.startswith("$") and not literal:
            bound = _operand(value, domain, rowspace)
            if bound is None or not bound.present or bound.column.type != LIST:
                return None
            per_row = bound
        elif isinstance(value, list) and all(isinstance(item, str) for item in value):
            members = list(value)
        else:
            return None
        if not operand.present:
            return [None] * num_rows
        states = []
        for row in range(num_rows):
            current = per_row.cell(row) if per_row is not None else members
            if current is None:
                states.append(None)
                continue
            if not isinstance(current, list) or any(not isinstance(item, str) for item in current):
                return None
            cell = operand.cell(row)
            if not isinstance(cell, str) or not cell:
                states.append(True)
                continue
            tail = cell[-width:] if len(cell) >= width else cell
            states.append(tail not in set(current))
        return states

    if operator in ("invalid_duration", "invalid_date", "invalid_date_interval"):
        if set(leaf) - {"name", "operator", "negative"} or (operator == "invalid_duration" and leaf.get("negative") not in (None, True, False)):
            return None
        if not operand.present:
            return [None] * num_rows
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            if not isinstance(cell, str):
                states.append(operator in ("invalid_date", "invalid_date_interval"))
                continue
            if operator == "invalid_duration":
                states.append(cell is not None and not _valid_duration(cell, leaf.get("negative") is True))
            elif operator == "invalid_date":
                states.append(not _valid_date_text(cell))
            else:
                states.append(not _valid_date_interval(cell))
        return states

    if operator in ("matches_regex", "not_matches_regex"):
        if not isinstance(value, str):
            return None
        if not operand.present:
            return [None] * num_rows
        try:
            pattern = re.compile(value)
        except re.error:
            return None
        states = []
        for row in range(num_rows):
            cell = regex_numeric_text(operand.cell(row))
            if not isinstance(cell, str) or cell == "":
                states.append(False)
                continue
            matched = pattern.search(cell) is not None
            states.append(matched if operator == "matches_regex" else not matched)
        return states

    if operator in ("prefix_matches_regex", "not_prefix_matches_regex"):
        # The violation holds when the first `prefix` Unicode scalar values
        # match the pattern at their start; cells shorter than the width
        # and null cells pass either way.
        width = leaf.get("prefix")
        if not isinstance(value, str) or type(width) is not int or width < 1:
            return None
        if not operand.present:
            return [None] * num_rows
        try:
            pattern = re.compile(value)
        except re.error:
            return None
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            if not isinstance(cell, str) or len(cell) < width:
                states.append(False)
                continue
            matched = pattern.match(cell[:width]) is not None
            states.append(matched if operator == "prefix_matches_regex" else not matched)
        return states

    if operator in ("starts_with", "ends_with"):
        if not isinstance(value, str):
            return None
        if not operand.present:
            return [None] * num_rows
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            if not isinstance(cell, str) or cell == "":
                states.append(False)
                continue
            states.append(cell.startswith(value) if operator == "starts_with" else cell.endswith(value))
        return states

    if operator == "has_not_equal_length":
        if type(value) is not int or value < 0 or not operand.present:
            return None if type(value) is not int or value < 0 else [None] * num_rows
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            states.append(isinstance(cell, str) and bool(cell) and len(cell) != value)
        return states

    if operator == "prefix_is_not_contained_by":
        width = leaf.get("prefix")
        if type(width) is not int or width < 1 or "value" not in leaf:
            return None
        members = None
        if isinstance(value, str) and value.startswith("$") and not literal:
            bound = _operand(value, domain, rowspace)
            if bound is None or not bound.present:
                return None
            first = bound.values[0] if bound.values else None
            if not isinstance(first, list) or any(not isinstance(item, str) for item in first):
                return None
            members = list(first)
        elif isinstance(value, list) and all(isinstance(item, str) for item in value):
            members = list(value)
        else:
            return None
        if not operand.present:
            return [None] * num_rows
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            if not isinstance(cell, str) or not cell:
                states.append(True)
                continue
            head = cell[:width] if len(cell) >= width else cell
            states.append(head not in set(members))
        return states

    if operator in ("longer_than", "shorter_than", "shorter_than_or_equal_to"):
        # The adopted engine subset accepts only a non-negative integer
        # threshold; length counts Unicode scalar values, and a null cell
        # never satisfies the predicate.
        if type(value) is not int or value < 0 or is_id:
            return None
        if not operand.present:
            return [None] * num_rows
        if operand.column.type != TEXT:
            return None
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            # A TEXT-typed column holds only strings and nulls; the null
            # cell never satisfies the length predicate.
            length = len(cell) if isinstance(cell, str) else 0
            states.append(cell is not None and {
                "longer_than": length > value,
                "shorter_than": length < value,
                "shorter_than_or_equal_to": length <= value,
            }[operator])
        return states

    if operator == "is_not_substring_of":
        # The name cell is the LIKE needle; each row's `$` list supplies
        # the candidate strings.  Null/empty needles and a list without a
        # non-empty candidate pass, exactly as the engine's row-list scan.
        if literal or "value" not in leaf:
            return None
        right = _reference_operand(value, domain, rowspace, literal=False)
        if right is None or not right.present or right.column.type != LIST:
            return None
        if not operand.present:
            return [None] * num_rows
        states = []
        for row in range(num_rows):
            candidates = right.cell(row)
            if candidates is None:
                states.append(None)
                continue
            if not isinstance(candidates, list) or any(not isinstance(item, str) for item in candidates):
                return None
            needle = operand.cell(row)
            if not isinstance(needle, str) or not needle or not any(candidates):
                states.append(False)
                continue
            pattern = _like_regex(needle)
            if pattern is None:
                return None
            states.append(not any(candidate and pattern.search(candidate) is not None
                                  for candidate in candidates))
        return states

    if operator in ("contains", "does_not_contain"):
        if not isinstance(value, str) or not literal:
            return None  # only the literal substring/collection form is independently supported
        if not operand.present:
            return [None] * num_rows
        pattern = _like_regex(value)
        if pattern is None:
            return None
        states = []
        for row in range(num_rows):
            cell = operand.cell(row)
            if isinstance(cell, list):
                # A whole-table collection tests the literal by membership,
                # not substring — constant across rows.
                hit = value in cell and bool(value)
                states.append(hit if operator == "contains" else not hit)
                continue
            if not isinstance(cell, str) or not cell or not value:
                states.append(False)
                continue
            hit = pattern.search(cell) is not None
            states.append(hit if operator == "contains" else not hit)
        return states

    if operator in ("date_equal_to", "date_not_equal_to", "date_less_than",
                    "date_less_than_or_equal_to", "date_greater_than", "date_greater_than_or_equal_to"):
        if "value" not in leaf:
            return None
        if not operand.present:
            return _missing_column_states(leaf, domain, guards, rowspace)
        right = None
        fixed = None
        if isinstance(value, str) and value.startswith("$") and not literal:
            right = _operand(value, domain, rowspace)
            if right is None or not right.present:
                return None
        elif isinstance(value, str) and not literal and not value[:1].isdigit():
            right = _operand(value, domain, rowspace)
            if right is None:
                return None
        elif isinstance(value, str) and value:
            fixed = value
        else:
            return None
        states = []
        for row in range(num_rows):
            left_cell = operand.cell(row)
            right_cell = right.cell(row) if right is not None else fixed
            if _numeric(left_cell) or _numeric(right_cell):
                return None
            outcome = _compare_dates(left_cell, right_cell, operator)
            if outcome is None:
                return None  # an unsupported date form abstains for the whole leaf
            states.append(outcome)
        return states

    if operator in ("not_contains_all", "shares_no_elements_with", "is_not_ordered_subset_of"):
        if not operand.present:
            return [None] * num_rows

        def collection_operand(source):
            if isinstance(source, list) and all(isinstance(item, str) for item in source):
                return list(source)
            if isinstance(source, str) and source.startswith("$") and not literal:
                reference = _operand(source, domain, rowspace)
                if reference is None or not reference.present or not reference.values:
                    return None
                first = reference.values[0]
                if isinstance(first, list) and all(isinstance(item, str) for item in first):
                    return list(first)
            return None

        left = operand.values[0] if operand.values and isinstance(operand.values[0], list) else operand.values
        right = collection_operand(value)
        if right is None or not all(isinstance(item, str) or item is None for item in left):
            return None
        left = [item for item in left if isinstance(item, str)]
        if operator == "not_contains_all":
            violated = any(item not in left for item in right)
        elif operator == "shares_no_elements_with":
            violated = not any(item in right for item in left)
        else:
            stream = iter(right)
            try:
                current = next(stream)
            except StopIteration:
                violated = bool(left)
            else:
                violated = False
                for item in left:
                    while current != item:
                        try:
                            current = next(stream)
                        except StopIteration:
                            violated = True
                            break
                    if violated:
                        break
                    try:
                        current = next(stream)
                    except StopIteration:
                        current = None
        return [violated] * num_rows

    return None


def _node_states(node, domain, rowspace, guards, table_eval=None):
    """Per-row states for a leaf or Boolean group node."""
    if isinstance(node, dict) and len(node) == 1 and next(iter(node)) in ("all", "any", "not"):
        mode, children = next(iter(node.items()))
        if mode == "not":
            if not isinstance(children, dict):
                return None
            states = _node_states(children, domain, rowspace, guards, table_eval)
            if states is None:
                return None
            return [None if state is None else not state for state in states]
        if not isinstance(children, list) or not children:
            return None
        guard = "exists" if mode == "all" else "not_exists"
        local_guards = {
            _expand(item["name"], domain)
            for item in children if isinstance(item, dict) and set(item) == {"name", "operator"}
            and item["operator"] == guard and isinstance(item.get("name"), str)
        } - rowspace.columns.keys()
        alternative_guards = {}
        if mode == "any" and all(
                isinstance(child, dict) and isinstance(child.get("all"), list) for child in children):
            # A typed `any` of `all` alternatives can explicitly handle an
            # absent column with `not_exists` in a sibling conjunction:
            # within an alternative of direct comparisons and presence
            # tests whose missing inputs are all handled that way, leaves
            # reading those columns cannot contribute a violation — they
            # fold to pass through the same guard mechanism instead of
            # skipping.  Unhandled missing inputs still skip.
            handled = {
                _expand(leaf["name"], domain)
                for child in children for leaf in child["all"]
                if isinstance(leaf, dict) and set(leaf) == {"name", "operator"}
                and leaf["operator"] == "not_exists" and isinstance(leaf.get("name"), str)
            } - rowspace.columns.keys()
            if handled:
                for index, child in enumerate(children):
                    leaves = child["all"]
                    if not leaves or not all(
                            isinstance(leaf, dict) and isinstance(leaf.get("name"), str)
                            and isinstance(leaf.get("operator"), str)
                            and set(leaf) <= {"name", "operator", "value", "value_is_literal", "prefix"}
                            and leaf["operator"] not in TABLE_LEAF_OPERATORS
                            for leaf in leaves):
                        continue
                    missing = set()
                    for leaf in leaves:
                        column = _expand(leaf["name"], domain)
                        if column not in rowspace.columns:
                            missing.add(column)
                        value = leaf.get("value")
                        if (isinstance(value, str) and value and not value.startswith("$")
                                and leaf.get("value_is_literal") is not True
                                and _expand(value, domain) not in rowspace.columns):
                            missing.add(_expand(value, domain))
                    if missing and missing <= handled:
                        alternative_guards[index] = missing
        child_states = []
        for index, child in enumerate(children):
            states = _node_states(child, domain, rowspace,
                                  guards | local_guards | alternative_guards.get(index, frozenset()),
                                  table_eval)
            if states is None:
                return None
            child_states.append(states)
        combined = []
        for row in range(rowspace.num_rows):
            outcomes = [states[row] for states in child_states]
            if mode == "any":
                if True in outcomes:
                    combined.append(True)
                elif None in outcomes:
                    combined.append(None)
                else:
                    combined.append(False)
            elif all(state is True for state in outcomes):
                combined.append(True)
            elif None in outcomes:
                combined.append(None)
            else:
                combined.append(False)
        return combined
    return _leaf_states(node, domain, rowspace, guards, table_eval)


def check_rowspace_states(check, domain, rowspace, table_eval=None):
    """Independent per-row violation states over a projected row space.

    The row space carries everything the evaluation reads: column values
    with their static types, `$` operation results as virtual columns,
    and the statically absent names emptiness questions have definite
    answers for.  Returns True (violation), False, or None (undecided
    through missing unguarded input) per row — or None when the check
    uses shapes this evaluation does not support.
    """
    if not isinstance(check, dict) or rowspace.num_rows == 0:
        return None
    return _node_states(_with_meddra_applicability(check), domain, rowspace, frozenset(), table_eval)


def table_rowspace(table, bindings=None):
    """The row space of a physical table plus its operation result columns.

    A grouped numeric distinct carries no precomputed target keys in the
    plain path — its join-context projection is pair-wise — so it cannot
    materialize here and the whole space is unavailable.
    """
    rowspace = RowSpace.from_table(table)
    if bindings:
        projected = operation_columns(bindings, table.num_rows)
        if projected is None:
            return None
        rowspace = rowspace.with_columns(projected)
    return rowspace


# ---------------------------------------------------------------------------
# Expectation driver
# ---------------------------------------------------------------------------

def _split_dollar_rows(validation):
    """Separate `$`-variable validation rows from physical ones.

    The upstream convention writes one validation row per output value.
    A row whose variable is a `$` operation output does not locate an
    error on the sheet it names — it carries the computed value for its
    error group, and its Sheet/Row num cells are the author's source
    documentation rather than a resolvable error position.  Returns the
    filtered validation sheet and the `{group: {variable: value}}`
    mapping, or `(None, None)` when the structure conflicts.
    """
    if not validation or 1 not in validation:
        return validation, {}
    header = {text: column for column, text in validation[1].items()}
    if any(label not in header for label in ("Error group", "Variable", "Error value")):
        return validation, {}
    filtered = {1: validation[1]}
    dollar = {}
    for number, row in validation.items():
        if number == 1:
            continue
        variable = row.get(header["Variable"])
        if isinstance(variable, str) and variable.startswith("$"):
            group = row.get(header["Error group"])
            if group in (None, ""):
                return None, None
            value = row.get(header["Error value"])
            values = dollar.setdefault(group, {})
            if variable in values and values[variable] != value:
                return None, None
            values[variable] = value
        else:
            filtered[number] = row
    return filtered, dollar


def _attach_dollar_values(notes, validation, dollar):
    """Merge each error group's `$` output values into its position note.

    Every group carrying computed-value rows must resolve to exactly one
    position note; a group with zero or several position notes leaves the
    values unattributable, so the whole evidence is abstained from.
    """
    if not dollar:
        return notes
    header = {text: column for column, text in validation[1].items()}
    group_column = header.get("Error group")

    def groups_of(note):
        return {validation.get(number, {}).get(group_column) for number in note["validation_rows"]}

    by_group = {}
    merged = []
    for note in notes:
        groups = groups_of(note)
        if len(groups) != 1:
            return None
        note = {**note, "values": dict(note["values"])}
        by_group.setdefault(groups.pop(), []).append(note)
        merged.append(note)
    for group, values in dollar.items():
        targets = by_group.get(group, [])
        if len(targets) != 1:
            return None
        target = targets[0]
        for key, value in values.items():
            if key in target["values"] and target["values"][key] != value:
                return None
            target["values"][key] = value
    return merged


def orthogonal_target_evaluation(check, operations, name, tables, metadata, ig=None, ct=None, model=None, references=None):
    """Independent ``(states, rowspace)`` for one target dataset, or None.

    The states carry True for a decisive violation, False for a decisive
    pass, and None for an indeterminate (skipped) row.  None for the
    whole result when the dataset's operations or check shapes are not
    independently supported.
    """
    table = tables[name]
    if len(set(table.column_names)) != len(table.column_names):
        return None
    domain = metadata[name].get("domain")
    bindings = evaluate_operations(operations, name, tables, metadata, ig, ct, model, references, row_scan=True)
    if bindings is None:
        return None
    rowspace = table_rowspace(table, bindings)
    if rowspace is None:
        return None
    rewritten = _rewrite_loinc_leaves(check, domain, rowspace, references)
    if rewritten is None:
        return None
    rewritten_check, additions = rewritten
    if additions:
        rowspace = rowspace.with_columns({
            key: Column(values, OTHER) for key, values in additions.items()
        })
    states = check_rowspace_states(rewritten_check, domain, rowspace)
    if states is None:
        return None
    return states, rowspace


def orthogonal_target_states(check, operations, name, tables, metadata, ig=None, ct=None, model=None, references=None):
    """Independent per-row check states for one target dataset, or None.

    True marks a decisive violation, False a decisive pass, and None an
    indeterminate (skipped) row.  None for the whole result when the
    dataset's operations or check shapes are not independently supported.
    """
    evaluated = orthogonal_target_evaluation(check, operations, name, tables, metadata, ig, ct, model, references)
    return evaluated[0] if evaluated is not None else None


def orthogonal_record_expectation(rule, sheets, validation, row_maps, metadata, applicable, references=None):
    """Derive Record findings from data-only operations and leaf semantics.

    The failing positions come from the independent row evaluation itself.
    Workbook annotations, when present, must agree with them exactly for
    the evidence to hold; without annotations the fully independent
    evaluation is itself the expectation.  Output projection reads source
    cells and operation bindings per row, verified against annotated
    values where the workbook supplies them.  Indeterminate rows neither
    find nor annotate: they only move the dataset outcome to `skip`.

    Returns ``(findings, outcomes)`` — findings keyed by the tables that
    have them, outcomes covering every applicable table — or None when
    the evaluation is unsupported or contradicts the annotations.
    """
    if (rule.get("Rule Type") != "Record Data" or rule.get("Sensitivity") != "Record"
            or rule.get("Match Datasets") or rule.get("Grouping_Variables")):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    check = rule.get("Check")
    if (not isinstance(outputs, list) or not all(isinstance(key, str) and key for key in outputs)
            or len(set(outputs)) != len(outputs) or not isinstance(check, dict)):
        return None
    operations = rule.get("Operations") or []
    if not isinstance(operations, list):
        return None
    filtered, dollar = _split_dollar_rows(validation)
    if filtered is None:
        return None
    notes, issues, partial = validation_groups(filtered, row_maps, sheets, record_schema=True)
    if issues or partial:
        return None
    if any(note["level"] != "record" or "row" not in note for note in notes):
        return None
    markers = {"[PRESENT]"}
    if any(value in markers for note in notes for value in note["values"].values()):
        return None  # schema-assertion notes stay on the annotation-driven paths
    notes = _attach_dollar_values(notes, filtered, dollar)
    if notes is None:
        return None

    # Operation sources resolve through the whole inventory — a dataset the
    # Scope excludes as a target still supplies operations.
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if any(name not in tables for name in applicable):
        return None
    documents = _library_documents(references)
    if documents is not None:
        ig, model = documents
    else:
        ig, model = _ig_document(references), None
    ct = None
    if any(isinstance(operation, dict) and operation.get("operator") == "get_codelist_attributes"
           for operation in operations):
        ct = _ct_context(sheets, references)
    findings = {}
    outcomes = {}
    for name in applicable:
        domain = metadata[name].get("domain")
        evaluated = orthogonal_target_evaluation(check, operations, name, tables, metadata, ig, ct, model, references)
        if evaluated is None:
            return None
        states, rowspace = evaluated
        failing = sorted(row for row, state in enumerate(states, 1) if state is True)
        outcomes[name] = "fail" if failing else "skip" if None in states else "pass"
        annotated = sorted({note["row"] for note in notes if note["table"] == name})
        if notes and failing != annotated:
            # An annotated workbook states the author's complete expectation:
            # every applicable table must match it exactly, a silent table
            # included.  Without any annotations the fully independent
            # evaluation stands alone as the expectation.
            return None
        if not failing:
            continue
        rows = []
        expanded = [_expand(key, domain) for key in outputs]
        if len(set(expanded)) != len(expanded):
            return None
        for position in failing:
            values = {}
            for key in expanded:
                if key in rowspace.columns:
                    values[key] = rowspace.columns[key].values[position - 1]
                elif not key.startswith("$"):
                    values[key] = "Not in dataset"
                else:
                    return None
            rows.append({"row_number": position, "values": values})
        projected = {item["row_number"]: item["values"] for item in rows}
        for note in notes:
            if note["table"] != name:
                continue
            row_values = projected.get(note["row"], {})
            for key, annotated in note["values"].items():
                if annotated in (None, ""):
                    continue
                if key not in row_values:
                    return None
                actual = row_values[key]
                if annotated == "[ABSENT]":
                    if actual == "Not in dataset" and key not in rowspace.columns:
                        continue
                    return None
                if json_list_agrees(key, annotated, actual):
                    continue
                if isinstance(actual, list) and key.startswith("$"):
                    # The author writes a bare scalar for a singleton result
                    # list; anything longer has no unambiguous scalar form.
                    if len(actual) == 1 and equal(annotated, actual[0]):
                        continue
                    return None
                numeric_text = (key.startswith("$") and isinstance(actual, str)
                                and type(annotated) is not bool
                                and isinstance(annotated, (int, float, Decimal))
                                and str(annotated) == actual)
                if not (equal(annotated, actual) or numeric_text
                        or source_number_agrees(note, key, annotated, actual, sheets, row_maps)):
                    return None
        findings[name] = rows
    if not findings:
        return None
    return findings, outcomes


def _child_spec_applies(spec, name, metadata, kinds):
    """Whether one child match spec selects the target dataset — None when
    the kind or domain evidence needed to decide is missing."""
    selector = spec.get("Name")
    if selector == "SUPP--":
        return kinds.get(name) == "supplemental" if kinds.get(name) is not None else None
    domain = metadata[name].get("domain")
    if not isinstance(domain, str):
        return None
    return domain == selector


def orthogonal_record_outcomes(rule, sheets, metadata, applicable, references=None):
    """Independent three-valued outcomes for an unmatched or child-matched row-level check.

    Returns ``(outcomes, positions)`` with one entry per applicable
    dataset the evaluation supports — ``outcomes[name]`` is ``fail``,
    ``skip``, or ``pass`` and ``positions[name]`` lists the decisively
    failing one-based rows.  Datasets the evaluation does not support
    are absent from both.  A child-matched target no spec selects
    abstains as well.  None when the rule shape is not independently
    evaluable at all.
    """
    if (rule.get("Rule Type") != "Record Data"
            or rule.get("Sensitivity") not in ("Record", "Dataset", "Group")
            or not isinstance(rule.get("Check"), dict)):
        return None
    matches = rule.get("Match Datasets")
    child = False
    if matches:
        if (isinstance(matches, list) and matches and all(
                isinstance(spec, dict) and spec.get("Child") is True
                and spec.get("Name") in ("SUPP--", "CO", "RELREC") for spec in matches)):
            child = True
        else:
            return None
    operations = rule.get("Operations") or []
    if not isinstance(operations, list):
        return None
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if any(name not in tables for name in applicable):
        return None
    kinds = {}
    if child:
        kinds = {
            name: (metadata[name].get("derived_attributes") or {}).get("dataset_kind", {}).get("value")
            for name in applicable
        }
    documents = _library_documents(references)
    if documents is not None:
        ig, model = documents
    else:
        ig, model = _ig_document(references), None
    ct = None
    if any(isinstance(operation, dict) and operation.get("operator") == "get_codelist_attributes"
           for operation in operations):
        ct = _ct_context(sheets, references)
    outcomes, positions = {}, {}
    for name in applicable:
        if child:
            applies = [_child_spec_applies(spec, name, metadata, kinds) for spec in matches]
            if not any(decision is True for decision in applies):
                continue  # unselected or undecidable targets abstain
        states = orthogonal_target_states(rule["Check"], operations, name, tables, metadata, ig, ct, model, references)
        if states is None:
            continue
        failing = [row for row, state in enumerate(states, 1) if state is True]
        if failing:
            positions[name] = failing
        outcomes[name] = "fail" if failing else "skip" if None in states else "pass"
    return outcomes, positions


def variable_metadata_rowspace(table, library_lookup=None):
    """The schema row space of a physical table: one row per variable.

    Rows are schema fields in worksheet column order — the ordinal upstream
    reports as the finding position.  Columns are the plain `Variable
    Metadata Check` projection: ``variable_name``, ``variable_order_number``
    (1-based), and ``variable_label`` (null when the worksheet declares no
    label).  With a Library lookup, the row space carries the submitted
    `Char`/`Num` reading and the engine's left-joined Library projection.
    """
    names = list(table.column_names)
    labels = []
    data_types = []
    for index in range(len(names)):
        field = table.schema.field(index)
        field_meta = field.metadata or {}
        raw = field_meta.get(b"label")
        labels.append(raw.decode() if isinstance(raw, bytes) else None)
        data_types.append("Char" if type_class(field.type) == TEXT else
                          "Num" if type_class(field.type) in (INT, FLOAT) else None)
    columns = {
        "variable_name": Column(names, TEXT),
        "variable_order_number": Column(list(range(1, len(names) + 1)), INT),
        "variable_label": Column(labels, TEXT),
    }
    if library_lookup is not None:
        looked = [library_lookup(name) for name in names]
        def text_or_none(key):
            return [item.get(key) if item else None for item in looked]
        ordinals = []
        for item in looked:
            raw = item.get("ordinal") if item else None
            try:
                ordinals.append(int(raw) if raw is not None else None)
            except (TypeError, ValueError):
                ordinals.append(None)
        columns.update({
            "variable_data_type": Column(data_types, TEXT),
            "library_variable_name": Column([name if item else None for name, item in zip(names, looked)], TEXT),
            "library_variable_label": Column(text_or_none("label"), TEXT),
            "library_variable_data_type": Column(text_or_none("simpleDatatype"), TEXT),
            "library_variable_role": Column(text_or_none("role"), TEXT),
            "library_variable_core": Column(text_or_none("core"), TEXT),
            "library_variable_order_number": Column(ordinals, INT),
        })
    elif any(name in ("variable_data_type",) for name in names):
        pass
    else:
        columns["variable_data_type"] = Column(data_types, TEXT)
    return RowSpace(columns, len(names))




def _schema_variable_notes(validation):
    """Validation annotations grouped by error group for schema-variable checks.

    Upstream uses the row-number cell inconsistently across the columns of
    one schema finding and sometimes leaves absent library values blank;
    neither is value evidence.  The variable identity and nonblank values
    are the reliable annotation contract, so grouping intentionally does
    not compare those row-number cells.
    """
    if not validation:
        return []
    headers = {text: col for col, text in validation.get(1, {}).items()}
    required = ("Error group", "Sheet", "Error level", "Variable", "Error value")
    if not set(required) <= headers.keys():
        return None
    groups = {}
    order = []
    for number, row in sorted(validation.items()):
        if number == 1:
            continue
        group = row.get(headers["Error group"])
        table = row.get(headers["Sheet"])
        level = row.get(headers["Error level"])
        variable = row.get(headers["Variable"])
        value = row.get(headers["Error value"])
        if all(item in (None, "") for item in (group, table, level, variable, value)):
            continue
        level_text = str(level).strip().lower()
        if (group in (None, "") or not isinstance(table, str)
                or level_text not in ("variable", "dataset")
                or not isinstance(variable, str) or not variable):
            return None
        key = (table, group)
        if key not in groups:
            groups[key] = {"level": level_text, "table": table, "values": {}}
            order.append(key)
        if value not in (None, ""):
            if variable in groups[key]["values"] and groups[key]["values"][variable] != value:
                return None
            groups[key]["values"][variable] = value
    return [groups[key] for key in order]

def _dataset_collection_notes(validation):
    """Raw Dataset annotations for schema-collection outputs.

    Repeated rows for one `$` output are separate list members upstream,
    not conflicting values for one scalar cell, so the generic grouping
    cannot represent them.
    """
    if not validation:
        return []
    headers = {text: col for col, text in validation.get(1, {}).items()}
    required = ("Sheet", "Error level", "Variable", "Error value")
    if not set(required) <= headers.keys():
        return None
    grouped = {}
    order = []
    for number, row in sorted(validation.items()):
        if number == 1:
            continue
        table = row.get(headers["Sheet"])
        level = row.get(headers["Error level"])
        variable = row.get(headers["Variable"])
        value = row.get(headers["Error value"])
        if all(item in (None, "") for item in (table, level, variable, value)):
            continue
        if (not isinstance(table, str) or str(level).strip().lower() != "dataset"
                or not isinstance(variable, str) or not variable):
            return None
        key = (table, variable)
        if key not in grouped:
            grouped[key] = []
            order.append(key)
        if value not in (None, ""):
            grouped[key].append(str(value))
    by_table = {}
    for (table, variable), values in grouped.items():
        note = by_table.setdefault(table, {"level": "dataset", "table": table, "values": {}})
        note["values"][variable] = values
    return list(by_table.values())

def _variable_note_value(value):
    return None if value == "null" else value


def variable_metadata_expectation(rule, sheets, validation, row_maps, metadata, applicable,
                                  references=None):
    """Independent findings for a plain `Variable Metadata Check`.

    The evaluated rows are schema variables, not data records: positions
    are 1-based worksheet column ordinals, and the workbook's Variable-level
    annotations are matched by value alone — their `Row num` cell is not
    reliable evidence across fixtures (ordinal in some, the worksheet label
    row or `N/A` in others).  Every failing variable must carry exactly one
    annotation group whose values agree; conflicting evidence is reported
    back as a conflict string rather than silently absorbed.
    """
    if (rule.get("Rule Type") not in ("Variable Metadata Check", "Variable Metadata Check against Library Metadata")
            or rule.get("Sensitivity") not in ("Record", "Dataset")
            or rule.get("Match Datasets") or rule.get("Grouping_Variables")):
        return None
    outputs = rule.get("Outcome", {}).get("Output Variables", [])
    check = rule.get("Check")
    if (not isinstance(outputs, list) or not outputs
            or not all(isinstance(key, str) and key for key in outputs)
            or len(set(outputs)) != len(outputs) or not isinstance(check, dict)):
        return None
    operations = rule.get("Operations") or []
    if not isinstance(operations, list):
        return None
    tables = {name: dataset_table(sheets, name, None) for name in metadata if name in sheets}
    if any(name not in tables for name in applicable):
        return None
    ig = model = None
    library_ops = {
        "get_model_column_order", "get_parent_model_column_order", "expected_variables",
        "required_variables", "get_column_order_from_library", "get_model_filtered_variables",
        "domain_is_custom",
    }
    needs_library = (rule.get("Rule Type") == "Variable Metadata Check against Library Metadata"
                     or any(isinstance(operation, dict) and operation.get("operator") in library_ops
                            for operation in operations))
    if needs_library:
        documents = _library_documents(references)
        if documents is None:
            return None
        ig, model = documents
    collection_dataset = (rule.get("Sensitivity") == "Dataset"
                          and any(key.startswith("$") for key in outputs))
    if collection_dataset:
        notes = _dataset_collection_notes(validation)
        if notes is None:
            return None
    else:
        notes = _schema_variable_notes(validation)
        if notes is None:
            return None
    allowed_levels = {"variable"} if rule.get("Sensitivity") == "Record" else {"variable", "dataset"}
    if any(note["level"] not in allowed_levels for note in notes):
        return None
    findings = {}
    positions = {}
    for name in applicable:
        table = tables[name]
        if len(set(table.column_names)) != len(table.column_names):
            return None
        domain = metadata[name].get("domain")
        bindings = evaluate_operations(operations, name, tables, metadata, ig=ig, model=model)
        if bindings is None:
            return None
        library_lookup = None
        if rule.get("Rule Type") == "Variable Metadata Check against Library Metadata":
            library_lookup = _library_variable_lookup_any(
                ig, model, domain, metadata[name].get("class"))
        rowspace = variable_metadata_rowspace(table, library_lookup)
        if bindings:
            projected = operation_columns(bindings, rowspace.num_rows)
            if projected is None:
                return None
            rowspace = rowspace.with_columns(projected)
        states = check_rowspace_states(check, domain, rowspace)
        if states is None or any(state is None for state in states):
            return None
        failing = sorted(row for row, state in enumerate(states, 1) if state is True)
        rows = []
        for position in failing:
            values = {}
            for key in outputs:
                if key in rowspace.columns:
                    values[key] = rowspace.columns[key].values[position - 1]
                else:
                    return None
            variable = rowspace.columns["variable_name"].values[position - 1]
            rows.append({"variable_name": variable, "variable_order_number": position,
                         "values": values})
            positions[name, variable] = (position, rows[-1]["values"], rowspace)
        if rows:
            findings[name] = rows
    if rule.get("Sensitivity") == "Dataset" and any(key.startswith("$") for key in outputs):
        # Dataset-level collection findings are annotated once per output, not
        # once per schema variable.  Upstream often truncates long lists or
        # repeats merged cells, so the notes establish location and weakly
        # agree with the independently computed list rather than attributing
        # individual variables.
        if set(note["table"] for note in notes) != set(findings):
            return None
        for note in notes:
            rows = findings.get(note["table"], [])
            if not rows:
                return None
            projected = rows[0]["values"]
            for key, raw in note["values"].items():
                if key not in projected or raw in (None, "", []):
                    continue
                actual = projected[key]
                if isinstance(actual, list):
                    if isinstance(raw, list):
                        members = [piece.strip() for item in raw for piece in re.split(r"[;,]", str(item))
                                   if piece.strip()]
                        if members and members[-1] == "...":
                            prefix = members[:-1]
                            agrees = actual[:len(prefix)] == prefix and len(actual) > len(prefix)
                        else:
                            agrees = set(members) == set(actual)
                    else:
                        text = str(raw)
                        if text.endswith("..."):
                            prefix = [item.strip() for item in re.split(r"[;,]", text[:-3]) if item.strip()]
                            agrees = (actual[:len(prefix)] == prefix and len(actual) > len(prefix)
                                      if prefix else bool(actual))
                        else:
                            pieces = [item.strip() for item in re.split(r"[;,]", text) if item.strip()]
                            agrees = (text in actual or json_list_agrees(key, raw, actual)
                                      or (pieces and set(pieces) == set(actual)))
                else:
                    agrees = equal(raw, actual)
                if not agrees:
                    return None
        if rule.get("Sensitivity") == "Dataset":
            files = list(metadata)
            findings = {
                name: [{"failing_row_numbers": [], "values": {
                    key: {"value": rows[0]["values"][key], "source_input_index": files.index(name)}
                    for key in outputs
                }}]
                for name, rows in findings.items()
            }
        return findings, ""

    # Annotations cross-check the independent evaluation: every group
    # must attribute to exactly one failing variable by complete value
    # agreement, and every failing variable must be covered.  A note that
    # attributes nowhere — a value contradiction or a variable the
    # independent evaluation does not fail — means the author's evidence
    # cannot be confirmed and the comparison abstains.
    seen = set()
    for note in notes:
        table = note["table"]
        candidates = []
        for (candidate_table, variable), (position, values, rowspace) in positions.items():
            if candidate_table != table or (table, variable) in seen:
                continue
            agreement = True
            for key, raw in note["values"].items():
                annotated = _variable_note_value(raw)
                if key in values:
                    actual = values[key]
                elif key in rowspace.columns:
                    actual = rowspace.columns[key].values[position - 1]
                else:
                    agreement = False
                    break
                if isinstance(actual, list) and len(actual) == 1 and equal(annotated, actual[0]):
                    pass
                elif not equal(annotated, actual):
                    agreement = False
                    break
            if agreement:
                candidates.append(variable)
        if len(candidates) != 1:
            return None
        seen.add((table, candidates[0]))
    expected_keys = {(name, row["variable_name"]) for name, rows in findings.items() for row in rows}
    if seen != expected_keys:
        return None
    if not findings:
        return None
    if rule.get("Sensitivity") == "Dataset":
        if any(key.startswith("$") for key in outputs):
            files = list(metadata)
            findings = {
                name: [{"failing_row_numbers": [], "values": {
                    key: {"value": rows[0]["values"][key], "source_input_index": files.index(name)}
                    for key in outputs
                }}]
                for name, rows in findings.items()
            }
        else:
            findings = {name: [{"failing_row_numbers": [], "values": {}, "variable_findings": rows}]
                        for name, rows in findings.items()}
    return findings, ""
