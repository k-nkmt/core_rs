#!/usr/bin/env python3
"""Prepare the external data needed for the CORE v1.0 published regression.

Populates, under --upstream-dir (default ``upstream``):

- ``sdtm_rules`` and ``dummy_ex_dicts`` from the pinned core-contributor
  revision (blobless sparse clone);
- ``reference-data-verified`` with Library IG/Model JSON, SDTM CT JSON, and
  ``ct-catalog.json`` exported from the pinned cdisc-org/cdisc-rules-engine
  revision via ``tools/export_published_references.py``.

Existing targets are kept unless --force is given.  If
``tests/fixtures/published_replacements`` is missing locally, pass
--replacements-remote/--replacements-branch to fetch it from a Git branch.
"""

import argparse
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

CORE_CONTRIBUTOR = "https://github.com/cdisc-org/core-contributor.git"
CORE_CONTRIBUTOR_REVISION = "94963e01df448f05bdbbc43a482661d4f30f7dac"
SPARSE_PATHS = ("sdtm_rules", "dummy_ex_dicts")
EXPECTED_RULES, EXPECTED_CASES = 621, 1544


def run(command, **kwargs):
    print("+ " + " ".join(str(part) for part in command))
    subprocess.run(command, check=True, **kwargs)


def populate_upstream(upstream, *, force, dry_run):
    missing = [
        name for name in SPARSE_PATHS
        if force or not (upstream / name).is_dir()
    ]
    if not missing:
        print(f"keep existing {', '.join(SPARSE_PATHS)} under {upstream}")
        return
    if dry_run:
        print(f"would clone core-contributor@{CORE_CONTRIBUTOR_REVISION} "
              f"(sparse: {', '.join(missing)}) into {upstream}")
        return
    upstream.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="core-contributor-") as temporary:
        def git(*args):
            subprocess.run(("git", "-C", temporary, *args), check=True)

        run(("git", "clone", "-q", "--filter=blob:none", "--sparse",
             CORE_CONTRIBUTOR, temporary))
        git("sparse-checkout", "set", *SPARSE_PATHS)
        git("-c", "advice.detachedHead=false", "checkout", "-q", CORE_CONTRIBUTOR_REVISION)
        for name in SPARSE_PATHS:
            target = upstream / name
            if target.exists():
                if not force:
                    print(f"keep existing {target}")
                    continue
                shutil.rmtree(target)
            if (Path(temporary) / name).is_dir():
                shutil.copytree(Path(temporary) / name, target)
                print(f"populated {target}")


def export_references(upstream, root, *, force, dry_run):
    target = upstream / "reference-data-verified"
    if target.is_dir() and not force:
        print(f"keep existing {target}")
        return
    script = root / "tools" / "export_published_references.py"
    if dry_run:
        print(f"would run {script} into a staging dir and move it to {target}")
        return
    if target.exists():
        shutil.rmtree(target)
    staging = target.parent / (target.name + ".staging")
    if staging.exists():
        shutil.rmtree(staging)
    run((sys.executable, str(script), str(staging)))
    staging.rename(target)
    print(f"exported {target}")


def fetch_replacements(root, *, remote, branch, force, dry_run):
    target = root / "tests" / "fixtures" / "published_replacements"
    if target.is_dir() and not force:
        print(f"keep existing {target}")
        return
    if remote is None or branch is None:
        if not target.is_dir():
            print(f"note: {target} is missing; supply --replacements-remote and "
                  "--replacements-branch to fetch it from a Git branch")
        return
    if dry_run:
        print(f"would fetch tests/fixtures/published_replacements from {remote} {branch}")
        return
    with tempfile.TemporaryDirectory(prefix="replacements-") as temporary:
        run(("git", "clone", "-q", "--depth", "1", "--filter=blob:none", "--sparse",
             "--branch", branch, remote, temporary))
        subprocess.run(
            ("git", "-C", temporary, "sparse-checkout", "set", "tests/fixtures/published_replacements"),
            check=True,
        )
        source = Path(temporary) / "tests" / "fixtures" / "published_replacements"
        if not source.is_dir():
            raise ValueError(f"{remote} {branch} does not contain tests/fixtures/published_replacements")
        if target.exists():
            shutil.rmtree(target)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(source, target)
        print(f"fetched {target} from {remote} {branch}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream-dir", type=Path, default=Path("upstream"))
    parser.add_argument("--replacements-remote", help="Git remote hosting the replacements branch")
    parser.add_argument("--replacements-branch", help="branch containing tests/fixtures/published_replacements")
    parser.add_argument("--force", action="store_true", help="replace existing data")
    parser.add_argument("--dry-run", action="store_true", help="print actions without changing anything")
    options = parser.parse_args(argv)

    root = Path(__file__).resolve().parents[1]
    upstream = options.upstream_dir
    populate_upstream(upstream, force=options.force, dry_run=options.dry_run)
    export_references(upstream, root, force=options.force, dry_run=options.dry_run)
    fetch_replacements(
        root,
        remote=options.replacements_remote,
        branch=options.replacements_branch,
        force=options.force,
        dry_run=options.dry_run,
    )

    ct = upstream / "reference-data-verified" / "ct"
    print(f"\nRun the {EXPECTED_RULES}-rule / {EXPECTED_CASES}-case regression:\n\n"
          "uv run --no-sync python tools/check_published_fixtures.py \\\n"
          f"  --library-dir {upstream}/reference-data-verified/library \\\n"
          "  --ct-dir tests/fixtures/published_ct \\\n"
          f"  --ct-dir {ct} \\\n"
          f"  --ct-catalog {upstream}/reference-data-verified/ct-catalog.json \\\n"
          "  --meddra-dir tests/fixtures/published_dictionaries/meddra \\\n"
          "  --whodrug-dir tests/fixtures/published_dictionaries/whodrug \\\n"
          "  --output-dir /tmp/core-rs-published \\\n"
          "  --require-full-match")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
