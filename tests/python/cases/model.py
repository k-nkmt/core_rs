"""The specification-case data model."""

from __future__ import annotations

from dataclasses import dataclass


@dataclass
class Case:
    """One rule evaluation with the expected report projection."""

    rule: str
    target: dict
    tables: dict[str, list[dict]]
    expected: dict
    inventory: list[dict] | None = None
