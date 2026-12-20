"""Read the fixed core-contributor case inputs; never consult expected results."""

import csv
import io
import json
import re
from dataclasses import dataclass
from decimal import InvalidOperation
from functools import cache
from hashlib import sha256
from pathlib import Path
from xml.etree.ElementTree import ParseError
from zipfile import BadZipFile

import pyarrow as pa
import yaml

from published_workbook import dataset_rows, dataset_table, workbook
from core_rs import (
    CtMetadata, DefineMetadata, ExternalDictionary, LibraryMetadata, ReferenceData,
    ScopeContext, StfMetadata, _evaluate_rule_with_match_origins,
)
from published_replacements import stage_case


REFERENCE_TABLE_DIR = Path(__file__).resolve().parents[1] / "tests/fixtures/published_reference_tables"
REFERENCE_TABLE_SOURCE = "CDISC CORE rules engine helper tables (MIT, bundled in tests/fixtures/published_reference_tables)"


DISTRIBUTIONS = {
    "unii": ("10Apr2026", ("UNII_Records_10Apr2026.txt",)),
    "medrt": ("April 2026", ("MEDRT.txt", "MEDRT_Release_Notes.txt")),
    "snomed": ("20990101", (
        "sct2_Description_Full-en_INT_20990101.txt",
        "sct2_TextDefinition_Full-en_INT_20990101.txt",
    )),
    "loinc": ("2.82", ("Loinc.csv", "Loinc_2.82_DifferenceReport.pdf")),
}
LICENSED_DISTRIBUTIONS = {
    "meddra": (
        "MedDRA 29.0", "29.0", "meddra_release.asc",
        {
            "002008": ("llt.asc",), "002009": ("llt.asc",),
            "002010": ("pt.asc",), "002011": ("hlt.asc",),
            "002012": ("hlgt.asc",), "002013": ("hlt.asc",),
            "002014": ("hlgt.asc",), "002015": ("pt.asc",),
            "002031": ("soc.asc",), "002047": ("soc.asc",),
            "002073": ("soc.asc",), "002074": ("soc.asc",),
        },
    ),
    "whodrug": (
        "WHODrug GLOBAL C3 20220301", "20220301", "Version.csv",
        {"002052": ("ATC.csv",), "002092": ("ATC.csv",), "002103": ("ATC.csv", "ThG.csv", "MP.csv")},
    ),
}
PINNED_SHA256 = {
    "UNII_Records_10Apr2026.txt": "e8a3874ad6ea2c3fecec1227694c27df7f2de2ccaac5143907d7d3cb4f2c9d1a",
    "MEDRT.txt": "47f2e22c8795e882ad6d067dc4e1bc2635b3f548639e8368cf2e420e11051eef",
    "MEDRT_Release_Notes.txt": "0f7c296bbf4e5658adafda27651b00b8bc0ffc22bec45540e0c023452947783a",
    "sct2_Description_Full-en_INT_20990101.txt": "e8b3e53e0c5b1b6232472ce01b9c0aeb458c3281326d99444fa1aa38b6d451d0",
    "sct2_TextDefinition_Full-en_INT_20990101.txt": "c043e13492817c2bf5cac9c8b0225473ff7b5d6b22fb32ef007179d2c4fad596",
    "Loinc.csv": "c1960905cbf9d84301e00058572fcea8fc157a41cbc728a72b585b0ab369f3bb",
    "Loinc_2.82_DifferenceReport.pdf": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
}


@cache
def load_reference_table(path):
    rows = json.loads(read_text(path))
    if not isinstance(rows, list) or not rows or not isinstance(rows[0], dict) or not rows[0]:
        raise ValueError("expected a nonempty JSON array of reference records")
    columns = list(rows[0])
    expected = set(columns)
    for row in rows:
        if (not isinstance(row, dict) or row.keys() != expected
                or any(value is not None and not isinstance(value, str) for value in row.values())):
            raise ValueError("reference records must declare the same text columns")
    schema = pa.schema([(name, pa.string()) for name in columns])
    return pa.Table.from_pylist(rows, schema=schema)


@dataclass(frozen=True)
class Case:
    directory: Path
    rule_id: str
    polarity: str

    @property
    def id(self):
        return f"{self.rule_id}/{self.polarity}/{self.directory.name}"


