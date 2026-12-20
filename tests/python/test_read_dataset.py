"""Python API: filesystem dataset reading through ``read_dataset``."""

import gzip
import json
import pathlib
import struct
import tempfile
import unittest

import pyarrow as pa

from core_rs import (
    DefineMetadata,
    LibraryMetadata,
    ReferenceData,
    evaluate_rule,
    read_dataset,
)


def fixed(text, length):
    data = str(text).encode("utf-8")
    assert len(data) <= length
    return data + b" " * (length - len(data))


def push_record(out, data):
    assert len(data) == 80
    out.extend(data)


def library_record():
    return (
        fixed("SAS", 8)
        + fixed("SAS", 8)
        + fixed("SASLIB", 8)
        + fixed("9.4", 8)
        + fixed("LINUX", 8)
        + fixed("", 24)
        + fixed("01JAN24:00:00:00", 16)
    )


def member_records(name, label):
    first = (
        fixed("SAS", 8)
        + fixed(name, 8)
        + fixed("SASDATA", 8)
        + fixed("9.4", 8)
        + fixed("LINUX", 8)
        + fixed("", 24)
        + fixed("01JAN24:00:00:00", 16)
    )
    second = (
        fixed("01JAN24:00:00:00", 16)
        + fixed("", 16)
        + fixed(label, 40)
        + fixed("    DATA", 8)
    )
    return first, second


