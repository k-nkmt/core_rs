# 結果の確認と診断情報

[English](../results.md) | 日本語

ルールを評価する`evaluate_rule` / `Rule.evaluate` は、読み込み専用の `RuleEvaluationResult` を返します。


## 実行自体の結果
ルールとは別に実行自体ができたかの情報を`result.status` として持ちます。

| `result.status` | 意味 |
| --- | --- |
| `accepted` | ルールが評価対象として受け付けられた。個別の評価状態は各レポートで確認する |
| `error` | YAML の問題などでデータ読み込み前に問題があった |
| `unsupported` | YAML の問題などでデータ読み込み前に未サポートのものがあった |

###  ルールの結果

ルールの実行結果は`status` と `outcome`を別に持ちます。
データの違反（`fail`）は、対象外や列欠損による保留（`skip`）や、参照データなどの入力不足（`incomplete`）と明確に区別されます。

| `status` | 意味 |
| --- | --- |
| `succeeded` | 評価を実行できた |
| `incomplete` | 必須の参照データや入力が不足し、評価を完了できなかった |
| `unsupported` |  ルールの構文は正しいが、この実装で未対応の機能を使っている |
| `error` | ルール定義のエラーや予期しない失敗で評価できなかった |

評価を実行できた場合には`outcome`の列に以下の値が入ります。評価を実行できなかった場合の`outcome`は`None` となります。

| `outcome` | 意味 |
| --- | --- |
| `pass` | 違反は見つからなかった |
| `fail` | 違反行が見つかった |
| `skip` | 対象外・列欠損などで行を判定できなかった |

## 列やデータが欠けているときの動作

- チェックに必要な列が存在しない場合でも処理は止まらず、対象行またはデータセットは `skip`（通常 `row_skipped`）になります
- 集計で対象列が無い場合も `skip` になりますが、列が存在して該当行が 0 件の場合は、正当な空の結果（`0`、空リスト、`None` など）として評価されます
- 参照データ・結合対象・必須メタデータなど評価の土台が足りない場合は `incomplete` になります

`exists`・`from_outcome`・単体集計 `Operations.*`・スコープ未設定時などの細かい例外動作は[開発者向け情報](developers.md#入力と評価の細部仕様)を参照してください。

## 結果の取り出し方

結果は種類ごとに別の属性に入ります。

- `result.reports`: データセットごとの通常レポート
- `result.define_presence`: Define-XML 上のドメイン存在ルールのレポート
- `result.study` / `result.study_finding`: スタディ単位ルールのレポート

取り出しに以下のメソッドを使用すると便利です。

- `result.iter_findings()`: すべての指摘を横断してイテレートする
- `result.to_dict()`: 独立したプレーンな `dict` / `list` のコピーとして取り出す

指摘の型は `RecordFinding`、`DatasetFinding`、`GroupFinding`、`VariableFinding`、`DefineDatasetFinding`、`StudyFinding` があり、フィールドの詳細は[Python API リファレンス（英語）](../api/results.md)にまとまっています。

## 診断情報（Diagnostic）の読み方と対処

診断情報は、`code` とその内容の `message` で構成され、必要に応じて `path` / `line` / `column` が付きます。

| `code` | 意味と対処 |
| --- | --- |
| `out_of_scope` | スコープ条件に合わず `skip`で違反ではない |
| `row_skipped` | 列欠損などで行を判定できず `skip`で違反ではない。必要ならデータや列名を確認 |
| `empty_input` | 入力が空で `skip`で違反ではない |
| `missing_reference` / `missing_define` / `missing_attribute` / `unresolved_reference` | 参照データやメタデータ不足で `incomplete`。不足している入力やメタデータを用意する |
| `invalid_definition` / `unsupported_definition` | データを読む前のルール YAML / 定義の問題。YAML の構文や使っている機能を確認する |
| `metadata_mismatch` / `evaluation_error` | `error`。入力メタデータの不一致や予期しない失敗 |

## 実行例

`LB` だけを対象にしたルールを `LB` と `DM` の2テーブルに適用し、違反の取り出しとスキップ理由の違いを確認します。

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator, Rule, Scope, domain_table

lb_raw = pa.table({
    "USUBJID": ["01", "02"],
    "LBTEST": ["ALB", "ALB"],
    "LBORRES": [4.0, None],
})
dm_raw = pa.table({"USUBJID": ["01", "02"], "AGE": [30, 40]})

lb = domain_table(lb_raw, domain="LB")
dm = domain_table(dm_raw, domain="DM")

check = BooleanLogic.all([
    Operator.equal_to("LBTEST", value=pa.scalar("ALB")),
    Operator.empty("LBORRES"),
])

rule = Rule.record_data(
    check=check,
    scope=Scope(domains_include=["LB"]),
    message="ALB result is missing",
    sensitivity="record",
    output_variables=["USUBJID"],
)

result = rule.evaluate([lb, dm])

d = result.to_dict()
print("評価対象データセット数 (to_dict):", len(d["reports"]))

for report in result.reports:
    print(report.domain, ":", report.status, "/", report.outcome,
          "/ 理由:", report.diagnostic.code if report.diagnostic else "-")

print("指摘:")
for source, finding in result.iter_findings():
    print(" ", "行:", finding.row_number, dict(finding.values)) 
```

出力:

```text
評価対象データセット数 (to_dict): 2
LB : succeeded / fail / 理由: -
DM : succeeded / skip / 理由: out_of_scope
指摘:
  行: 2 {'USUBJID': '02'} 
```