def discover(root):
    if not root.is_dir():
        raise ValueError(f"fixture directory does not exist: {root}")
    return [
        Case(case, rule.name, polarity)
        for rule in sorted(root.iterdir())
        if rule.is_dir() and re.fullmatch(r"CORE-\d{6}", rule.name)
        for polarity in ("negative", "positive")
        if (rule / polarity).is_dir()
        for case in sorted((rule / polarity).iterdir())
        if case.is_dir() and re.fullmatch(r"\d+", case.name)
    ]


def read_text(path):
    return path.read_text(encoding="utf-8-sig")


def one_file(paths, label):
    candidates = sorted(paths)
    if len(candidates) != 1:
        names = ", ".join(path.name for path in candidates) or "none"
        raise ValueError(f"{label}: need exactly one file, found {names}")
    return candidates[0]


def declarations(sheets):
    rows = sheets["Datasets"]
    header = {value: col for col, value in rows[1].items()}
    entries = []
    names = set()
    for row_num, row in sorted(rows.items()):
        name = row.get(header["Filename"])
        if row_num == 1 or name in (None, ""):
            continue
        if not isinstance(name, str) or name in names:
            raise ValueError(f"Datasets row {row_num}: invalid or repeated filename {name!r}")
        names.add(name)
        entries.append((name, {label: row.get(col) for label, col in header.items() if label}))
    return entries


def _class_map(document):
    return {dataset["name"].upper(): cls["name"].replace("-", " ").upper()
            for cls in document["classes"] for dataset in cls.get("datasets", [])}


@cache
def _class_map_from_file(path):
    return _class_map(json.loads(read_text(Path(path))))


def _linked_model_classes(supplied, ig):
    if not ig:
        return {}
    prefix = "-".join(ig)
    for ref in supplied:
        if (ref["id"] == prefix or ref["id"].startswith(prefix + "-")) and len(ref["files"]) == 2:
            path = Path(ref["files"][1])
            return {name: (cls, path.stem) for name, cls in _class_map_from_file(path).items()}
    return {}


@cache
def load_ig(directory, product, version, *, substandard=None):
    name = (
        f"{product}-{version}"
        if substandard is None
        else f"{product}-{version}-{substandard}"
    )
    path = directory / f"{name}.json"
    text = read_text(path)
    obj = json.loads(text)
    model_link = obj.get("_links", {}).get("model", {}).get("href", "")
    segments = model_link.rstrip("/").split("/")
    model = directory / ("-".join(segments[-2:]) + ".json")
    used = [str(path)]
    model_text = None
    if model_link and model.is_file():
        model_text = read_text(model)
        used.append(str(model))
    library = LibraryMetadata.from_json(
        product if substandard is None else f"{product}/{substandard}",
        version,
        text,
        model_json=model_text,
    )
    classes = _class_map(obj)
    return library, classes, used


def _ct_directories(directories):
    if directories is None:
        return None
    if isinstance(directories, (list, tuple)):
        return tuple(directories)
    return (directories,)


def load_ct(directories, package):
    """Load one CT body from the first supplied directory containing it."""
    normalized = _ct_directories(directories)
    if not normalized:
        raise ValueError("provide --ct-dir")
    return _load_ct_normalized(normalized, package)


@cache
def _load_ct_normalized(directories, package):
    missing = []
    for directory in directories:
        path = directory / f"{package}.json"
        if not path.is_file():
            missing.append(str(path))
            continue
        return CtMetadata.from_json(package, read_text(path)), str(path)
    raise ValueError(f"{package}.json not found in {', '.join(missing)}")


@cache
def load_ct_catalog(path):
    raw = path.read_bytes()
    data = json.loads(raw.decode("utf-8-sig"))
    if not isinstance(data, dict):
        raise ValueError("CT catalog must be a JSON object")
    source, ids = data.get("source"), data.get("package_ids")
    if not isinstance(source, str) or not source.strip():
        raise ValueError("CT catalog requires a non-blank source")
    if not isinstance(ids, list) or not ids or not all(isinstance(item, str) for item in ids):
        raise ValueError("CT catalog requires a non-empty package_ids list of strings")
    ReferenceData(ct_catalog=ids)  # Validate package IDs with the engine's parser.
    return tuple(ids), source, sha256(raw).hexdigest()


