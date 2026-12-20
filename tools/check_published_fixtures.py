#!/usr/bin/env python3
"""Run the pinned public SDTM fixtures and write independent comparison reports."""

import argparse
import csv
import json
import shlex
import subprocess
import sys
from collections import Counter
from decimal import Decimal
from pathlib import Path

import yaml

from published_workbook import ROOT
from published_comparison import assess, upstream_comparison
from published_inputs import declarations, discover, run_case
from published_strict import assess_strict, scope_applicability
from published_vlm_expectation import proven_row_skips, vlm_expectations


FIXTURE_REVISION = "94963e01df448f05bdbbc43a482661d4f30f7dac"
REPLACEMENTS = Path(__file__).resolve().parents[1] / "tests/fixtures/published_replacements"
STRICT_EXPECTATIONS = REPLACEMENTS / "strict-expectations.json"
EXPECTED_RULES, EXPECTED_CASES = 621, 1544
OUTPUTS = ("summary.md", "cases.csv", "cases.jsonl")
AXES = {"execution": "実行", "conformance": "ルール適合", "upstream": "上流比較"}
STRICT_LABELS = {"matches": "完全一致", "different": "不一致", "pending": "期待未確定",
                 "not_compared": "比較未実施"}
LABELS = {
    "succeeded": "実行成功", "input_missing": "入力不足・未確定", "input_error": "入力変換エラー",
    "input_or_reference_missing": "入力・参照不足", "unsupported": "未対応", "error": "実行エラー",
    "confirmed": "確認済み", "partial": "部分確認", "different": "差分あり",
    "no_independent_expectation": "独立した期待なし", "needs_review": "根拠の確認待ち",
    "not_compared": "比較未実施", "matches": "一致", "no_record": "上流記録なし",
    "not_comparable": "比較不能",
}


def compact_diagnostics(record):
    result = record.get("result") or {}
    diagnostics = [record.get("diagnostic"), result.get("diagnostic")]
    diagnostics.extend(table.get("diagnostic") for table in result.get("reports", [])
                       if table["status"] != "succeeded")
    diagnostics.extend(result[key].get("diagnostic") for key in ("study", "define_presence")
                       if result.get(key) and result[key]["status"] != "succeeded")
    return [d for d in diagnostics if d]


def main_reason(record):
    diagnostics = compact_diagnostics(record)
    if diagnostics:
        return "; ".join(dict.fromkeys(
            ": ".join(str(d[k]) for k in ("code", "path", "message") if d.get(k))
            for d in diagnostics
        ))
    for axis in ("conformance", "upstream"):
        if record[axis]["status"] == "different":
            return f"{AXES[axis]}: " + ", ".join(
                sorted({item["field"] for item in record[axis]["differences"]})
            )
    return record["conformance"]["reason"] or record["upstream"]["reason"] or ""


def scalar_for_json(value):
    if isinstance(value, Decimal):
        return int(value) if value.is_finite() and value == int(value) else float(value)
    raise TypeError(f"cannot serialize {type(value).__name__}")


def decimal_output_text(value):
    if value.is_zero():
        return "0"
    text = format(value, "f")
    if "." in text:
        text = text.rstrip("0").rstrip(".")
    return text


def result_for_json(value):
    if isinstance(value, Decimal):
        return decimal_output_text(value)
    if isinstance(value, dict):
        return {key: result_for_json(item) for key, item in value.items()}
    if isinstance(value, list):
        return [result_for_json(item) for item in value]
    if isinstance(value, tuple):
        return tuple(result_for_json(item) for item in value)
    return value


def statuses(record):
    return (record["execution"], record["conformance"]["status"], record["upstream"]["status"])


def synthetic_references(record):
    return [item for item in record.get("references", []) if item.get("kind") == "synthetic"]


def markdown(text):
    return str(text).replace("|", "\\|").replace("\n", " ").replace("\r", " ")


def strict_pass_count(records):
    return sum(row.get("strict", {}).get("status") == "matches" for row in records)


