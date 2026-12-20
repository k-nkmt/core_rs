"""Build effective published-fixture inputs by overlaying replacement files."""

import json
import shutil
import tempfile
from contextlib import contextmanager
from dataclasses import dataclass
from functools import cache
from pathlib import Path, PurePosixPath

REPLACEMENTS = Path(__file__).resolve().parents[1] / "tests/fixtures/published_replacements"
MANIFEST = REPLACEMENTS / "manifest.json"


@dataclass(frozen=True)
class ReplacementApplication:
    """One file-level change applied while staging a case."""

    path: str
    kind: str
    effect: str
    reason: str
    original: Path
    effective: Path
    replacement: Path | None
    remove: bool
    entry: dict


@dataclass(frozen=True)
class StagedCase:
    """Effective case tree plus provenance for the files that were overlaid."""

    original_root: Path
    effective_root: Path
    rule_directory: Path
    case_directory: Path
    applications: tuple[ReplacementApplication, ...]

    def original_path(self, effective_path):
        relative = effective_path.relative_to(self.effective_root)
        return self.original_root / relative

    def content_source(self, effective_path):
        """Permanent file that supplied the effective bytes for audit output."""
        relative = effective_path.relative_to(self.effective_root).as_posix()
        for application in self.applications:
            if application.path == relative and application.replacement is not None:
                return application.replacement
        return self.original_path(effective_path)


def checked_relative_path(value, label):
    path = PurePosixPath(value)
    if path.is_absolute() or not path.parts or any(part in ("", ".", "..") for part in path.parts):
        raise ValueError(f"{label} must be a safe relative path: {value!r}")
    return path


@cache
def load_manifest(path):
    path = Path(path)
    if not path.is_file():
        return {"files": []}
    return json.loads(path.read_text(encoding="utf-8"))


def _relevant(path, case):
    parts = PurePosixPath(path).parts
    if len(parts) == 2 and parts[0] == case.rule_id:
        return True
    prefix = (case.rule_id, case.polarity, case.directory.name, "data")
    return len(parts) >= 5 and parts[:4] == prefix


@contextmanager
def stage_case(case, *, manifest_path=None):
    """Copy a case's rule and data inputs, then apply file replacements.

    The upstream tree is never edited.  Replacements are ordinary files stored
    under the replacements directory at the same upstream-relative layout, so
    application is only copy/overwrite plus explicitly documented removals.
    """
    manifest_path = Path(manifest_path) if manifest_path is not None else MANIFEST
    replacements_root = manifest_path.parent
    original_rule_directory = case.directory.parent.parent
    original_root = original_rule_directory.parent
    temporary = tempfile.TemporaryDirectory(prefix="published-case-")
    try:
        effective_root = Path(temporary.name) / "upstream"
        rule_directory = effective_root / case.rule_id
        case_directory = rule_directory / case.polarity / case.directory.name
        rule_directory.mkdir(parents=True, exist_ok=True)
        for source in sorted(original_rule_directory.iterdir()):
            if source.suffix in (".yml", ".yaml") and source.is_file():
                shutil.copy2(source, rule_directory / source.name)
        original_data = case.directory / "data"
        if original_data.is_dir():
            shutil.copytree(original_data, case_directory / "data")

        applications = []
        for entry in load_manifest(manifest_path).get("files", []):
            path = entry["path"]
            if not _relevant(path, case):
                continue
            relative = checked_relative_path(path, "replacement target")
            effective = effective_root / relative
            original = original_root / relative
            replacement = None
            if entry.get("remove"):
                if not effective.is_file():
                    raise FileNotFoundError(f"replacement removal target is missing: {path}")
                effective.unlink()
            else:
                replacement = replacements_root / checked_relative_path(
                    entry["replacement"], "replacement file"
                )
                if not replacement.is_file():
                    raise FileNotFoundError(f"replacement file is missing: {replacement}")
                if not effective.is_file():
                    raise FileNotFoundError(f"replacement target is missing: {path}")
                shutil.copy2(replacement, effective)
            applications.append(ReplacementApplication(
                path=path,
                kind=entry.get("kind", "file"),
                effect=entry.get("effect", "input"),
                reason=entry.get("reason", ""),
                original=original,
                effective=effective,
                replacement=replacement,
                remove=bool(entry.get("remove")),
                entry=entry,
            ))
        yield StagedCase(
            original_root=original_root,
            effective_root=effective_root,
            rule_directory=rule_directory,
            case_directory=case_directory,
            applications=tuple(applications),
        )
    finally:
        temporary.cleanup()