def supplied_dictionary(family, directory):
    label, _expected_version, version_file, rules = LICENSED_DISTRIBUTIONS[family]
    flag = f"--{family}-dir"
    if directory is None:
        return None, dict.fromkeys(rules, f"{label} required; supply {flag}")
    if not directory.is_dir():
        raise ValueError(f"{flag}: not a directory: {directory}")
    if not (directory / version_file).is_file():
        return None, dict.fromkeys(rules, f"{label} missing {version_file} in {directory}")

    missing_by_rule = {
        rule: missing
        for rule, names in rules.items()
        if (missing := [name for name in names if not (directory / name).is_file()])
    }
    blocked = {
        rule: f"{label} missing {', '.join(names)} in {directory}"
        for rule, names in missing_by_rule.items()
    }
    version_data = (directory / version_file).read_bytes()
    if family == "whodrug":
        rows = csv.reader(io.StringIO(version_data.decode("utf-8-sig"), newline=""))
        fields = next((row for row in rows if row), [])
        if not fields or fields[0].split()[:3] != ["WHODRUG", "GLOBAL", "C3"]:
            raise ValueError(f"{flag}: {version_file} must describe WHODrug GLOBAL C3")
    names = sorted({name for names in rules.values() for name in names if (directory / name).is_file()})
    if family == "whodrug" and "ATC.csv" not in names:
        return None, blocked
    dictionary = ExternalDictionary.from_files(
        family,
        [(version_file, version_data), *((name, (directory / name).read_bytes()) for name in names)],
    )
    return dictionary, blocked


@cache
def load_dictionary(root, family, directory):
    if family in LICENSED_DISTRIBUTIONS:
        dictionary, blocked = supplied_dictionary(family, directory)
        _, expected_version, version_file, rules = LICENSED_DISTRIBUTIONS[family]
        paths = [str(directory / name) for name in sorted(
            {version_file, *(name for group in rules.values() for name in group)}
        ) if directory is not None and (directory / name).is_file()]
        version = dictionary.version if dictionary is not None else expected_version
        return dictionary, blocked, version, paths
    version, names = DISTRIBUTIONS[family]
    paths = [root.parent / "dummy_ex_dicts" / family / name for name in names]
    files = [(path.name, path.read_bytes()) for path in paths]
    for name, body in files:
        if sha256(body).hexdigest() != PINNED_SHA256[name]:
            raise ValueError(f"{name}: digest does not match the pinned distribution")
    dictionary = ExternalDictionary.from_files(family, files)
    if dictionary.version != version:
        raise ValueError(f"{family}: expected {version}, got {dictionary.version}")
    return dictionary, {}, version, [str(path) for path in paths]


# The pinned workbooks confirmed to exercise only the WHO ATC index
# B01AC classification — the synthetic C3-layout dictionary is built
# from that public entry, never from a licensed release.
ATC_FIXTURE_WORKBOOKS = {
    "CORE-002052/negative/01": "0efc7f1999f16d7b826054f258b914078524d52cc68ccd60d22553b41d1d5c3c",
    "CORE-002052/positive/01": "5ca31c6729d2e6661df720d7333c22b3fcacc269036ac4609929ef07c5259d5f",
    "CORE-002052/positive/02": "2f5f9f179f44d812d335ff204f99cb9b1058ce0adffe2f132a30537c01d21280",
    "CORE-002092/negative/01": "e9fcba398ce1f04f6b620d19d790fe399cdd375827cebc050dc2207df0cf2423",
    "CORE-002092/positive/01": "d7cc8edef272a163bec45fd3fecd0752e24d4496b612887f0c5ede887b53f1d0",
}
ATC_FIXTURE_SOURCE = "https://atcddd.fhi.no/atc_ddd_index/?code=B01AC"
ATC_FIXTURE_FILES = (
    ("Version.csv", b'"WHODRUG GLOBAL C3 January 1, 2099",SYNTHETIC\n'),
    ("ATC.csv", b"B01AC,4,Platelet aggregation inhibitors excl. heparin\n"),
)


