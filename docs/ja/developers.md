# 開発者向け情報

[English](../developers.md) | 日本語

テストの再現手順、メタデータや欠損時の細部仕様、Rust ドキュメントなど、開発者・検証環境の運用者向けの詳細をまとめています。

## 基本的な事項
AGENTS.md をまず参照してください。

## テストの再現手順

### CORE v1.0 公開ルール回帰（621 ルール）の再現手順

公開ルール回帰と同じ条件にするには、以下に記載するフォルダ・ファイルが必要です。

- `cdisc-org/core-contributor`（固定コミット `94963e01df448f05bdbbc43a482661d4f30f7dac`）の `sdtm_rules/` と `dummy_ex_dicts/`
- `cdisc-org/cdisc-rules-engine`（固定コミット `e4d5b7360015fff90a70892a840a6e173f8cc7af`）からエクスポートする Library IG / Model JSON・SDTM CT JSON・`ct-catalog.json`
- 既知の上流テストの入力を補正する差し替えファイル（`tests/fixtures/published_replacements/`。別ブランチで管理する運用を想定しており、`--replacements-remote` / `--replacements-branch` で取得可能）
- リポジトリ同梱の補助フィクスチャ（`tests/fixtures/published_ct/`、`tests/fixtures/published_dictionaries/`、`tests/fixtures/published_reference_tables/`）

準備は `tools/prepare_published_fixtures.py` で行うことができます。

```sh
uv run --no-sync python tools/prepare_published_fixtures.py
```

差し替えファイルを別ブランチから取得する場合の例です。

```sh
uv run --no-sync python tools/prepare_published_fixtures.py \
  --replacements-remote https://github.com/k-nkmt/core-rs-fixtures.git \
  --replacements-branch published-replacements
```

準備ができたら、次のコマンドで回帰を実行します。

```sh
uv run --no-sync python tools/check_published_fixtures.py \
  --library-dir upstream/reference-data-verified/library \
  --ct-dir tests/fixtures/published_ct \
  --ct-dir upstream/reference-data-verified/ct \
  --ct-catalog upstream/reference-data-verified/ct-catalog.json \
  --meddra-dir tests/fixtures/published_dictionaries/meddra \
  --whodrug-dir tests/fixtures/published_dictionaries/whodrug \
  --output-dir /tmp/core-rs-published \
  --require-full-match
```

なお、`cargo test --workspace --locked` は外部データなしですべての Rust テストを実行します。外部データと `tests/fixtures/published_replacements/` がそろうと、`unittest discover -s tests/python` の中でスキップされていた公開フィクスチャ依存のテストも自動的に実行されるようになります。


## 入力と評価の細部仕様

### テーブルと列のメタデータキー

`domain` と `dataset_class` 以外のメタデータを設定する場合は、`table.replace_schema_metadata({...})` を使います。キーと値は `bytes` で、値は UTF-8 の文字列です。

| メタデータキー | 意味 |
| --- | --- |
| `name` | 結合、データセットメタデータのルール、名前を使う集計で参照されるデータセット名 |
| `domain` | ドメインスコープ、`--NAME` 展開、ドメイン存在確認、ユースケース判定で使うドメインコード |
| `dataset_class` | `FINDINGS` や `SPECIAL PURPOSE` などのデータセットクラス |
| `subclass` | `Scope.Subclasses` で照合するデータセットサブクラス |
| `data_structure` | ADaM の `OCCURRENCE DATA STRUCTURE` など、`Scope.Data Structures` で照合するデータ構造 |
| `file_name` | 関連するルールで報告・利用されるファイル名 |
| `file_size` | データセットのバイト数を表す非負整数文字列 |
| `itemGroupOID` | Define-XML の `ItemGroupDef` に対応付けるための OID |
| `dataset_kind` | `regular`、`supplemental`、`associated_persons`、`split`、`associated_persons_split` のいずれか |
| `parent_domain` | 補足または分割データセット関係の親ドメイン |

列のラベルや長さは、個々の Arrow フィールドに設定します。

```python
import pyarrow as pa

field = pa.field(
    "AGE",
    pa.int64(),
    metadata={b"label": b"Age", b"length": b"8"},
)
print(field.metadata)
```

