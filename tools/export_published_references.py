#!/usr/bin/env python3
"""Export pinned upstream IG and CT cache data for offline published regression."""

import argparse
import hashlib
import json
import pickle
import re
import pickletools
import subprocess
import tempfile
from pathlib import Path
from urllib.request import urlopen


REVISION = "e4d5b7360015fff90a70892a840a6e173f8cc7af"
BASE = f"https://raw.githubusercontent.com/cdisc-org/cdisc-rules-engine/{REVISION}/resources/cache/"
# Git blob IDs at REVISION. Never accept or execute arbitrary pickle files.
BLOBS = {
    "standards_details": (23073843, "84b1e4ca8ba22690fd0109010ce0c267d8927f6a"),
    "standards_models": (6564834, "357c0f3c496999be064f8cfde3d7bf3c402b3013"),
    "sdtmct-2016-06-24": (4390756, "f75514547e433633dc4b85a61f8791f648f0f1ee"),
    "sdtmct-2017-12-22": (6311759, "718872107f89205426d16d31f39bd00f3a103753"),
    "sdtmct-2020-12-18": (8111026, "344442acfbf86c0a8dab1166bd34e78d775a1dc3"),
    "sdtmct-2023-03-31": (10266727, "5f3da39a7d86b1ffacc14caaea70af2831055516"),
    "sdtmct-2024-09-27": (11328060, "fd11a866617ab36e2b7979d0daf82bb450813816"),
    "sdtmct-2025-03-28": (11594114, "d24a2f66e06a51d56df3670d67a8f7f425b1f443"),
    "sdtmct-2025-09-26": (11970438, "d0b6d6037f83d79339d420cd378617c273e8226a"),
    "sdtmct-2026-09-25": (12308603, "8781761cddfbdf28cca644d7a472de604eee36bc"),
}
DATA_OPS = frozenset("""
    PROTO FRAME STOP MARK MEMOIZE NONE NEWFALSE NEWTRUE BININT BININT1 BININT2
    LONG1 LONG4 BINFLOAT SHORT_BINUNICODE BINUNICODE BINUNICODE8 EMPTY_DICT SETITEM
    SETITEMS EMPTY_LIST APPEND APPENDS EMPTY_TUPLE TUPLE TUPLE1 TUPLE2 TUPLE3
    EMPTY_SET ADDITEMS FROZENSET BINGET LONG_BINGET
""".split())
IG_KEYS = {
    "sdtmig-3-2": "sdtmig/3-2", "sdtmig-3-3": "sdtmig/3-3",
    "sdtmig-3-4": "sdtmig/3-4", "sendig-3-1": "sendig/3-1",
    "sendig-3-1-1": "sendig/3-1-1", "tig-1-0-sdtm": "tig/1-0/sdtm",
}
# Only the models linked by the supported SDTMIGs; TIGs come later.
MODEL_KEYS = {
    "sdtm-1-4": "models/sdtm/1-4",
    "sdtm-1-7": "models/sdtm/1-7",
    "sdtm-2-0": "models/sdtm/2-0",
}


def read_cache(name):
    size, blob_id = BLOBS[name]
    with urlopen(BASE + name + ".pkl", timeout=30) as response:
        raw = response.read(size + 1)
    digest = hashlib.sha1(f"blob {len(raw)}\0".encode() + raw).hexdigest()
    if len(raw) != size or digest != blob_id:
        raise ValueError(f"{name}: cache does not match pinned Git blob")
    for op, _, offset in pickletools.genops(raw):
        if op.name not in DATA_OPS:
            raise ValueError(f"{name}: unexpected pickle opcode {op.name}")
    if offset != len(raw) - 1:
        raise ValueError(f"{name}: unexpected trailing bytes")
    return pickle.loads(raw), hashlib.sha256(raw).hexdigest()


def json_default(value):
    if isinstance(value, (set, frozenset)):
        return sorted(value)
    raise TypeError(f"cannot export {type(value).__name__}")


def ct_json(package, data):
    if data["package"] != package:
        raise ValueError(f"{package}: unexpected cache package ID {data['package']!r}")
    return {
        "version": package.removeprefix("sdtmct-"),
        "codelists": [
            {**entry, "extensible": str(entry["extensible"]).lower()}
            for entry in data["codelists"]
        ],
    }


def cache_package_ids():
    """List the exact *ct-YYYY-MM-DD.pkl filenames at REVISION in cdisc-org."""
    with tempfile.TemporaryDirectory(prefix="core-rs-cache-listing-") as temporary:
        def git(*args):
            return subprocess.check_output(
                ("git", "-C", temporary, *args), text=True,
            ).strip()

        subprocess.check_output(("git", "init", "-q", temporary), text=True)
        git("remote", "add", "origin", "https://github.com/cdisc-org/cdisc-rules-engine.git")
        git("fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", REVISION)
        names = git("ls-tree", "--name-only", REVISION, "resources/cache/").splitlines()
    stems = [name.rsplit("/", 1)[-1].removesuffix(".pkl") for name in names]
    return sorted(stem for stem in stems if re.fullmatch(r".*ct-\d{4}-\d{2}-\d{2}", stem))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="a new, gitignored output directory")
    root = parser.parse_args().output
    if root.exists():
        parser.error("choose a new output directory")

    def write(relative, data):
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("x", encoding="utf-8") as out:
            json.dump(data, out, ensure_ascii=False, default=json_default, separators=(",", ":"))
            out.write("\n")

    igs, digest = read_cache("standards_details")
    hashes = {"standards_details.pkl": digest}
    exports = {}
    for name, key in IG_KEYS.items():
        path = f"library/{name}.json"
        write(path, igs["standards/" + key])
        exports[path] = {"cache": "standards_details.pkl", "key": "standards/" + key}
    del igs
    models, digest = read_cache("standards_models")
    hashes["standards_models.pkl"] = digest
    for name, key in MODEL_KEYS.items():
        path = f"library/{name}.json"
        write(path, models[key])
        exports[path] = {"cache": "standards_models.pkl", "key": key}
    del models
    for package in sorted(BLOBS.keys() - {"standards_details", "standards_models"}):
        data, digest = read_cache(package)
        path = f"ct/{package}.json"
        write(path, ct_json(package, data))
        hashes[package + ".pkl"] = digest
        exports[path] = {"cache": package + ".pkl", "key": package}
    write("sources.json", {"revision": REVISION, "source": BASE, "sha256": hashes, "exports": exports})

    package_ids = cache_package_ids()
    write("ct-catalog.json", {
        "source": f"cdisc-org/cdisc-rules-engine@{REVISION} resources/cache (package filenames only)",
        "package_ids": package_ids,
    })


if __name__ == "__main__":
    main()