@cache
def atc_fixture_dictionary():
    return ExternalDictionary.from_files("whodrug", list(ATC_FIXTURE_FILES))


def _reference_nodes(root):
    pending, seen = [root], set()
    while pending:
        node = pending.pop()
        if id(node) in seen:
            continue
        seen.add(id(node))
        if isinstance(node, list):
            pending.extend(reversed(node))
        elif isinstance(node, dict):
            if isinstance(node.get("operator"), str):
                yield node
            pending.extend(node.get(key) for key in ("not", "any", "all"))


def references(case, sheets, options, *, record=None, rule=None):
    nodes = []
    if isinstance(rule, dict):
        nodes = [*_reference_nodes(rule.get("Check")), *_reference_nodes(rule.get("Operations"))]
    supplied, notes, kwargs, classes = [], [], {}, {}
    table_names = {domain for node in nodes if isinstance(domain := node.get("domain"), str)}
    if table_names:
        for path in sorted(REFERENCE_TABLE_DIR.glob("*.json")):
            if path.stem not in table_names:
                continue
            try:
                table = load_reference_table(path)
            except (OSError, ValueError) as error:
                notes.append(f"{path.stem}: {error}")
            else:
                kwargs.setdefault("tables", {})[path.stem] = table
                supplied.append({
                    "id": path.stem, "kind": "reference_table", "source": REFERENCE_TABLE_SOURCE,
                    "files": [str(path)],
                })
    library_rows = sheets.get("Library", {})
    headers = {label: col for col, label in library_rows.get(1, {}).items()}
    ig = None
    selection, packages = [], []
    for index, row in sorted(library_rows.items()):
        product = row.get(headers.get("Product"))
        version = row.get(headers.get("Version"))
        if index == 1 or not product:
            continue
        product = str(product).strip().lower()
        version = str(version).strip().replace(".", "-")
        if not re.fullmatch(r"[a-z][a-z0-9]*", product) or not re.fullmatch(r"\d+(?:-\d+)+", version):
            notes.append(f"Library row {index}: invalid product/version {product!r}/{version!r}")
            continue
        if product.endswith("ct"):
            package = f"{product}-{version}"
            if not re.fullmatch(r"[a-z]+ct-\d{4}-\d{2}-\d{2}", package):
                notes.append(f"invalid CT package id in Library: {package}")
                continue
            if package in selection:
                continue
            selection.append(package)
            try:
                if options.ct_dir is None:
                    raise ValueError("provide --ct-dir")
                ct, path = load_ct(options.ct_dir, package)
                packages.append(ct)
                supplied.append({"id": package, "files": [path]})
            except (OSError, ValueError) as error:
                notes.append(f"{package}: {error}")
        else:
            if index != 2:
                notes.append(
                    f"Library row {index}: ignored non-CT entry {product}-{version}; "
                    "the fixture IG is in row 2"
                )
                continue
            ig = product, version
            substandard = None
            if product == "tig":
                raw = row.get(headers.get("Substandard"))
                kwargs["scope_context"] = ScopeContext.tig(raw)
                if isinstance(raw, str) and raw.strip().lower() in (
                    "sdtm", "send", "cdash", "adam"
                ):
                    substandard = raw.strip().lower()
            try:
                if options.library_dir is None:
                    raise ValueError("provide --library-dir")
                if product == "tig" and substandard is None:
                    raise ValueError("TIG Library row requires a recognized Substandard")
                if substandard is None:
                    kwargs["library"], classes, paths = load_ig(
                        options.library_dir, product, version
                    )
                else:
                    kwargs["library"], classes, paths = load_ig(
                        options.library_dir, product, version, substandard=substandard
                    )
                supplied_id = f"{product}-{version}-{substandard}" if substandard else f"{product}-{version}"
                supplied.append({"id": supplied_id, "files": paths})
            except (OSError, ValueError, KeyError, TypeError) as error:
                notes.append(f"{product}-{version}: {error}")
    if any(node["operator"] == "get_codelist_attributes" and node.get("version") == "TSVCDVER"
           for node in nodes):
        # A row-specific CT body is available for lookup, not for fallback selection.
        rows = sheets.get("ts.xpt", {}) if "Datasets" in sheets and any(
            name == "ts.xpt" for name, _ in declarations(sheets)
        ) else {}
        columns = {name: column for column, name in rows.get(1, {}).items()}
        if {"TSVCDREF", "TSVCDVER"} <= columns.keys():
            _, indices = dataset_rows(rows)
            seen = set(selection)
            for index in indices:
                row = rows[index]
                if row.get(columns["TSVCDREF"]) not in ("CDISC", "CDISC CT"):
                    continue
                version = row.get(columns["TSVCDVER"])
                if not isinstance(version, str) or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", version):
                    continue
                package = f"sdtmct-{version}"
                if package in seen:
                    continue
                seen.add(package)
                location = f"ts.xpt!{columns['TSVCDVER']}{index}"
                try:
                    if options.ct_dir is None:
                        raise ValueError("provide --ct-dir")
                    ct, path = load_ct(options.ct_dir, package)
                except (OSError, ValueError) as error:
                    notes.append(f"{location}: {package}: {error}")
                else:
                    packages.append(ct)
                    supplied.append({"id": package, "files": [path], "source": location})
    if packages or selection:
        kwargs["ct_packages"] = packages
    if selection:
        kwargs["selected_ct_packages"] = selection
    if (path := getattr(options, "ct_catalog", None)) is not None:
        try:
            ids, source, digest = load_ct_catalog(path)
        except (OSError, ValueError) as error:
            notes.append(f"CT package ID catalog {path}: {error}")
        else:
            kwargs["ct_catalog"] = list(ids)
            supplied.append({
                "id": "ct-package-id-catalog", "kind": "ct_catalog", "files": [str(path)],
                "source": source, "sha256": digest,
            })
    for family in (*DISTRIBUTIONS, *LICENSED_DISTRIBUTIONS):
        consumers = [node for node in nodes
                     if re.fullmatch(rf"is_(?:not_)?valid_{family}_(?:term|code|level)_reference",
                                     node["operator"])
                     or (node["operator"] == "get_external_dictionary_version"
                         and node.get("external_dictionary_type") == family)]
        if not consumers:
            continue
        directory = getattr(options, f"{family}_dir", None)
        if family == "whodrug" and directory is None and record is not None:
            digest = ATC_FIXTURE_WORKBOOKS.get(case.id)
            if digest and sha256(
                Path(record["workbook"]).read_bytes()
            ).hexdigest() == digest:
                kwargs.setdefault("external_dictionaries", []).append(atc_fixture_dictionary())
                supplied.append({
                    "id": "whodrug-synthetic-c3-atc-b01ac", "kind": "synthetic",
                    "files": [name for name, _ in ATC_FIXTURE_FILES],
                    "source": ATC_FIXTURE_SOURCE,
                    "reason": "Use the public ATC code and label in C3 layout to "
                              "exercise class lookup; not a licensed release",
                })
                continue
        try:
            dictionary, blocked, version, paths = load_dictionary(
                options.root, family, directory,
            )
            required = set()
            if family == "meddra":
                required = {f"{str(node['filter_value']).lower()}.asc" for node in consumers
                            if node.get("filter_attribute") == "term_type"
                            and node.get("filter_value") in ("LLT", "PT", "HLT", "HLGT", "SOC")}
            elif family == "whodrug" and any(
                node["operator"].endswith("_term_reference") for node in consumers
            ):
                required = {"ThG.csv", "MP.csv"}
            missing = required - {Path(path).name for path in paths}
            if dictionary is None and blocked:
                notes.append(next(iter(blocked.values())))
            elif missing:
                notes.append(f"{family}-{version} missing {', '.join(sorted(missing))}")
            elif dictionary is not None:
                kwargs.setdefault("external_dictionaries", []).append(dictionary)
                supplied.append({"id": f"{family}-{version}", "files": paths})
        except (OSError, ValueError) as error:
            notes.append(f"{family}: {error}")
    for name, parser in (("define", DefineMetadata), ("stf", StfMetadata)):
        path = case.directory / "data" / f"{name}.xml"
        if not path.is_file():
            continue
        kwargs[name] = parser.from_xml(read_text(path))
        supplied.append({"id": name, "files": [str(path)]})
    return ReferenceData(**kwargs), ig, classes, supplied, notes