def report(records, directory, metadata):
    directory.mkdir(parents=True, exist_ok=True)
    if any((directory / name).exists() for name in OUTPUTS):
        raise ValueError(f"choose a new output directory: {directory}")
    with (directory / "cases.jsonl").open("x", encoding="utf-8") as out:
        for row in records:
            row = dict(row)
            if row.get("result") is not None:
                row["result"] = result_for_json(row["result"])
            out.write(json.dumps(row, ensure_ascii=False, default=scalar_for_json) + "\n")
    with (directory / "cases.csv").open("x", encoding="utf-8-sig", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["ルールID", "ケースID", "厳密比較", "厳密比較の理由",
                         *AXES.values(), "主な理由・診断", "合成参照"])
        for row in records:
            strict = row.get("strict", {})
            writer.writerow([row["rule_id"], row["case_id"],
                             STRICT_LABELS[strict.get("status", "not_compared")], strict.get("reason"),
                             *(LABELS[state] for state in statuses(row)), main_reason(row),
                             ", ".join(item["id"] for item in synthetic_references(row))])
    with (directory / "summary.md").open("x", encoding="utf-8") as out:
        print("# 公開 SDTM ルール回帰", file=out)
        print("\n[ケース一覧 (CSV)](cases.csv)・[詳細 (JSONL)](cases.jsonl)\n", file=out)
        rule_count = len({row["rule_id"] for row in records})
        print(f"- 対象: {rule_count} ルール、{len(records)} ケース", file=out)
        passed = strict_pass_count(records)
        if metadata["subset"]:
            print(f"- 絞り込みで完全一致: **{passed} / {len(records)}**（固定全件の進捗ではない）", file=out)
        else:
            print(f"- 完全一致: **{passed} / {EXPECTED_CASES:,}**", file=out)
        if metadata["subset"]:
            print("- 絞り込み実行（全体の棚卸しではありません）", file=out)
        elif (rule_count, len(records)) != (EXPECTED_RULES, EXPECTED_CASES):
            print(f"- 棚卸し未完了: 固定版は {EXPECTED_RULES} ルール、{EXPECTED_CASES} ケース", file=out)
        for key, label in (("engine", "エンジン"), ("fixture", "原本の基準版"), ("runner", "ランナー")):
            print(f"- {label}: `{metadata[key]}`", file=out)
        if "modified" in metadata:
            print(f"- 実行開始時の作業ツリー: {metadata['modified']}", file=out)
        refs = sorted({item["id"] for row in records for item in row.get("references", [])
                       if item["id"] not in ("define", "stf")
                       and item.get("kind") not in ("synthetic", "ct_catalog")})
        print("- 使用した版付き参照: " + (", ".join(refs) or "なし"), file=out)
        catalogs = {item["sha256"]: item for row in records for item in row.get("references", [])
                    if item.get("kind") == "ct_catalog"}
        for digest, item in sorted(catalogs.items()):
            print(f"- CT 公開版一覧: {markdown(item['source'])} ({markdown(item['files'][0])}, "
                  f"SHA-256 `{digest}`)", file=out)
        synthetic = {
            item["id"]: item
            for row in records for item in synthetic_references(row)
        }
        if synthetic:
            count = sum(1 for row in records if synthetic_references(row))
            print(f"- 合成参照を使用: {count} ケース（指定版実辞書での確認ではない）", file=out)
            for item in synthetic.values():
                print(f"  - `{item['id']}`: {item['source']}", file=out)
        corrections = [(row["case_id"], item) for row in records
                       for item in row.get("input_corrections", []) + row.get("assembly_corrections", [])]
        if corrections:
            print("\n## 回帰時の入力補正\n", file=out)
            for case_id, item in corrections:
                print(f"- `{case_id}` ({markdown(item['path'])}) `{item['location']}`: "
                      f"`{item['before']}` → `{item['after']}` — {item['reason']}", file=out)
                if "replacement" in item:
                    print(f"  - 差し替え先: {markdown(item['replacement'])}", file=out)
        replacements = [(row["case_id"], item) for row in records
                        for item in row["conformance"].get("sources", [])
                        if item["kind"] in ("validation_replacement", "annotation_replacement")]
        if replacements:
            print("\n## 独立比較の注記差し替え\n", file=out)
            for case_id, item in replacements:
                print(f"- `{case_id}` ({markdown(item['path'])}) `{item['location']}`: "
                      f"`{item['before']}` → `{item['after']}` — {markdown(item['reason'])}", file=out)
        corrected_rules = [(row["case_id"], row["rule_correction"])
                           for row in records if "rule_correction" in row]
        if corrected_rules:
            print("\n## 回帰時のルール差し替え\n", file=out)
            for case_id, item in corrected_rules:
                source = f" ([根拠]({item['source']}))" if item.get("source") else ""
                if item.get("delete"):
                    print(f"- `{case_id}` ({markdown(item['path'])}:{item['line']}) `{item['location']}`: "
                          f"行 `{item['line_before']}` を削除 — {markdown(item['reason'])}"
                          f"{source}", file=out)
                else:
                    print(f"- `{case_id}` ({markdown(item['path'])}:{item['line']}) `{item['location']}`: "
                          f"`{item['before']}` → `{item['after']}` — {markdown(item['reason'])}"
                          f"{source}", file=out)
                if "replacement" in item:
                    print(f"  - 差し替え先: {markdown(item['replacement'])}", file=out)
        print(f"\n再実行（`--output-dir` には新しい出力先を指定）:\n\n"
              f"```sh\n{metadata['command']}\n```", file=out)
        print("\n## 状態別の件数\n\n| 区分 | 状態 | 件数 |\n|---|---|---:|", file=out)
        for index, axis in enumerate(AXES.values()):
            counts = Counter(statuses(row)[index] for row in records)
            for key, count in sorted(counts.items()):
                print(f"| {axis} | {LABELS[key]} | {count} |", file=out)
        for index, axis in enumerate(AXES.values()):
            reasons = {}
            for row in records:
                state = statuses(row)[index]
                if state in {"succeeded", "confirmed", "matches", "not_compared"}:
                    continue
                if index == 0:
                    diagnostics = compact_diagnostics(row)
                    code = next((d["code"] for d in diagnostics if d.get("code")), None)
                    reason = code or LABELS[state]
                else:
                    detail = row[("conformance", "upstream")[index - 1]]
                    reason = detail["reason"] or ", ".join(
                        sorted({item["field"] for item in detail["differences"]})
                    ) or LABELS[state]
                reasons.setdefault((state, reason), []).append(row["case_id"])
            if reasons:
                print(f"\n## {axis}: 要確認\n\n| 状態 | 理由 | 件数 | ケース例 |\n|---|---|---:|---|", file=out)
                for (state, reason), ids in sorted(reasons.items(), key=lambda item: (-len(item[1]), item[0])):
                    print(f"| {LABELS[state]} | {markdown(reason)} | {len(ids)} | {', '.join(ids[:3])} |", file=out)


