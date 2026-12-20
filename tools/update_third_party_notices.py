"""Refresh the bundled Cargo licenses for the CLI and Python release targets."""

import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

import yaml


ROOT = Path(__file__).resolve().parents[1]
NOTICES = ROOT / "THIRD_PARTY_NOTICES.yml"


def main():
    document = yaml.safe_load(NOTICES.read_text())
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1",
    ], cwd=ROOT))
    external = {
        (p["name"], p["version"]): Path(p["manifest_path"]).parent
        for p in metadata["packages"] if p["source"] is not None
    }
    workflow = yaml.safe_load((ROOT / ".github/workflows/release.yml").read_text())
    dependencies = set()
    collected = {}
    with TemporaryDirectory() as directory:
        for job, package, path in (
            ("cli-build", "core_rs_cli", "crates/core_rs_cli"),
            ("python-wheels", "core_rs_python", "python"),
        ):
            for platform in workflow["jobs"][job]["strategy"]["matrix"]["include"]:
                tree = subprocess.check_output([
                    "cargo", "tree", "--locked", "-p", package,
                    "--target", platform["target"], "-e", "normal",
                    "--prefix", "none", "--format", "{p}",
                ], cwd=ROOT, text=True)
                for line in tree.splitlines():
                    if line.strip():
                        name, version, *_ = line.split()
                        dependencies.add((name, version.removeprefix("v")))
            output = Path(directory) / f"{package}.yml"
            subprocess.run([
                "cargo", "bundle-licenses", "--format", "yaml", "--output", str(output),
            ], cwd=ROOT / path, check=True)
            bundle = yaml.safe_load(output.read_text())
            for entry in bundle["third_party_libraries"]:
                collected[(entry["package_name"], entry["package_version"])] = entry

    libraries = []
    for key in sorted(dependencies & external.keys()):
        entry = collected[key]
        source = external[key]
        overrides = document["license_file_overrides"].get("@".join(key), {})
        for license in entry["licenses"]:
            license_id = license["license"]
            if license_id in overrides:
                license["text"] = (source / overrides[license_id]).read_text()
            if license["text"] in ("", "NOT FOUND"):
                raise SystemExit(f"Missing license text for {key}: {license_id}; add a license_file_overrides entry")
        # cargo-bundle-licenses searches license files, not separate attribution notices.
        notices = {
            file.name: file.read_text()
            for file in sorted(source.iterdir())
            if file.is_file() and file.name.lower().startswith(("notice", "copyright", "authors"))
        }
        if notices:
            entry["additional_notices"] = notices
        libraries.append(entry)

    document["third_party_libraries"] = libraries
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], cwd=ROOT, text=True).strip())
    document["rust_standard_library"] = {
        "toolchain": subprocess.check_output(["rustc", "--version"], cwd=ROOT, text=True).strip(),
        "copyright_library_html": (sysroot / "share/doc/rust/COPYRIGHT-library.html").read_text(),
    }
    yaml.SafeDumper.add_representer(str, lambda dumper, value: dumper.represent_scalar(
        "tag:yaml.org,2002:str", value, style="|" if "\n" in value else None,
    ))
    NOTICES.write_text(yaml.safe_dump(document, allow_unicode=True, sort_keys=False))
    print(f"Collected {len(libraries)} third-party Cargo packages")


if __name__ == "__main__":
    main()