def class_for(
    ig, classes, name, attrs, *, domain=None, dataset_kind=None, columns=(),
    model_classes=None,
):
    stem = Path(name).stem.upper()
    if attrs.get("Class"):
        return str(attrs["Class"]), "Datasets.Class"
    if stem in classes:
        return classes[stem], f"Library {ig[0]}-{ig[1]}"
    if stem.startswith(("SUPP", "SQ")) and "SUPPQUAL" in classes:
        return classes["SUPPQUAL"], f"Library {ig[0]}-{ig[1]} via SUPPQUAL"
    if domain in classes:
        return classes[domain], f"Library {ig[0]}-{ig[1]} via domain {domain}"
    if model_classes and (
        matched := next((key for key in (stem, domain) if key in model_classes), None)
    ) is not None:
        model_class, source = model_classes[matched]
        return model_class, f"Library linked model {source}"
    if (ig and ig[0] == "sdtmig" and classes and dataset_kind == "regular"
            and domain == stem and re.fullmatch(r"[A-Z][A-Z0-9]", stem)):
        topics = [(suffix, cls) for suffix, cls in (
            ("TERM", "EVENTS"), ("TRT", "INTERVENTIONS"), ("TESTCD", "FINDINGS"),
        ) if stem + suffix in columns]
        if len(topics) == 1:
            suffix, cls = topics[0]
            evidence = stem + suffix
            if cls == "FINDINGS" and stem + "OBJ" in columns:
                cls = "FINDINGS ABOUT"
                evidence += f", {stem}OBJ"
            return cls, f"SDTM topic columns: {evidence}"
    return None, None


