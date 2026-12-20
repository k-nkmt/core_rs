# CORE Open Rust Engine (core_rs) ドキュメント

[English](../index.md) | 日本語

## 利用者向けガイド

- [はじめに](getting-started.md) — インストールと最初の検証
- [設計](design.md) — ベースとなる技術構成など
- [データの渡し方](inputs.md) — ファイル読み込み、Arrow テーブル、参照データ
- [結果の確認](results.md) — `status` / `outcome`、欠損時の動作、診断コード
- [エンジンとしての利用（Python）](engine-usage.md) — 上流仕様の部品利用、カスタム YAML、外部判定の組み込み
- [CLI ガイド](cli.md) — 単体 CLI のコマンド・オプション・ローカルカタログ運用

## リファレンス（英語）

- [仕様リファレンス](../spec/index.md) — CDISC 公式仕様（上流）との対応と検証済み実行例
- [Python API リファレンス](../api/index.md) — 関数・クラス・結果フィールドの詳細仕様

## 開発者向け

- [開発者向け情報](developers.md) — テストの再現手順、制限・未実装一覧、細部仕様、Rust ドキュメント

## ライセンス

このプロジェクトは GNU Affero General Public License v3.0 またはそれ以降のバージョンの下でライセンスされています — リポジトリ直下の `LICENSE` を参照してください。このリポジトリに含まれる CDISC 由来のドキュメントや同梱データ（`docs/spec/` や各種参照テーブル等）は MIT ライセンスです。その帰属表示と Rust 依存ライブラリのライセンス全文はリポジトリ直下の `THIRD_PARTY_NOTICES.yml` にまとめています。

```{toctree}
:hidden:
:caption: 利用者向けガイド

getting-started
design
inputs
results
engine-usage
cli
```

```{toctree}
:hidden:
:caption: 開発者向け

developers
```