def revision(*args):
    return subprocess.check_output(("git", "-C", str(ROOT.parents[1]), *args), text=True).strip()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="pinned sdtm_rules directory")
    parser.add_argument("--case", action="append", default=[], help="exact rule or case ID (repeatable)")
    parser.add_argument("--list", action="store_true", help="list selected cases; do not read inputs")
    parser.add_argument("--require-full-match", action="store_true",
                        help="exit nonzero unless all fixed cases strictly match")
    parser.add_argument("--output-dir", type=Path)
    parser.add_argument("--library-dir", type=Path, help="directory of <product>-<dashed-version>.json bodies")
    parser.add_argument("--ct-dir", type=Path, action="append",
                        help="directory of <package-id>.json bodies (repeatable)")
    parser.add_argument("--ct-catalog", type=Path, help="JSON with source and published CT package IDs")
    parser.add_argument("--meddra-dir", type=Path)
    parser.add_argument("--whodrug-dir", type=Path)
    parser.add_argument("--replacements-dir", type=Path, default=REPLACEMENTS,
                        help="directory with manifest.json, strict-expectations.json, and files/")
    args = sys.argv[1:] if argv is None else argv
    options = parser.parse_args(args)
    try:
        if options.require_full_match and (options.case or options.list):
            raise ValueError("--require-full-match requires a full execution")
        cases = discover(options.root)
        keys = {key for case in cases for key in (case.rule_id, case.id)}
        if unknown := set(options.case) - keys:
            raise ValueError(f"unknown case or rule ID: {', '.join(sorted(unknown))}")
        selected = [case for case in cases if not options.case
                    or case.id in options.case or case.rule_id in options.case]
        if options.list:
            for case in selected:
                print(case.id)
            return 0
        if options.output_dir is None:
            raise ValueError("--output-dir is required without --list")
        directory = options.output_dir.resolve()
        ct_dirs = options.ct_dir or []
        protected = (options.root, options.root.parent / "dummy_ex_dicts", options.library_dir,
                     *ct_dirs, options.meddra_dir, options.whodrug_dir)
        if any(directory.is_relative_to(path.resolve()) for path in protected if path is not None):
            raise ValueError("--output-dir must be outside the original sources")
        if any((directory / name).exists() for name in OUTPUTS):
            raise ValueError(f"choose a new output directory: {directory}")
        metadata = {
            "engine": revision("log", "-1", "--format=%H", "--", "src", "python", "Cargo.lock", "Cargo.toml"),
            "fixture": FIXTURE_REVISION, "runner": revision("rev-parse", "HEAD"),
            "subset": bool(options.case),
            "modified": "未コミット変更あり" if revision("status", "--short") else "クリーン",
            "command": shlex.join(["uv", "run", "--no-sync", "python", "tools/check_published_fixtures.py", *args]),
        }
        strict_expectations_path = options.replacements_dir / "strict-expectations.json"
        strict_expectations = json.loads(strict_expectations_path.read_text(encoding="utf-8"))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    records = []
    for case in selected:
        effective_rule = []
        record, sheets, row_maps = run_case(case, options, effective_rule=effective_rule)
        worksheet_columns = {table: set(sheets[table][1].values()) for table in row_maps}
        authored_outputs = None
        authored_operations = None
        definition = None
        original_validation = validation = sheets.get("Validation")
        if record["execution"] == "succeeded":
            try:
                definition = yaml.safe_load(effective_rule[0])
                outcome = definition.get("Outcome") if isinstance(definition, dict) else None
                outputs = outcome.get("Output Variables", []) if isinstance(outcome, dict) else None
                if isinstance(outputs, list) and all(isinstance(name, str) for name in outputs):
                    authored_outputs = tuple(outputs)
                if isinstance(definition, dict) and not definition.get("Match Datasets"):
                    operations = definition.get("Operations")
                    if isinstance(operations, list) and all(isinstance(op, dict) for op in operations):
                        authored_operations = operations
            except (OSError, yaml.YAMLError, RecursionError):
                pass  # No declaration evidence; retain strict comparison.
        vlm_independent = {}
        if isinstance(definition, dict) and definition.get("Rule Type") == "Value Check against Define XML VLM":
            try:
                entries = declarations(sheets)
                submitted = {item["file"]: item for item in record.get("datasets", [])}
                applicability = {
                    name: scope_applicability(definition.get("Scope", {}), submitted[name], attrs)
                    for name, attrs in entries if name in submitted
                }
                if entries and len(applicability) == len(entries) == len(submitted) \
                        and None not in applicability.values():
                    applicable = [name for name, applies in applicability.items() if applies]
                    vlm_independent = vlm_expectations(
                        definition, sheets, row_maps, submitted, applicable,
                        record.get("references", []),
                    )
            except (KeyError, TypeError, ValueError):
                vlm_independent = {}
        expected_skips = proven_row_skips(vlm_independent)
        record["conformance"] = assess(
            record, case.polarity, validation, row_maps,
            expected_skips=expected_skips,
            worksheet_columns=worksheet_columns, worksheet_rows=sheets,
            authored_outputs=authored_outputs, authored_operations=authored_operations,
        )
        record["conformance"]["sources"] = [
            {"kind": "case_polarity", "path": str(case.directory)},
            *([{"kind": "worksheet", "path": record["workbook"], "name": "Validation"}]
              if original_validation else []),
            *([{"kind": "annotation_replacement", **record["annotation_replacement"]}]
              if record.get("annotation_replacement") else []),
        ]
        verified_findings = None
        covered_input_corrections = None
        verified_tig_scope = None
        expectation = strict_expectations.get(case.id)
        if case.polarity == "negative" and expectation is not None:
            verified_findings = expectation.get("findings")
            covered_input_corrections = expectation.get("covers_input_corrections")
            verified_tig_scope = expectation.get("tig_scope")
            record["strict_expectation_source"] = {
                "path": str(strict_expectations_path), "basis": expectation["basis"],
            }
        record["strict"] = assess_strict(
            record, case.polarity, definition, sheets, validation=validation, row_maps=row_maps,
            verified_findings=verified_findings,
            covered_input_corrections=covered_input_corrections,
            verified_tig_scope=verified_tig_scope,
        )
        source = case.directory / "results" / "results.json"
        record["upstream"] = upstream_comparison(
            record, source, upstream_invisible_skips=expected_skips,
        )
        record["upstream"]["source"] = str(source)
        records.append(record)
    try:
        report(records, directory, metadata)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(f"{len(records)} cases: {directory / 'summary.md'}")
    if options.case:
        return 0
    fixed_count = (len({case.rule_id for case in cases}), len(cases), len({case.id for case in cases}))
    if fixed_count != (EXPECTED_RULES, EXPECTED_CASES, EXPECTED_CASES):
        return 1
    return int(options.require_full_match and strict_pass_count(records) != EXPECTED_CASES)


if __name__ == "__main__":
    raise SystemExit(main())