def first_text(table, column):
    if table.num_rows and column in table.column_names:
        value = table[column][0].as_py()
        if isinstance(value, str) and re.fullmatch(r"[A-Z0-9]+", value):
            return value
    return None


NAMED_RELATIONSHIP_DATASETS = frozenset(
    ("APRELSPEC", "APRELSUB", "POOLDEF", "RELREC", "RELREF", "RELSPEC", "RELSUB", "SUPPQUAL")
)


_SUPPLEMENTAL_COLUMNS = {"STUDYID", "RDOMAIN", "IDVAR", "IDVARVAL", "QNAM", "QLABEL", "QVAL"}


def _supplemental_parent(table, name):
    prefix = "SUPP" if name.startswith("SUPP") else "SQ" if name.startswith("SQ") else None
    if prefix is None:
        return None
    parent = first_text(table, "RDOMAIN")
    if parent and re.fullmatch(r"[A-Z][A-Z0-9]", parent) and name == prefix + parent:
        return parent
    # Identify deliberately overlong names from the table, not a length limit the rule tests.
    if (parent and _SUPPLEMENTAL_COLUMNS <= set(table.column_names)
            and re.fullmatch(r"[A-Z][A-Z0-9]+", parent)
            and name.startswith(prefix + parent)
            and re.fullmatch(r"[A-Z0-9]*", name[len(prefix + parent):])
            and all(value == parent for value in table["RDOMAIN"].to_pylist())):
        return parent
    return None


def fixture_domain(table, attrs, classes):
    declared = attrs.get("Domain")
    if declared not in (None, ""):
        return str(declared), "Datasets.Domain"
    name = table.schema.metadata[b"name"].decode()
    first = first_text(table, "DOMAIN")
    if first:
        return first, "first data row DOMAIN"
    if name in NAMED_RELATIONSHIP_DATASETS:
        return name, "standard relationship dataset name"
    if name.startswith(("SUPP", "SQ")):
        if _supplemental_parent(table, name) is not None:
            return name, "supplemental dataset name verified by first data row RDOMAIN"
        return name, "supplemental dataset filename prefix"
    if re.fullmatch(r"[A-Z][A-Z0-9]", name):
        return name, "two-character filename fallback"
    return None, None


