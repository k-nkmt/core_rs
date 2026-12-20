# CORE Open Rust Engine (core_rs)

[English](README.md) | 日本語

> **A Next-Gen Engine.**

このプロジェクトは CDISC Open Rules の仕様を元に、オープンなバリデーションエンジンを Rustにより新規に実装したものです。`core_rs`は区別のための略称です。  
CDISCによる[リファレンス実装](https://github.com/cdisc-org/cdisc-rules-engine)のようにCLIアプリケーションとしての利用に加えて、Python や Rust のバリデーションエンジンとしても利用できるようになっています。\

## 実行例
エンジンとしての利用 (Python ライブラリ):

```sh
pip install core_rs
```

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator

ae = pa.table({"AESER": ["Y", "Y"], "AEOUT": ["RECOVERED", None]})

check = BooleanLogic.all([
    Operator.equal_to("AESER", value=pa.scalar("Y")),
    Operator.empty("AEOUT"),
])

print(check.collect(ae).to_pylist())
```

出力:

```text
['pass', 'fail']
```

CLIアプリケーション(Python ランタイムは不要)としての利用:
githubのリリースのページからOSにあった実行ファイルをダウンロードしてください。

```sh
core-rs validate -ca ./catalog -s sdtmig -v 3.4 -d ./submission -o ./report
```


[詳細ドキュメント](docs/ja/index.md) 

## 開発について
リファレンス実装のv1.0としてサポートされているものと同じ範囲のルール(SDTM向け621ルール)について実装とテスト済みです。\
エンジンとしては、まだ上記ルールで使用されていない処理に未対応のものもあり、対応範囲の拡大のために今後も更新を予定しています。\

現在はまだプルリクエストは受け付けていません。  
開発や利用に関してご質問や興味がありましたら、info@knworx.com にご連絡ください。

## ライセンス

GNU Affero General Public License v3.0 or later
MIT ライセンスの CDISC リポジトリに由来する資料・同梱データおよび Rust 依存ライブラリの帰属表示とライセンス全文は [THIRD_PARTY_NOTICES.yml](THIRD_PARTY_NOTICES.yml) にまとめています。