出力:

```text
{b'label': b'Age', b'length': b'8'}
```

| 列メタデータキー | ルールで使われる名前 | 期待される値 |
| --- | --- | --- |
| `label` | `variable_label` | UTF-8 のラベル文字列 |
| `length` | `variable_length` | 非負整数文字列 |

### 無効な UTF-8 メタデータの内部処理

`name`、`domain`、`dataset_class`、`file_name`、`parent_domain`、列の `label` では、UTF-8 として読めない値は未指定として無視されます。`file_size`、`itemGroupOID`、`dataset_kind` では、単に欠損した場合と不正な値が指定された場合を区別できるよう、不正な文字列であることが保持されます。未知の `dataset_kind` 値は不正です。

### 分割データセットの物理評価条件と `domain_table` のバッファ共有

次の場合は、物理ファイルごとの評価になります。

- ルールが明示的に分割ファイルを対象にする場合
- データセットメタデータのルールが物理ファイル属性を扱う場合
- 有効な `extract_metadata` がファイル識別情報を必要とする場合
- `DM1` のような正確な分割ファイル名を指定する場合

`domain_table` は、既存の Arrow バッファを可能な限り共有します。一部の分割ファイルに無い列を補う場合だけ、新しいバッファを作ります。

### 数値比較の型ルール

数値は `int64`、`float32`、`float64`、対応する `decimal128` を使えます。Decimal と整数は厳密に比較できます。Decimal と2進浮動小数点は型が異なるため、等価条件で型を区別しない比較を明示した場合だけ比較できます。

### 外部辞書・CT バージョン選択・参照テーブル命名

外部辞書の種別は `unii`、`medrt`、`snomed`、`meddra`、`whodrug`、`loinc` です。`files` は `(file_name, contents)` ペアのリストなどで、内容は `str` または `bytes` を使えます。`ScopeContext.tig(substandard)` は `"sdtm"`、`"send"`、`"adam"`、`"cdash"` を大文字小文字を区別せず受け付けます。下位規格を指定しない場合は `None` を使います。

Controlled Terminology のバージョン選択には固定の優先順位があります。`selected_ct_packages` が Operations の `ct_packages` より優先され、それが固定の `version` より優先されます。どちらも無ければ、読み込み済みのすべてのパッケージ本文が使われます。カタログは日付妥当性を調べる集計で公開済みパッケージ ID を宣言するもので、用語本文を供給するものではありません。

名前付き参照テーブル名は `[a-z][a-z0-9_]*` に一致する必要があります。提出データセットとは別に参照され、ルールの対象データセットには含まれません。`metadata_mismatch` は、事前に供給されたスキーマや属性が実際のテーブルと一致しない場合に、評価中の該当処理で報告されます。

### 欠損・例外動作の細則

- `exists` と `not_exists` は、列があるかどうかそのものを調べる条件です。そのため列が無いことはエラーではなく、その条件への答えになります。`exists` と同じ `all` グループに書いた関連条件は、列が無いときに無理に評価されません。
- `operator: from_outcome` の列は、利用者が事前に計算して必ず用意する入力です。その列が無い、または型が合わない場合は `skip` ではなく入力エラーです。ルール評価では `incomplete`、直接チェックでは `ValueError` になります。ルール内で使えるのは、Match Datasets を伴わない Record Data で、`Sensitivity` が `record`、`dataset`、`group` の場合に限られ、YAML では `format="custom"` のみで利用できます。
- 単体集計の `Operations.*` はルール評価の外で即時実行するため、必要な列が無い場合や型が合わない場合は `ValueError` になります。
- `domain` や `dataset_class` が設定されていなくてもスコープ判定そのものは行えます。名前を指定したスコープには一致せず、`ALL` には一致します。対象外になったデータセットは通常 `skip` で、理由は `out_of_scope` です。`--NAME` の列名展開に必要な `domain` が無い場合や、TIG 利用時に `ScopeContext.tig()` の下位規格が未指定で `Scope.Use Case` を判定できない場合は `incomplete` になります。なお `dataset_class` は、未指定でも渡された参照データから自動で補完されることがあります（[データの渡し方と参照データ](inputs.md)を参照）。