def fixture_dataset_attributes(table, *, domain=None):
    name = table.schema.metadata[b"name"].decode()

    if name.startswith(("SUPP", "SQ")):
        parent = _supplemental_parent(table, name)
        if parent is not None:
            return {"dataset_kind": "supplemental", "parent_domain": parent}
        return {"dataset_kind": "supplemental"}
    domain = domain or first_text(table, "DOMAIN")
    if name in ("APRELSPEC", "APRELSUB") and domain == name:
        return {"dataset_kind": "associated_persons", "parent_domain": name[2:]}
    if "APID" in table.column_names and name not in NAMED_RELATIONSHIP_DATASETS:
        match = re.fullmatch(r"AP([A-Z][A-Z0-9])([A-Z0-9]{0,2})", name)
        if match and domain in (match[1], "AP" + match[1]):
            kind = "associated_persons_split" if match[2] else "associated_persons"
            return {"dataset_kind": kind, "parent_domain": match[1]}
        is_split = bool(match and match[2] and domain != name)
        kind = "associated_persons_split" if is_split else "associated_persons"
        attributes = {"dataset_kind": kind}
        if match and domain != name:
            attributes["parent_domain"] = match[1]
        return attributes
    if domain == name:
        return {"dataset_kind": "regular"}
    if (domain and len(domain) == 2 and name.startswith(domain)
            and "APID" not in table.column_names
            and (len(name) in (3, 4)
                 or (first_text(table, "DOMAIN") == domain
                     and re.fullmatch(r"[A-Z0-9]+", name[len(domain):])
                     and {"STUDYID", "USUBJID"} <= set(table.column_names)
                     and all(value == domain for value in table["DOMAIN"].to_pylist())))):
        return {"dataset_kind": "split", "parent_domain": domain}
    return {}


def _edit_location(edit):
    if "location" in edit:
        return edit["location"]
    sheet = edit.get("sheet", "Validation")
    if "cell" in edit:
        return f"{sheet}!{edit['cell']}"
    if "row" in edit:
        return f"{sheet} row {edit['row']}"
    return "file"


def _replacement_note(application):
    entry = application.entry
    edits = entry.get("edits", [])
    if application.remove:
        location, before, after = "case data", "present", "removed from effective case"
    elif edits:
        location = ", ".join(dict.fromkeys(_edit_location(edit) for edit in edits))
        before = "upstream file"
        after = f"replacement file ({len(edits)} documented edits)"
    else:
        location, before, after = "file", "upstream file", "replacement file"
    note = {
        "path": str(application.original),
        "location": location,
        "before": before,
        "after": after,
        "reason": application.reason,
    }
    if application.replacement is not None:
        note["replacement"] = str(application.replacement)
    if len(edits) == 1:
        edit = edits[0]
        for key in ("line", "location", "before", "after", "delete"):
            if key in edit:
                note[key] = edit[key]
        if edit.get("delete") and "before" in edit:
            note["line_before"] = edit["before"]
    if "source" in entry:
        note["source"] = entry["source"]
    return note


def _record_replacement_applications(record, applications):
    for application in applications:
        note = _replacement_note(application)
        if application.kind == "rule" or application.effect == "rule":
            record["rule_correction"] = note
        elif application.effect == "assembly":
            record.setdefault("assembly_corrections", []).append(note)
        elif application.effect == "annotation":
            record["annotation_replacement"] = note
        else:
            record.setdefault("input_corrections", []).append(note)


def _audit_reference_paths(supplied, workspace):
    for reference in supplied:
        files = []
        for name in reference.get("files", []):
            path = Path(name)
            try:
                path.relative_to(workspace.effective_root)
            except ValueError:
                files.append(name)
            else:
                files.append(str(workspace.content_source(path)))
        reference["files"] = files


