# はじめに

[English](../getting-started.md) | 日本語

CORE Open Rust Engine (core_rs) はCLIアプリケーションとエンジン(Python ライブラリ)の2種類の形で利用可能です。

## 参照ファイル
バリデーションの際にはチェックにより参照ファイルが必要になることがあります。  

ルール等は Pythonの`cdisc-library-client` ライブラリか、CLIアプリケーションの機能により、CDISC ライブラリから取得することが可能です。

CDISC のAPIキーを利用して取得する他に、`tools/prepare_published_fixtures.py`のスクリプトを実行すると、`cdisc-org/core-contributor` と `cdisc-org/cdisc-rules-engine` からルールやCT等を取得することができます。(取得・利用する際はそれらのリポジトリのライセンス等に従ってください)

## CLIアプリケーションとしての利用

GitHub のリリースページから OS にあった実行ファイルをダウンロードし、[CLI ガイド](cli.md)の `update-cache` でカタログを準備してください。
パラメータ等はCDISCによる[リファレンス実装](https://github.com/cdisc-org/cdisc-rules-engine)に基本的にあわせています。

```sh
core-rs validate -ca ./catalog -s sdtmig -v 3.4 -d ./submission -o ./report
```

実行にPython 環境の準備は不要です。
オプションの詳細は[CLI ガイド](cli.md)を参照してください。

## エンジン(Pythonライブラリ) としての利用

### インストール

```sh
pip install core_rs
```

### 既存の CDISC ルール YAML ファイルの利用

```python
from pathlib import Path
from core_rs import evaluate_rule, read_dataset

rule_yaml = Path("rules/CORE-000504.yaml").read_text(encoding="utf-8")
ae = read_dataset("submission/ae.xpt")

# テーブルは1件でもリストで渡す
report = evaluate_rule(rule_yaml, [ae]).reports[0]
print(report.status, report.outcome, len(report.findings))
```

`read_dataset` は XPT や Dataset-JSON ファイルを読み込み、ドメインなどのデータセット情報もあわせて設定します。`evaluate_rule` に渡すテーブルは1件でも `[ae]` のようにリストにしてください。


### 処理の組み立て

チェック条件・メッセージ・出力変数を組み合わせ、テーブルへの直接チェックとルール評価の両方を行うことができます。

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator, Rule

# 検証するデータ（Apache Arrow テーブル）の用意
ae = pa.table({
    "USUBJID": ["01", "02"],
    "AESER": ["Y", "Y"],
    "AEOUT": ["RECOVERED", None],
})

# 処理の組み立て
check = BooleanLogic.all([
    Operator.equal_to("AESER", value=pa.scalar("Y")),
    Operator.empty("AEOUT"),
])

# 1) テーブル単体
print("直接チェック:", check.collect(ae).to_pylist())

# 2) メッセージや出力変数を加えてルールとして評価
rule = Rule.record_data(
    check=check,
    message="Serious AE is missing outcome (AEOUT)",
    sensitivity="record",
    output_variables=["USUBJID", "AESER", "AEOUT"],
)
report = rule.evaluate([ae]).reports[0]
print("評価状態 / 判定:", report.status, report.outcome)
print("検出行:", report.findings[0].row_number)
print("出力値:", report.findings[0].values)
```

出力:

```text
直接チェック: ['pass', 'fail']
評価状態 / 判定: succeeded fail
検出行: 2
出力値: {'USUBJID': '02', 'AESER': 'Y', 'AEOUT': None}
```

ドメインやクラスでルールの対象を絞ったり、メモリ上のテーブルにデータセット情報を付けたりする方法は[データの渡し方](inputs.md)を参照してください。


## 次のステップ

- 評価状態（`status`）、ルール判定（`outcome`）、違反内容（`findings`）、スキップや入力不足時の診断情報の見方は[結果の確認](results.md)を参照してください。
- データと参照データの渡し方は[データの渡し方](inputs.md)を参照してください。
- Python からの部品利用やカスタム拡張は[エンジンとしての利用](engine-usage.md)を参照してください。
- 対応しているルール形式と検証済みの実行例は[仕様リファレンス（英語）](../spec/index.md)を参照してください。
- API の詳細は[Python API リファレンス（英語）](../api/index.md)を参照してください。
- 検証をローカルで再現するには[開発者向けのテスト再現手順](developers.md#テストの再現手順)を参照してください。
