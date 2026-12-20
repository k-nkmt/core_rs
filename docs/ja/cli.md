# CLIアプリケーションとしての利用

[English](../cli.md) | 日本語

CORE Open Rust Engine (core_rs) の単体で実行できる CLI アプリケーションを `core-rs` として配布しています。サブコマンドやオプションは CDISC の[リファレンス実装（`cdisc-rules-engine`）](https://github.com/cdisc-org/cdisc-rules-engine)に寄せており、Python ランタイムなしで動作します。ファイル読み込みと評価の処理は Python パッケージ（`core_rs`）と共通です。

## インストールとアップデート

GitHub のリリースページから、使用している OS に対応するアーカイブをダウンロードしてください（対象: `x86_64-pc-windows-msvc` / `aarch64-apple-darwin` / `x86_64-unknown-linux-gnu`）。

```sh
core-rs --version            # 現在の CLI バージョン確認
core-rs self-update --check  # 新しいリリースの有無を確認
core-rs self-update          # 確認プロンプトの後でバイナリを置き換え
```

## リファレンス実装（Python `click`）との指定方法の違い

Rust の `clap` で引数を解析するため、Python 版（`click`）と次の点で指定方法が異なります。

| 項目 | `core-rs`（Rust `clap`）の扱い | 注意点・例 |
| --- | --- | --- |
| 複数文字の短縮エイリアス（`-ca`, `-dp`, `-dxp`, `-ss`, `-ft`, `-er`, `-lr`, `-ct`, `-of`） | 空白区切りの独立トークンとして渡された場合のみ、対応するロングオプションへ展開します | `-ca ./catalog` は可、`-ca=./catalog` は不可（`=` を使う場合は `--cache=./catalog`） |
| 複数値を取るオプション（`-r`, `-er`, `-dp`, `-ft`, `-lr`, `-ct`, `--extra-table`, `--additional-ig`, `--reference-table`） | **1 フラグにつき 1 値**です | フラグを繰り返します（例: `-r CORE-000001 -r CORE-000007`）。`-r A B` のように空白で複数並べられません |
| `-of` / `--output-format` の複数指定 | カンマ区切り・繰り返し・空白区切りのいずれも可 | `-of JSON,XLSX` / `-of JSON -of XLSX`（大文字小文字区別なし） |
| `--empty-to-null` | 値を取る真偽オプションです | `--empty-to-null false` または `--empty-to-null=false` のように明示します（既定 `true`） |
| `-v` / `--version` の意味 | サブコマンドごとに役割が異なります | ルートでは CLI 版確認（`-V` / `--version`）、`validate`・`update-cache` では規格バージョン（`3.4` / `3-4`）、`self-update` では更新先リリース版（`0.2.0` / `v0.2.0`） |
| `-c` 短縮形 | `update-cache` のみ有効です | `validate` では `-ca` / `--cache` / `--cache-path` を使います |
| カタログ（`-ca`）と外部辞書 | `.pkl` ではなく原本 YAML / Library JSON＋`index.json` を使用。外部辞書はカタログから独立 | レガシーの pickle キャッシュは読み込めません（`core-rs update-cache` で構築します） |

## `validate` — バリデーションの実行

ローカルのデータセットと参照資産だけで検証を実行します。

```sh
core-rs validate \
  -ca ./catalog -s sdtmig -v 3.4 \
  -d ./submission -dxp ./submission/define.xml \
  -ct sdtmct-2025-03-28 \
  -of JSON,XLSX -o ./result/report
```

### 主なオプション

| オプション | 短縮 / エイリアス | 説明 |
| --- | --- | --- |
| `--cache <DIR>` | `-ca`, `--cache-path` | ローカルカタログディレクトリ（原本ルール YAML・IG/Model JSON・CT・`index.json`） |
| `--standard <NAME>` | `-s` | 対象規格（例: `sdtmig`） |
| `--version <VER>` | `-v` | 規格バージョン（`3.4` / `3-4` のどちらも可） |
| `--substandard <NAME>` | `-ss` | 下位規格（TIG 用） |
| `--data <DIR>` | `-d` | データセット格納ディレクトリ（再帰探索。`.xpt` / `.json` / `.ndjson` / `.dsjc`） |
| `--dataset-path <PATH>` | `-dp`（複数回可） | 個別データセットファイルの明示指定 |
| `--filetype <EXT>` | `-ft`（複数回可） | `--data` 探索時の拡張子絞り込み（例: `-ft xpt`） |
| `--define-xml-path <PATH>` | `-dxp` | Define-XML ファイルパス |
| `--stf-path <PATH>` | — | Study Tagging File（STF）パス |
| `--extra-table <NAME=PATH>` | （複数回可） | 汎用 Arrow 参照テーブルの追加 |
| `--rules <ID>` | `-r`, `--rule`（複数回可） | 実行するルール ID の絞り込み |
| `--exclude-rules <ID>` | `-er`, `--exclude-rule`（複数回可） | 除外するルール ID |
| `--local-rules <PATH>` | `-lr`（複数回可） | ローカルのルールファイルまたはディレクトリ |
| `--rule-format <FMT>` | — | `cdisc`（既定）または `custom`（簡易カスタム YAML） |
| `--controlled-terminology-package <PKG>` | `-ct`（複数回可） | CT パッケージ指定（環境変数 `CT` も参照） |
| `--whodrug` / `--meddra` / `--medrt` / `--unii` / `--snomed <DIR>` | — | 外部辞書ディレクトリ（カタログとは独立） |
| `--loinc <DIR>` / `--loinc-version <VER>` | — | LOINC 辞書ディレクトリとバージョン |
| `--output <PATH>` | `-o` | レポート出力先パス（拡張子は形式に応じて補完・共有ステム解決） |
| `--output-format <FMT>` | `-of` | `JSON`（既定）・`XLSX`・`JSON,XLSX`（`XLSX` 指定時は `-o` 必須） |
| `--empty-to-null <BOOL>` | — | Dataset-JSON の空文字を null 化するか（既定 `true`。XPT には非影響） |
| `--skip-invalid-datasets` | — | 読み込めないデータセットを除外して続行（既定では全ファイルのエラーを一覧して中断） |

### カタログと参照入力の補足

- `--cache` は `<DIR>/index.json` があればそれを使い、なければ標準サブディレクトリ（`library/*.json`、`ct/*.json`、`rules/**/*.yml`）を自動検出してカタログとして扱います。CDISC Library のエクスポートをそのまま置いたディレクトリでも動作します。いずれも無いディレクトリはエラーです。
- ルール YAML が不正（YAML 構文エラーや重複キー）または `Core.Id` を持たない場合、そのルールファイルを除外し、`rule/invalid_rule_yaml`（または `rule/missing_rule_id`）の警告を `Conformance_Details` と標準出力の `warnings` に記録したうえで、残りの有効なルールで検証を続行します。これはカタログの `rules/` 自動検出と `-lr` 指定の双方に適用されます。有効なルールが 1 件も残らない場合は従来どおりエラーで中断します。
- Define-XML 1.0（ODM 1.2）は未対応です。ファイルは致命的エラーにせず除外し、`Conformance_Details` に警告として記録したうえで、Define-XML なしで検証を続行します。
- データセットは開始時に一度だけ検証されます。既定では読み込めなかった全ファイルを一覧した単一のエラーで中断します。`--skip-invalid-datasets` 指定時は、読み込めないファイル（および不完全になった分割ドメイン系列の残存メンバー）を除外し、`Conformance_Details`（および標準出力の `warnings`）に警告として記録します。

### 出力・上書き保護・終了コード

- **標準出力**：成功時は `report_paths`、`summary`、`warnings` を含む JSON オブジェクトを1つ出力します。`-o` を省略した場合のみ、`payload` にレポート全文を含めます。エラーは標準エラーに出力します。
- **レポート構成（6 セクション / 6 シート）**：JSON と XLSX は 1 対 1 対応です。
  1. `Conformance_Details` / `Conformance Details`（`engine_version` / `CORE Open Rust Engine Version` に加え、供給された外部辞書ごとに 1 行。）
  2. `Dataset_Details` / `Dataset Details`（物理ファイル単位の `sha256` を含む）
  3. `Issue_Summary` / `Issue Summary`（`(dataset, core_id)` ごとに厳密に 1 件の `{dataset, core_id, message, issues}` レコード。分割データセットの同一ドメインも統合）
  4. `Issue_Details` / `Issue Details`（`executability`・`USUBJID`・`SEQ` に加え study/define_presence 指摘も構造化出力。XLSX は読みやすいフラット列へ展開）
  5. `Rules_Report` / `Rules Report`（`Core.Version` の `version` と、アクティブな standard/version でフィルタした `cdisc_rule_id` / `fda_rule_id` を持つクリーンなエントリ）
  6. `Artifact_Hashes` / `Artifact Hashes`（全入力ファイルとルールの監査一覧。ルールは YAML 原文の `source_sha256` と実行 8 キー正規化 JSON の `definition_sha256` の 2 種を保持）
- **決定論的出力**：実行時刻・経過時間・ファイル更新日時は意図的に出力せず、SHA-256 で再現性を担保します（同一入力から JSON・XLSX ともバイト一致）。
- **上書き保護**：既存の `.json` / `.xlsx` は過去の `core-rs` レポートと確認できた場合のみ上書きし、データセットや無関係なファイルの上書きは拒否します（複数形式出力時に 1 つでも失敗すれば 0 ファイル書き出し）。
- **終了コード**：検証完了時は指摘の有無にかかわらず `0`、設定・入力・保護エラー時は非ゼロを返します。

## `update-cache` — ローカルカタログの取得・更新

CDISC Library API やローカルのルール原本から、オフライン検証用のカタログを構築・更新します。

```sh
core-rs update-cache \
  -c ./catalog -s sdtmig -v 3.4 \
  --additional-ig sdtmig-md:1.0 \
  -ct sdtmct-2025-03-28
```

| オプション | 短縮 / エイリアス | 説明 |
| --- | --- | --- |
| `--cache-path <DIR>` | `-c`, `--cache`, `-ca` | 出力先カタログディレクトリ（必須） |
| `--apikey <KEY>` | — | CDISC Library API キー（環境変数 `CDISC_LIBRARY_API_KEY` 推奨。キャッシュや出力には保存されません） |
| `--standard <NAME>` / `--version <VER>` | `-s` / `-v` | 取得対象の規格とバージョン |
| `--substandard <NAME>` | `-ss` | 下位規格（TIG 用） |
| `--additional-ig <STD:VER>` | （複数回可） | 追加 IG（Define-XML 2.1 のマルチ IG 参照向け） |
| `--controlled-terminology-package <PKG>` | `-ct`（複数回可） | 取得する CT パッケージ |
| `--no-ct-catalog` | — | CT パッケージカタログの取得を省略 |
| `--rules-url <URL>` / `--rules-dir <DIR>` | — | ルール原本 YAML の取得元 |
| `--reference-table <NAME=PATH_OR_URL>` | （複数回可） | 参照テーブルの登録 |
| `--api-base-url <URL>` | — | API ベース URL（既定 `https://library.cdisc.org/api`） |

取得した資産は検証後にコンテンツハッシュ付きパスへ配置され、最後に `index.json` が一括で更新されるため、途中失敗しても既存カタログは壊れません。個別のルール YAML が不正（構文エラーや重複キー）または `Core.Id` を欠く場合、そのルールはスキップしてサマリの `warnings` 配列に記録し、有効なルールのカタログ化を続行します。エンジンの定義検証だけに失敗するルール（例：未対応の演算子）もカタログへ登録したうえで `warnings` に記録します。なお IG / Model / CT の JSON が不正な場合は従来どおり更新全体を失敗させます。

## `self-update` — CLI 本体の更新

GitHub Releases から最新または指定バージョンのバイナリを取得して置き換えます。明示的に実行した場合のみ通信し、置換前に **GitHub のアセットダイジェスト** と **`SHA256SUMS`** の二重検証を行います。

```sh
core-rs self-update --check
core-rs self-update --yes
core-rs self-update --version 0.2.0
```

| オプション | 短縮 / 環境変数 | 説明 |
| --- | --- | --- |
| `--check` | — | バイナリを置き換えずに更新有無だけ JSON 出力 |
| `--version <VER>` | — | 特定バージョン（`0.2.0` または `v0.2.0`）を指定（ダウングレードも可） |
| `--yes` | `-y` | 確認プロンプトなしで置き換えを実行 |
| `--repo <OWNER/REPO>` | `CORE_RS_UPDATE_REPO` | 対象リポジトリ（既定値 `k-nkmt/core_rs`） |
| `--token <TOKEN>` | `GITHUB_TOKEN` | 任意の GitHub トークン（エラー・ヘルプには非表示） |
