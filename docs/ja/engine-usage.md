# エンジンとしての利用 (Python ライブラリ)

[English](../engine-usage.md) | 日本語

CORE Open Rust Engine (core_rs) は CDISC Open Rules の YAML をそのまま実行するだけでなく、検証コアの各部品を組み合わせて使うことができるようになっています。Rustにより実装され、単独で実行可能なCLIアプリケーションと、以下で説明するような、エンジンとして扱いやすいようにPythonから呼び出すライブラリが提供されます。

 `Operator`、`BooleanLogic`、`Operations`、`Rule`、`Scope`、`Sensitivity` など名前とパラメーターは、CDISC Open Rules の仕様に沿っています。
各仕様の詳細は CDISC 公式ドキュメントまたはそれを元に実行例を追加した[仕様リファレンス（英語）](../spec/index.md)を確認してください。
Pythonライブラリの引数の詳細は[Python API リファレンス（英語）](../api/index.md)を参照してください。

## 使い分けの目安

| 目的 | 使うもの |
| --- | --- |
| 独自処理をYAMLにより評価する | 簡易カスタム YAML（`format="custom"`） |
| 1 テーブルを直接評価する | `Plan.collect` / `Operations.*` |
| ルール・集計を組み合わせて再利用する | `Rule` + `Operator` + `BooleanLogic` + `core_rs.operations` |
| 独自処理による判定列を使用する | 外部判定列（`from_outcome`） |


## 簡易カスタム YAML ルール（`format="custom"`）

yamlで記載されたルールをチェックする`evaluate_rule` で、CDISC ルールのヘッダ項目（`Core` や `Authorities` など）をすべて書かずに検証したい場合は、`format="custom"` を使います。最低限必要なのは `Check` と `Outcome.Message` です。

```python
import pyarrow as pa
from core_rs import evaluate_rule

custom_yaml = """\
Check:
  all:
    - {name: AGE, operator: greater_than, value: 18}
Outcome:
  Message: AGE is greater than 18
  Output Variables: [AGE]
"""

table = pa.table({"AGE": [17, 19]})
result = evaluate_rule(custom_yaml, [table], format="custom")
report = result.reports[0]

print("判定:", report.outcome)
print("検出行:", report.findings[0].row_number)
print("出力値:", report.findings[0].values)
```

出力:

```text
判定: fail
検出行: 2
出力値: {'AGE': 19}
```


### 1つのテーブルを直接チェックする

ルールを作らず、1つのテーブルの各行が条件に合うかだけを確認することができます。
結果は行ごとの `"pass"` / `"fail"` / `"skip"` のリストとして読み取れます。

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator

table = pa.table({
    "IDVAR": ["VISIT", "OTHER"],
    "VISIT": ["SCREENING", "OTHER"],
})

check = BooleanLogic.all([
    Operator.equal_to("IDVAR", value=pa.scalar("VISIT")),
    Operator.not_equal_to("IDVAR", column="VISIT"),
])
outcomes = check.collect(table)

print(outcomes.to_pylist())
```

出力:

```text
['fail', 'pass']
```

## Python コードでルールを作成する

`Rule` を使うと、YAML を書かずに再利用可能なルールを作ることができます。
スコープ指定が不要なら `domain_table` も `Scope` も省略でき、テーブルをそのまま渡すことができます。

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator, Rule, Scope, domain_table

raw_table = pa.table({"FLAG": [0, 1]})
table = domain_table(raw_table, domain="LB")

rule = Rule.record_data(
    check=BooleanLogic.all([
        Operator.equal_to("FLAG", value=pa.scalar(1)),
    ]),
    message="FLAG is 1",
    sensitivity="record",
    output_variables=["FLAG"],
    scope=Scope(domains_include=["LB"]),
)
report = rule.evaluate([table]).reports[0]

print("判定:", report.outcome)
print("検出行:", report.findings[0].row_number)
print("出力値:", report.findings[0].values)
```

出力:

```text
判定: fail
検出行: 2
出力値: {'FLAG': 1}
```

## Operationsの利用と構築

Operationsには2つの使い方があります。

| 書き方 | 用途 |
| --- | --- |
| `Operations.*` | 1つのテーブルに対して今すぐ集計し、Python の値を受け取る。 |
| `core_rs.operations.*` | ルール内で使う集計を宣言する。 |

区別のために、`import operations as ops` のような指定をおすすめします。

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operations, Operator, Rule
from core_rs import operations as ops

ts_table = pa.table({"TSGRPID": ["A", "A", "B"]})

# ルールを作らずに実行
print("単体集計:", Operations.record_count(ts_table))

# ルール内で使う集計を宣言
total = ops.record_count("$total")
duplicates = ops.record_count("$dup", group="TSGRPID")
rule = Rule.record_data(
    check=BooleanLogic.all([
        Operator.greater_than(duplicates, value=pa.scalar(1)),
    ]),
    message="duplicate group",
    sensitivity="record",
    output_variables=["TSGRPID", total, duplicates],
    operations=[total, duplicates],
)
(report,) = rule.evaluate([ts_table]).reports

print("ルールの判定:", report.outcome)
print("検出行:", [finding.row_number for finding in report.findings])
print("1件目の出力値:", report.findings[0].values)
```

出力:

```text
単体集計: 3
ルールの判定: fail
検出行: [1, 2]
1件目の出力値: {'TSGRPID': 'A', '$total': 3, '$dup': 2}
```

## 外部の判定の組み込み（`from_outcome`）

`operator: from_outcome` を使うと、pandas や Polars など既存の分析コードで計算した行ごとの判定をチェックで使うことができます。

- `Utf8` / `LargeUtf8`: `"pass"`、`"fail"`、`"skip"`
- `Int64`: `pass` が `0`、`fail` が `1`、`skip` が null

```python
import pyarrow as pa
from core_rs import Operator, evaluate_rule

table = pa.table({
    "LOCAL_OUTCOME": pa.array([0, 1, None], type=pa.int64()),
})

# 行ごとの直接判定
check = Operator.from_outcome("LOCAL_OUTCOME")
print("直接チェック:", check.collect(table).to_pylist())

# 同じ列をカスタム YAML で使用
custom_yaml = """\
Check:
  all:
    - {name: LOCAL_OUTCOME, operator: from_outcome}
Outcome:
  Message: external verdict failed
  Output Variables: [LOCAL_OUTCOME]
"""
result = evaluate_rule(custom_yaml, [table], format="custom")
report = result.reports[0]
print("ルールの判定:", report.outcome)
print("検出行:", [finding.row_number for finding in report.findings])
print("出力値:", report.findings[0].values)
```

出力:

```text
直接チェック: ['pass', 'fail', 'skip']
ルールの判定: fail
検出行: [2]
出力値: {'LOCAL_OUTCOME': 1}
```

利用条件やエラー動作（必須入力列、利用できるルール形状など）の詳細は[Python API リファレンス（英語）](../api/checks.md)と[開発者向け情報](developers.md#入力と評価の細部仕様)を参照してください。
