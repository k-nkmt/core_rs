# CORE Open Rust Engine (core_rs)

English | [日本語](README.ja.md)

> **A Next-Gen Engine.**

This project is a new implementation of an open validation engine in Rust, based on the CDISC Open Rules specification. `core_rs` is simply a shorthand used to distinguish it.
Like the CDISC [reference implementation](https://github.com/cdisc-org/cdisc-rules-engine), it can be used as a CLI application. It can also be embedded as a validation engine in Python or Rust.

## Quick Examples

Using it as an engine (Python library):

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

Output:

```text
['pass', 'fail']
```

Using it as a CLI application (no Python runtime required):
download the executable for your OS from the GitHub Releases page.

```sh
core-rs validate -ca ./catalog -s sdtmig -v 3.4 -d ./submission -o ./report
```

[Documentation](docs/index.md)

## Development Status

The same set of 621 SDTM rules supported by version 1.0 of the reference implementation has been implemented and tested.
Some features that are not used by those rules remain unimplemented. We plan to expand coverage in future updates.

We are not accepting pull requests at this time.
If you have questions about developing or using the project, please contact info@knworx.com.

## License

This project is licensed under the GNU Affero General Public License v3.0 or later. 
Attribution and full license texts for materials derived from MIT-licensed CDISC repositories and for Rust dependencies are collected in [THIRD_PARTY_NOTICES.yml](THIRD_PARTY_NOTICES.yml).
