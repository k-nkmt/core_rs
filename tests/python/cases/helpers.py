"""Pure constructors for specification-case rules and expectations."""


def rule(
    check,
    *,
    classes="[ALL]",
    domains="{Include: [ALL]}",
    sensitivity="Record",
    outputs="[]",
    body="",
):
    """A minimal adopted rule envelope around one ``Check`` body."""
    return f"""\
Core: {{Id: SPEC-EXAMPLE, Status: Draft, Version: "1"}}
Description: Run a small specification example.
Authorities:
  - Organization: Example
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: {sensitivity}
Scope:
  Classes: {{Include: {classes}}}
  Domains: {domains}
Outcome:
  Message: matched
  Output Variables: {outputs}
{body}Check:
{check}"""


_NO_MATCH = object()


def finding(
    dataset_id,
    global_row,
    *,
    batch=0,
    row=None,
    values=None,
    matched=_NO_MATCH,
    message="matched",
):
    """One expected Record finding dict; `matched` adds the Match-only
    `matched_origin` key (`None` for an unmatched Left-join row)."""
    result = {
        "dataset_id": dataset_id,
        "message": message,
        "origin": {
            "batch_ordinal": batch,
            "row_in_batch": global_row if row is None else row,
            "global_row": global_row,
        },
        "values": {} if values is None else values,
    }
    if matched is not _NO_MATCH:
        result["matched_origin"] = matched
    return result


def findings(dataset_id, rows, values=None):
    """Expected findings on consecutive global rows of one batch."""
    return [finding(dataset_id, row, values=values) for row in rows]


def expected_findings(dataset_id, rows, values=None, **extra):
    """A succeeded/fail projection with the given findings."""
    return {
        "status": "succeeded",
        "outcome": "fail",
        "record_findings": findings(dataset_id, rows, values),
        **extra,
    }