def run_case(case, options, *, effective_rule=None):
    record = {"case_id": case.id, "rule_id": case.rule_id, "execution": "input_missing"}
    sheets, row_maps = {}, {}
    stage = "input"
    try:
        replacements_dir = getattr(options, "replacements_dir", None)
        manifest_path = (
            Path(replacements_dir) / "manifest.json" if replacements_dir is not None else None
        )
        with stage_case(case, manifest_path=manifest_path) as workspace:
            effective_case = Case(workspace.case_directory, case.rule_id, case.polarity)
            _record_replacement_applications(record, workspace.applications)
            candidates = sorted((effective_case.directory / "data").glob("*.xlsx"))
            source = one_file(candidates, "workbook")
            record["workbook"] = str(workspace.original_path(source))
            sheets = workbook(source)
            rule_path = one_file(
                (p for p in workspace.rule_directory.iterdir() if p.suffix in (".yml", ".yaml")),
                "rule definition",
            )
            record["rule_source"] = str(workspace.original_path(rule_path))
            rule_text = read_text(rule_path)
            if effective_rule is not None:
                effective_rule.append(rule_text)
            stage = "references"
            effective_sheets = sheets
            try:
                rule = yaml.safe_load(rule_text)
            except (yaml.YAMLError, RecursionError):
                rule = None  # The Rust parser remains authoritative for rule diagnostics.
            refs, ig, classes, supplied, notes = references(
                effective_case, effective_sheets, options, record=record, rule=rule,
            )
            _audit_reference_paths(supplied, workspace)
            record.update(references=supplied, reference_notes=notes)
            stage = "input"
            entries = declarations(sheets)
            missing_sheets = [name for name, _ in entries if name not in sheets]
            if missing_sheets:
                raise ValueError(f"Datasets declares missing worksheets: {', '.join(missing_sheets)}")
            stage = "conversion"
            tables = []
            record["datasets"] = []
            model_classes = _linked_model_classes(supplied, ig)
            for name, attrs in entries:
                table = dataset_table(effective_sheets, name, None)
                domain, domain_source = fixture_domain(table, attrs, classes)
                derived = fixture_dataset_attributes(table, domain=domain)
                dataset_class, class_source = class_for(
                    ig,
                    classes,
                    name,
                    attrs,
                    domain=domain,
                    dataset_kind=attrs.get("Dataset Kind") or derived.get("dataset_kind"),
                    columns=table.column_names,
                    model_classes=model_classes,
                )
                metadata = dict(table.schema.metadata)
                for label, key in (("Dataset Kind", "dataset_kind"),
                                   ("Parent Domain", "parent_domain"), ("Label", "label")):
                    if attrs.get(label) not in (None, ""):
                        metadata[key.encode()] = str(attrs[label]).encode()
                metadata.pop(b"domain", None)
                if domain is not None:
                    metadata[b"domain"] = domain.encode()
                if dataset_class is not None:
                    metadata[b"dataset_class"] = dataset_class.encode()
                attribute_sources = {}
                for key, value in derived.items():
                    if (key == "parent_domain" and b"dataset_kind" in metadata
                            and metadata[b"dataset_kind"].decode() != derived["dataset_kind"]):
                        continue
                    if key.encode() not in metadata:
                        metadata[key.encode()] = value.encode()
                        attribute_sources[key] = (
                            "fixture metadata: filename and first data row (upstream rule guide)"
                        )
                tables.append(table.replace_schema_metadata(metadata))
                row_maps[name] = dataset_rows(sheets[name])[1]
                derived_attributes = {
                    key: {"value": metadata[key.encode()].decode(), "source": source}
                    for key, source in attribute_sources.items()
                }
                record["datasets"].append({
                    "file": name,
                    "domain": domain,
                    "domain_source": domain_source,
                    "class": dataset_class,
                    "class_source": class_source,
                    "derived_attributes": derived_attributes,
                })
            stage = "evaluation"
            evaluation, origins = _evaluate_rule_with_match_origins(
                rule_text, tables, references=refs
            )
            result = evaluation.to_dict()
            if origins:
                record["match_origins"] = origins
            record["result"] = result
            reports = [*result.get("reports", []),
                       *(result[key] for key in ("study", "define_presence") if result.get(key))]
            statuses = {result["status"], *(item["status"] for item in reports)}
            for status, label in (("error", "error"), ("unsupported", "unsupported"),
                                  ("incomplete", "input_or_reference_missing")):
                if status in statuses:
                    record["execution"] = label
                    break
            else:
                record["execution"] = "succeeded"
    except (OSError, ValueError, TypeError, KeyError, IndexError, AssertionError,
            InvalidOperation, ParseError, BadZipFile) as error:
        record["execution"] = {
            "input": "input_missing", "references": "input_or_reference_missing",
            "conversion": "input_error", "evaluation": "error",
        }[stage]
        record["diagnostic"] = {
            "stage": stage, "code": type(error).__name__, "message": str(error) or repr(error),
        }
    return record, sheets, row_maps
