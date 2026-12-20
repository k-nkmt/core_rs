# データの渡し方

[English](../inputs.md) | 日本語

CORE Open Rust Engine (core_rs) は Apache Arrow テーブルとして渡されたデータセットを検証に使用します。

`dataset class` などの情報は、Arrowのメタデータとして設定したものを使用することができます。
`dataset class`についてはテーブルで設定されていない場合は、渡した参照データ（Define-XML → テーブルに対応する Library IG → IG が参照するモデル）から自動で補完されます。


## ファイルから読み込む（read_dataset）

XPT と Dataset-JSON のファイルは `read_dataset` でarrow形式のテーブルとして読み込めます。

```python
from core_rs import read_dataset

ae = read_dataset("submission/ae.xpt")
lb = read_dataset("submission/lb.json")
```

- 対応形式: XPT v5（`.xpt`）、Dataset-JSON v1.0 / v1.1 JSON（`.json`）、Dataset-JSON v1.1 NDJSON（`.ndjson`）とその gzip 圧縮形式（`.dsjc`）
- ドメイン名・データセット名・ラベル・長さなどのデータセット/変数メタデータはファイルから自動で保持されるため、読み込んだテーブルをそのまま `evaluate_rule` に渡せます。
- Dataset-JSON の読み込みでは既定で `empty_to_null=True` が適用され、文字列/decimal 列の空文字列 `""` は `null` に変換されます。空文字列と null を区別したい場合は `empty_to_null=False` を指定してください
- csvやxlsxからの読み込みはデータ型の問題が生じやすいことから、サポートの予定はありません。一度xptやdataset-jsonに変換、またはarrowテーブルとして変換して使用してください。

## メモリ上の Arrow テーブルを渡す

pandas や Polars などで用意したデータは `pyarrow.Table` に変換して渡します。
- データセットとして存在する（提出された）が行が 0 件の場合は、列の型付きの 0 行テーブルを渡します
- 同梱されていない（提出されていない）データセットは、リストに含めません

### 分割データセットと `domain_table`

同じドメインに属するファイルが分割されている場合（例: `lb1.xpt` と `lb2.xpt`）、ドメイン単位で指定するルールでは一つの論理ドメインとしてまとめて評価されます。テーブルを個別に渡した場合、指摘される行番号はもとの入力テーブルでの行番号（1 始まり）です。

`domain_table` にはテーブルのリストも渡せるため、分割ファイルを読み込んだテーブルをそのまままとめられます。まとめた `DomainTable` は `evaluate_rule` や `Plan.collect`、`Operations.*` にそのまま渡せます。

```python
import pyarrow as pa
from core_rs import domain_table

lb1 = pa.table({"STUDYID": ["S1"], "USUBJID": ["01"]})
lb2 = pa.table({"STUDYID": ["S1"], "USUBJID": ["02"]})
lb = domain_table([lb1, lb2], domain="LB")

print("件数:", lb.table.num_rows)
input_index, row_number = lb.source_row(2)
print("2行目は入力", input_index + 1, "番目のテーブルの", row_number, "行目")
```

出力:

```text
件数: 2
2行目は入力 2 番目のテーブルの 1 行目
```

結合済みの `[lb]` を `evaluate_rule` に渡した場合、報告される行番号は結合後テーブルのもので、`lb.source_row(row_number)` で元の入力に対応付けできます。一方 `[lb1, lb2]` を直接渡せば、エンジンが出所の行を自動で対応付けます。

`domain_table` はメモリ上で作ったテーブルに`domain`や`dataset_class`を付けるのに使うこともできます。

```python
raw_table = pa.table({"LBTEST": ["ALB"], "LBORRES": [4.0]})
lb = domain_table(raw_table, domain="LB", dataset_class="FINDINGS")
```

返される `DomainTable` は、そのまま `evaluate_rule`、`Rule.evaluate`、`Plan.collect`、`Operations.*` に渡せます。他のツールに渡すなど plain な `pyarrow.Table` が必要な場合は、`pa.table(lb)` で変換するか（`domain` などのスキーマメタデータも保持されます）、`lb.table` を参照してください。

## 参照データ（`ReferenceData`）

Define-XML、Library、CT、外部辞書などの参照データは `ReferenceData` にまとめて渡すことができます。

```python
import pyarrow as pa
from core_rs import ReferenceData, ScopeContext

catalog_table = pa.table({"standard": ["SDTMIG"], "version": ["3.4"]})

refs = ReferenceData(
    tables={"fda_submission_standards": catalog_table},
    scope_context=ScopeContext.tig("sdtm"),
)
```
それぞれの参照データは、次の引数で渡します。

| 種類 | 渡し方 |
| --- | --- |
| Define-XML | `define=DefineMetadata.from_xml(...)` |
| Library | `library=LibraryMetadata.from_json(...)` |
| 追加 Library（Define-XML 2.1 の `def:StandardOID` に応じたテーブル別 IG 解決） | `additional_libraries=[...]` |
| CDISC CT | `ct_packages=[...]` / `ct_catalog=[...]` / `selected_ct_packages=[...]` |
| 外部辞書 | `external_dictionaries=[ExternalDictionary.from_files(...)]` |
| STF | `stf=StfMetadata.from_xml(...)` |
| スコープ補助コンテキスト | `scope_context=ScopeContext.tig(...)` |
| 名前付き参照テーブル | `tables={"名前": pyarrow.Table}` |