def write_xpt(name, label, columns, rows):
    """Write the small single-member XPT v5 shape used by the reader tests.

    Numeric cells are IBM floating-point bit patterns; the constants in
    the tests are the SAS specification vectors also pinned by the Rust
    reader tests.
    """
    out = bytearray()
    push_record(
        out,
        b"HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    )
    push_record(out, library_record())
    push_record(out, fixed("01JAN24:00:00:00", 16) + fixed("", 64))
    push_record(
        out,
        b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000140  ",
    )
    push_record(
        out,
        b"HEADER RECORD*******DSCRPTR HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    )
    for record in member_records(name, label):
        push_record(out, record)
    header = bytearray(
        b"HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000"
    )
    header.extend(f"{len(columns):04d}".encode("ascii"))
    header.extend(b"00000000000000000000  ")
    push_record(out, bytes(header))

    position = 0
    namestrs = bytearray()
    for index, column in enumerate(columns):
        record = bytearray(140)
        record[0:2] = struct.pack(">h", 1 if column.get("numeric") else 2)
        record[4:6] = struct.pack(">h", column["length"])
        record[6:8] = struct.pack(">h", index + 1)
        record[8:16] = fixed(column["name"], 8)
        record[16:56] = fixed(column.get("label", ""), 40)
        record[84:88] = struct.pack(">i", position)
        position += column["length"]
        namestrs.extend(record)
    while len(namestrs) % 80:
        namestrs.extend(b" ")
    out.extend(namestrs)
    push_record(
        out,
        b"HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    )
    for row in rows:
        assert len(row) == len(columns)
        for column, value in zip(columns, row):
            if column.get("numeric"):
                out.extend(int(value).to_bytes(8, "big")[: column["length"]])
            else:
                out.extend(fixed(value, column["length"]))
    while len(out) % 80:
        out.extend(b" ")
    return bytes(out)


IBM_ONE = 0x4110_0000_0000_0000
IBM_TWO_AND_HALF = 0x4128_0000_0000_0000


def lb_xpt(columns=None, rows=None, name="LB"):
    columns = columns or [
        {"name": "STUDYID", "label": "Study Identifier", "length": 8},
        {"name": "DOMAIN", "label": "Domain Abbreviation", "length": 2},
        {"name": "AGE", "label": "Age", "length": 8, "numeric": True},
    ]
    if rows is None:
        rows = [
            ["S1", "LB", IBM_ONE],
            ["S1", "LB", IBM_TWO_AND_HALF],
        ]
    return write_xpt(name, "Laboratory", columns, rows)


def record_rule(column, value, domain):
    return f"""\
Core: {{Id: READ-TEST, Status: Draft, Version: "1"}}
Description: read_dataset evaluation probe
Authorities:
  - Organization: Example
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [{domain}]}}
Outcome:
  Message: matched
  Output Variables: [{column}]
Check:
  all:
    - {{name: {column}, operator: greater_than, value: {value}}}
"""


def v11_document():
    return {
        "datasetJSONCreationDateTime": "2024-01-01T00:00:00",
        "datasetJSONVersion": "1.1.0",
        "studyOID": "STUDY.1",
        "metaDataRef": "define.xml",
        "itemGroupOID": "IG.DM",
        "records": 2,
        "name": "DM",
        "label": "Demographics",
        "columns": [
            {"itemOID": "IT.I", "name": "I", "label": "Integer", "dataType": "integer"},
            {"itemOID": "IT.F", "name": "F", "label": "Float", "dataType": "float"},
            {"itemOID": "IT.D", "name": "D", "label": "Double", "dataType": "double"},
            {
                "itemOID": "IT.DEC",
                "name": "DEC",
                "label": "Decimal",
                "dataType": "decimal",
                "targetDataType": "decimal",
            },
            {"itemOID": "IT.B", "name": "B", "label": "Boolean", "dataType": "boolean"},
            {
                "itemOID": "IT.S",
                "name": "S",
                "label": "String",
                "dataType": "string",
                "length": 20,
            },
            {
                "itemOID": "IT.DT",
                "name": "DT",
                "label": "Date",
                "dataType": "date",
                "targetDataType": "integer",
                "length": 10,
            },
        ],
        "rows": [
            [1, 1.5, 2.5, "1.2300", True, "", "2024-01-02"],
            [None, None, None, "-.5", None, None, "2024-01-03"],
        ],
    }


def v11_ndjson_bytes():
    document = v11_document()
    rows = document.pop("rows")
    lines = [json.dumps(document, separators=(",", ":"))]
    lines.extend(json.dumps(row, separators=(",", ":")) for row in rows)
    return ("\n".join(lines) + "\n").encode()


def write_text(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(value)
    return path


def write_bytes(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(value)
    return path


class ReadDatasetTest(unittest.TestCase):
    def test_xpt_preserves_types_metadata_and_evaluates_physical_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = write_bytes(pathlib.Path(tmp, "lb.xpt"), lb_xpt())
            table = read_dataset(str(path))

        self.assertIsInstance(table, pa.Table)
        self.assertEqual(table.num_rows, 2)
        self.assertEqual(table.schema.field("AGE").type, pa.float64())
        self.assertEqual(table.schema.field("STUDYID").type, pa.string())
        self.assertEqual(table.schema.field("AGE").metadata[b"label"], b"Age")
        self.assertEqual(table.schema.field("AGE").metadata[b"length"], b"8")
        metadata = table.schema.metadata
        self.assertEqual(metadata[b"name"], b"LB")
        self.assertEqual(metadata[b"domain"], b"LB")
        self.assertEqual(metadata[b"dataset_kind"], b"regular")
        self.assertEqual(metadata[b"file_name"], b"lb.xpt")
        self.assertIn(b"file_size", metadata)
        self.assertEqual(metadata[b"label"], b"Laboratory")
        self.assertEqual(table.to_pydict()["AGE"], [1.0, 2.5])

        result = evaluate_rule(record_rule("AGE", 2, "LB"), [table])
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.row_number for finding in report.findings], [2])
        self.assertEqual(report.findings[0].values["AGE"], 2.5)

    def test_zero_row_xpt_keeps_typed_schema_and_evaluates_cleanly(self):
        columns = [
            {"name": "STUDYID", "label": "Study Identifier", "length": 8},
            {"name": "AGE", "label": "Age", "length": 8, "numeric": True},
        ]
        with tempfile.TemporaryDirectory() as tmp:
            path = write_bytes(
                pathlib.Path(tmp, "lb.xpt"), lb_xpt(columns=columns, rows=[])
            )
            table = read_dataset(path)

        self.assertEqual(table.num_rows, 0)
        self.assertEqual(table.schema.field("AGE").type, pa.float64())
        self.assertEqual(table.schema.field("STUDYID").type, pa.string())
        self.assertEqual(table.schema.metadata[b"domain"], b"LB")
        result = evaluate_rule(record_rule("AGE", 0, "LB"), [table])
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "skip"))
        self.assertEqual(report.diagnostic.code, "empty_input")

    def test_dataset_json_v11_json_ndjson_and_dsjc_preserve_types_and_metadata(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            json_path = write_text(
                root / "dm.json", json.dumps(v11_document(), separators=(",", ":"))
            )
            ndjson_path = write_bytes(root / "dm.ndjson", v11_ndjson_bytes())
            dsjc_path = write_bytes(root / "dm.dsjc", gzip.compress(v11_ndjson_bytes()))
            tables = [
                read_dataset(str(json_path)),
                read_dataset(ndjson_path),
                read_dataset(str(dsjc_path)),
            ]

        first = tables[0]
        self.assertEqual(first.schema.field("I").type, pa.int64())
        self.assertEqual(first.schema.field("F").type, pa.float32())
        self.assertEqual(first.schema.field("D").type, pa.float64())
        self.assertEqual(first.schema.field("DEC").type, pa.decimal128(38, 4))
        self.assertEqual(first.schema.field("B").type, pa.bool_())
        self.assertEqual(first.schema.field("S").type, pa.string())
        self.assertEqual(first.schema.field("DT").type, pa.string())
        self.assertEqual(first.schema.field("S").metadata[b"label"], b"String")
        self.assertEqual(first.schema.field("S").metadata[b"length"], b"20")
        self.assertEqual(first.schema.field("DT").metadata[b"targetDataType"], b"integer")
        self.assertEqual(first.schema.field("DEC").metadata[b"targetDataType"], b"decimal")
        metadata = first.schema.metadata
        self.assertEqual(metadata[b"name"], b"DM")
        self.assertEqual(metadata[b"domain"], b"DM")
        self.assertEqual(metadata[b"dataset_kind"], b"regular")
        self.assertEqual(metadata[b"file_name"], b"dm.json")
        self.assertEqual(metadata[b"itemGroupOID"], b"IG.DM")
        self.assertEqual(metadata[b"studyOID"], b"STUDY.1")
        self.assertEqual(metadata[b"metaDataRef"], b"define.xml")
        self.assertEqual(metadata[b"label"], b"Demographics")
        self.assertIn(b"file_size", metadata)
        self.assertEqual(first.column("S").to_pylist(), [None, None])
        self.assertEqual(str(first.column("DEC").to_pylist()[0]), "1.2300")
        self.assertEqual(str(first.column("DEC").to_pylist()[1]), "-0.5000")

        for other in tables[1:]:
            self.assertEqual(list(other.schema), list(first.schema))
            self.assertEqual(other.to_pydict(), first.to_pydict())
            self.assertEqual(other.schema.metadata[b"itemGroupOID"], b"IG.DM")
            self.assertEqual(other.schema.metadata[b"studyOID"], b"STUDY.1")
            self.assertEqual(other.schema.metadata[b"metaDataRef"], b"define.xml")

    def test_dataset_json_boolean_column_evaluates_native_boolean_comparisons(self):
        document = {
            "datasetJSONVersion": "1.1.0",
            "itemGroupOID": "IG.DM",
            "records": 3,
            "name": "DM",
            "columns": [
                {"itemOID": "IT.B", "name": "FLAG", "label": "Flag", "dataType": "boolean"}
            ],
            "rows": [[True], [False], [None]],
        }
        with tempfile.TemporaryDirectory() as tmp:
            path = write_text(
                pathlib.Path(tmp, "dm.json"), json.dumps(document, separators=(",", ":"))
            )
            table = read_dataset(path)

        self.assertEqual(table.schema.field("FLAG").type, pa.bool_())
        for operator, value, rows in [
            ("equal_to", "true", [1]),
            ("not_equal_to", "false", [1, 3]),
        ]:
            rule = f"""Check:
  all:
    - {{name: FLAG, operator: {operator}, value: {value}}}
Outcome:
  Message: boolean flag
"""
            result = evaluate_rule(rule, [table], format="custom")
            self.assertEqual(result.status, "accepted")
            (report,) = result.reports
            self.assertEqual(report.status, "succeeded")
            self.assertEqual(
                [finding.row_number for finding in report.findings], rows, (operator, value)
            )

    def test_dataset_json_empty_to_null_option(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            path = write_text(
                root / "dm.json", json.dumps(v11_document(), separators=(",", ":"))
            )
            default = read_dataset(path)
            preserved = read_dataset(path, empty_to_null=False)

        self.assertEqual(default.column("S").to_pylist(), [None, None])
        self.assertEqual(preserved.column("S").to_pylist(), ["", None])

        with tempfile.TemporaryDirectory() as tmp:
            xpt = write_bytes(
                pathlib.Path(tmp, "blank.xpt"),
                write_xpt(
                    "LB",
                    "Laboratory",
                    [{"name": "S", "length": 2}],
                    [[""]],
                ),
            )
            self.assertEqual(read_dataset(xpt).column("S").to_pylist(), [""])
            self.assertEqual(
                read_dataset(xpt, empty_to_null=False).column("S").to_pylist(), [""]
            )

        document = {
            "datasetJSONVersion": "1.1",
            "records": 1,
            "name": "D",
            "columns": [{"name": "DEC", "dataType": "decimal"}],
            "rows": [[""]],
        }
        with tempfile.TemporaryDirectory() as tmp:
            path = write_text(pathlib.Path(tmp, "d.json"), json.dumps(document))
            self.assertEqual(read_dataset(path).column("DEC").to_pylist(), [None])
            with self.assertRaisesRegex(ValueError, "invalid decimal string"):
                read_dataset(path, empty_to_null=False)

    def test_non_ascii_associated_persons_name_does_not_panic(self):
        columns = [{"name": "APID", "label": "Associated Persons Identifier", "length": 8}]
        with tempfile.TemporaryDirectory() as tmp:
            path = write_bytes(
                pathlib.Path(tmp, "ap.xpt"),
                write_xpt("APあ", "Associated Persons", columns, [["A1"]]),
            )
            table = read_dataset(path)
        self.assertEqual(table.num_rows, 1)
        self.assertNotIn(b"domain", table.schema.metadata)

    def test_dataset_json_v10_preserves_metadata_and_strips_itemgroupdataseq(self):
        document = {
            "datasetJSONVersion": "1.0.0",
            "clinicalData": {
                "studyOID": "STUDY.1",
                "metaDataRef": "define.xml",
                "itemGroupData": {
                    "IG.DM": {
                        "records": 2,
                        "name": "DM",
                        "label": "Demographics",
                        "items": [
                            {"OID": "ITEMGROUPDATASEQ", "name": "ITEMGROUPDATASEQ", "type": "integer"},
                            {
                                "OID": "IT.DM.STUDYID",
                                "name": "STUDYID",
                                "label": "Study Identifier",
                                "type": "string",
                                "length": 12,
                            },
                            {"OID": "IT.DM.AGE", "name": "AGE", "label": "Age", "type": "integer"},
                        ],
                        "itemData": [[1, "CDISC", 56], [2, None, None]],
                    }
                },
            },
        }
        with tempfile.TemporaryDirectory() as tmp:
            path = write_text(
                pathlib.Path(tmp, "dm.json"),
                json.dumps(document, separators=(",", ":")),
            )
            table = read_dataset(path)

        self.assertEqual(table.column_names, ["STUDYID", "AGE"])
        self.assertEqual(table.schema.field("STUDYID").type, pa.string())
        self.assertEqual(table.schema.field("AGE").type, pa.int64())
        self.assertEqual(table.schema.field("STUDYID").metadata[b"label"], b"Study Identifier")
        self.assertEqual(table.schema.field("STUDYID").metadata[b"length"], b"12")
        metadata = table.schema.metadata
        self.assertEqual(metadata[b"itemGroupOID"], b"IG.DM")
        self.assertEqual(metadata[b"studyOID"], b"STUDY.1")
        self.assertEqual(metadata[b"metaDataRef"], b"define.xml")
        self.assertEqual(metadata[b"domain"], b"DM")
        self.assertEqual(metadata[b"file_name"], b"dm.json")
        self.assertEqual(table.to_pydict(), {"STUDYID": ["CDISC", None], "AGE": [56, None]})

    def test_supplemental_dataset_derives_parent_domain_metadata(self):
        document = {
            "datasetJSONVersion": "1.1.0",
            "itemGroupOID": "IG.SUPPDM",
            "records": 1,
            "name": "SUPPDM",
            "columns": [
                {"itemOID": "IT.RDOMAIN", "name": "RDOMAIN", "dataType": "string"},
                {"itemOID": "IT.IDVAR", "name": "IDVAR", "dataType": "string"},
            ],
            "rows": [["DM", "USUBJID"]],
        }
        with tempfile.TemporaryDirectory() as tmp:
            path = write_text(
                pathlib.Path(tmp, "suppdm.json"),
                json.dumps(document, separators=(",", ":")),
            )
            table = read_dataset(path)

        metadata = table.schema.metadata
        self.assertEqual(metadata[b"name"], b"SUPPDM")
        self.assertEqual(metadata[b"domain"], b"SUPPDM")
        self.assertEqual(metadata[b"dataset_kind"], b"supplemental")
        self.assertEqual(metadata[b"parent_domain"], b"DM")
        self.assertEqual(metadata[b"itemGroupOID"], b"IG.SUPPDM")

    def test_zero_row_dataset_json_keeps_typed_schema_and_evaluates_cleanly(self):
        document = v11_document()
        document["records"] = 0
        document.pop("rows")
        with tempfile.TemporaryDirectory() as tmp:
            path = write_text(
                pathlib.Path(tmp, "dm.json"), json.dumps(document, separators=(",", ":"))
            )
            table = read_dataset(path)

        self.assertEqual(table.num_rows, 0)
        self.assertEqual(table.schema.field("I").type, pa.int64())
        self.assertEqual(table.schema.field("F").type, pa.float32())
        self.assertEqual(table.schema.field("DEC").type, pa.decimal128(38, 0))
        self.assertEqual(table.schema.metadata[b"domain"], b"DM")
        result = evaluate_rule(record_rule("I", 0, "DM"), [table])
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "skip"))
        self.assertEqual(report.diagnostic.code, "empty_input")

    def test_read_errors_distinguish_io_and_format_failures(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            missing = root / "missing.xpt"
            with self.assertRaises(OSError) as missing_error:
                read_dataset(missing)
            self.assertIn("missing.xpt", str(missing_error.exception))

            unsupported = write_bytes(root / "data.csv", b"x")
            with self.assertRaises(ValueError) as unsupported_error:
                read_dataset(unsupported)
            self.assertIn("unsupported dataset file extension", str(unsupported_error.exception))
            self.assertIn("data.csv", str(unsupported_error.exception))

            malformed_xpt = write_bytes(root / "bad.xpt", lb_xpt()[:160])
            with self.assertRaises(ValueError) as xpt_error:
                read_dataset(malformed_xpt)
            self.assertIn("bad.xpt", str(xpt_error.exception))
            self.assertIn("byte offset", str(xpt_error.exception))

            malformed_json = write_text(root / "bad.json", "{")
            with self.assertRaises(ValueError) as json_error:
                read_dataset(malformed_json)
            self.assertIn("bad.json", str(json_error.exception))
            self.assertIn("line 1", str(json_error.exception))

            corrupt_gzip = write_bytes(root / "bad.dsjc", b"not a gzip stream")
            with self.assertRaises(ValueError) as gzip_error:
                read_dataset(corrupt_gzip)
            self.assertIn("bad.dsjc", str(gzip_error.exception))
            self.assertIn("gzip", str(gzip_error.exception).lower())

    def test_file_derived_metadata_matches_t00_reference_resolution_parity(self):
        define_xml = """<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<def:Standards>
  <def:Standard OID="STD.1" Name="STDTMIG" Type="IG" Version="3.4"/>
  <def:Standard OID="STD.2" Name="SDTMIG-MD" Type="IG" Version="1.0"/>
</def:Standards>
<ItemGroupDef OID="IG.DM" Name="DM" def:StandardOID="STD.1"/>
<ItemGroupDef OID="IG.MD" Name="MD" def:StandardOID="STD.2"/>
</MetaDataVersion></Study></ODM>"""
        sdtmig = json.dumps(
            {
                "version": "3.4",
                "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
                "classes": [
                    {
                        "name": "Special-Purpose",
                        "ordinal": "1",
                        "datasets": [
                            {
                                "name": "DM",
                                "ordinal": "1",
                                "datasetVariables": [
                                    {"name": "STUDYID", "ordinal": "1", "core": "Req"}
                                ],
                            }
                        ],
                    }
                ],
            }
        )
        sdtmig_md = json.dumps(
            {
                "version": "1.0",
                "_links": {"self": {"href": "/mdr/sdtmig-md/1-0"}},
                "classes": [
                    {
                        "name": "Findings",
                        "ordinal": "1",
                        "datasets": [
                            {
                                "name": "MD",
                                "ordinal": "1",
                                "datasetVariables": [
                                    {"name": "MDTEST", "ordinal": "1", "core": "Req"}
                                ],
                            }
                        ],
                    }
                ],
            }
        )
        rule = """Core: {Id: MULTIIG, Version: "1", Status: Draft}
Description: multi-IG read_dataset parity probe
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Variable Metadata Check against Library Metadata
Sensitivity: Record
Scope:
  Classes: {Include: [FINDINGS]}
  Domains: {Include: [ALL]}
Outcome:
  Message: unresolved library variable
  Output Variables: [variable_name]
Check:
  all:
    - name: library_variable_name
      operator: empty
"""

        def document(name, columns, row):
            return json.dumps(
                {
                    "datasetJSONVersion": "1.1.0",
                    "itemGroupOID": f"IG.{name}",
                    "records": 1,
                    "name": name,
                    "columns": [
                        {"itemOID": f"IT.{column}", "name": column, "dataType": "string"}
                        for column in columns
                    ],
                    "rows": [row],
                },
                separators=(",", ":"),
            )

        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            dm_path = write_text(root / "dm.json", document("DM", ["STUDYID"], ["S1"]))
            md_path = write_text(
                root / "md.json", document("MD", ["MDTEST", "MDEXTRA"], ["A", "B"])
            )
            dm = read_dataset(dm_path)
            md = read_dataset(md_path)

        references = ReferenceData(
            define=DefineMetadata.from_xml(define_xml),
            library=LibraryMetadata.from_json("sdtmig", "3.4", sdtmig),
            additional_libraries=[LibraryMetadata.from_json("sdtmig-md", "1.0", sdtmig_md)],
        )
        result = evaluate_rule(rule, [dm, md], references=references)
        self.assertEqual(result.status, "accepted")
        dm_report, md_report = result.reports
        self.assertEqual((dm_report.status, dm_report.outcome), ("succeeded", "skip"))
        self.assertEqual(dm_report.diagnostic.code, "out_of_scope")
        self.assertIn("SPECIAL PURPOSE", dm_report.diagnostic.message)
        self.assertEqual((md_report.status, md_report.outcome), ("succeeded", "fail"))
        self.assertEqual(md_report.finding_count, 1)
        (finding,) = md_report.findings
        self.assertEqual(finding.variable_name, "MDEXTRA")
        self.assertEqual(finding.variable_order_number, 2)


if __name__ == "__main__":
    unittest.main()