## 対応範囲と制限

CORE Open Rust Engine (core_rs) は CDISC Open Rules のうち、動作確認済みの範囲を実装しています。どの演算子、ルールタイプ、集計、結合形式を使えるかは[仕様リファレンス（英語）](../spec/index.md)が正確な確認先です。仕様ページにない機能は、Python API ドキュメントに明示がない限り未対応と考えてください。

### YAML パーサーの上限と拒否される構文

| 制限 | 値 |
| --- | --- |
| YAML ソースの最大サイズ | 256 KiB |
| YAML の最大ネスト | 96個の開いているコンテナー |
| Boolean グループの最大深度 | 32 |

パーサーは次の YAML 機能を拒否します。

- anchors と aliases
- merge keys
- explicit tags
- 重複した mapping keys
- スカラーではない mapping keys
- 複数ドキュメントのストリーム

### 事前検証と固定メタデータ行空間

データを読み込む前に、YAML の構文とルール定義を検証します。YAML の構文やルール定義の形式が規定に合わない場合は `error`（`invalid_definition`）、形式を認識できても機能が未実装の場合は `unsupported`（`unsupported_definition`）を返します。

この事前検証には、固定メタデータ行空間で必要な能力がそろっているかの確認も含まれます。許可されない感度、グループ化、Operations、チェック条件、出力、行空間の整列方法が使われている場合は、データを読み込む前に分かります。

### 未実装機能の詳細一覧

#### Check のオペランドとオプション

- ドキュメント化された `Operations` の位置以外で使う `$` オペランド形式。
- 採用済みの子マッチの `IDVARVAL`/`IDVAR` 条件以外の `value_is_reference`。
- `round_values`（上流ガイドには記載されていますが、採用したスキーマにはプロパティの定義がなく、現行実装では `invalid_definition` となります）。
- 等価比較・順序比較（`less_than`、`less_than_or_equal_to`、`greater_than`、`greater_than_or_equal_to`）・部分文字列比較（`equals_string_part`、`does_not_equal_string_part`）以外での `type_insensitive`。
- 検証済みの対応範囲にないその他の条件オプション。
- 採用済みの LOINC 辞書バージョンフィルター以外での `filter_value` `$id` 参照形式。
- 採用済みの形を超える MedDRA のバージョン／日付選択。

#### Match Datasets

- 採用済みの `SUPP--`、`CO`、`RELREC` 以外の Child 名、または Child 項目と他のマッチの混在。
- `SQAP*` 名。
- 検証済みの対応範囲にない `Is Relationship` 形式。
- `RELREC` 以外の名前またはドメイン以外のワイルドカードに対する `Wildcard`。
- 採用済み形式以外の結合型。
- 採用済みの組み合わせ以外の複数項目のマッチリスト。

#### Operations

- `group_aliases` および `distinct` の `value_is_reference`。
- 検証済み Operations ドキュメントに示されていない `Operations` 演算子とキー。
- 採用済みの行空間、感度、ルールタイプ、依存関係の形にない Operations の組み合わせ。
- 一部の Operation やメタデータチェックの組み合わせは、YAML での指定のみ対応しているか、コード構築コンストラクタ経由では `unsupported` となります。

#### Scope とルールタイプ

- USDM Record Data、JSONata、JSON Schema Check。
- ドメイン存在と採用済み `variable_exists` `$id` 形式を超える感度または条件を使う Domain Presence Check。
- `Scope.Entities`。
- 一部の単体スタディレベルクエリでは、スタディスコープへの束縛が未対応です。

#### レポート形式

- 評価コア単体（Python/Rust API）では型付き結果オブジェクトとその辞書形式のみを提供します

### リソース上限管理

Rust には、処理中および結果で使うバイト量を管理する `Budget` 型があります。デフォルトは無制限で、現在の Python インターフェースもこの無制限デフォルトを使います。

## Rust API

Rust クレート内部の API は `cargo doc --locked --no-deps` で生成できる rustdoc に記載されています。
