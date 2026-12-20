"""Sphinx configuration for the core_rs documentation."""

from importlib.metadata import PackageNotFoundError, version as metadata_version
from pathlib import Path
import re

project = "CORE Open Rust Engine (core_rs)"
try:
    release = metadata_version("core_rs")
except PackageNotFoundError:
    release = "0.1.0"

extensions = [
    "myst_parser",
    "sphinx.ext.autodoc",
    "sphinx.ext.napoleon",
]

source_suffix = {".md": "markdown"}
root_doc = "index"
exclude_patterns = ["_build", "_source", "_templates", "ja", "Thumbs.db", ".DS_Store"]

templates_path = [str(Path(__file__).resolve().parent / "_templates")]

myst_enable_extensions = ["colon_fence", "deflist", "fieldlist"]

# Keep `--TESTCD`-style variables verbatim instead of en-dash smart quotes.
smartquotes = False
myst_heading_anchors = 4

# The specification pages intentionally use the upstream Rule_Type outline
# (rule-type H2 sections with Columns/Rule Macro/Example H4 subsections), and
# several verbatim upstream YAML blocks contain regex escapes that Pygments
# cannot tokenize strictly. These are structural/source-fidelity warnings,
# not broken links or malformed documents.
suppress_warnings = ["myst.header", "misc.highlighting_failure"]

napoleon_google_docstring = True
napoleon_numpy_docstring = False
napoleon_use_param = True
napoleon_use_rtype = True

autodoc_member_order = "bysource"
autodoc_typehints = "description"
autodoc_typehints_description_target = "documented"
autodoc_preserve_defaults = True

html_theme = "sphinx_book_theme"
html_title = project

_RUST_DOC_LINK = re.compile(r"\[`([^`]+)`\]")
_SINGLE_BACKTICK = re.compile(r"(?<!`)(?<!:)`([^`]+)`(?!`)")


def _literal_text(match):
    content = re.sub(r"\s+", " ", match.group(1)).strip()
    return f"``{content}``"


_PYO3_DOCUMENTED_TYPES = {
    "ReferenceData",
    "DefineMetadata",
    "LibraryMetadata",
    "CtMetadata",
    "ExternalDictionary",
    "StfMetadata",
    "ScopeContext",
    "Plan",
    "DomainCondition",
    "OperationRef",
}


def _is_pyo3_docstring(name, obj) -> bool:
    module = getattr(obj, "__module__", "") or ""
    if module.startswith("core_rs._core_rs") or name.startswith("core_rs._core_rs"):
        return True
    return any(part in _PYO3_DOCUMENTED_TYPES for part in name.split("."))


def _sanitize_pyo3_docstring(app, what, name, obj, options, lines):
    """Convert Rust-doc inline markup in compiled PyO3 docstrings to reST."""
    if not _is_pyo3_docstring(name, obj):
        return
    text = "\n".join(lines)
    text = _RUST_DOC_LINK.sub(_literal_text, text)
    text = _SINGLE_BACKTICK.sub(_literal_text, text)
    lines[:] = text.splitlines()


_FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
_JA_TO_EN_LINK = re.compile(r"\[([^\]]*)\]\(\.\./([^)\s]+?)\.md((?:#[^)\s]*)?)\)")
_EN_TO_JA_LINK = re.compile(r"\[([^\]]*)\]\(ja/([^)\s]+?)\.md((?:#[^)\s]*)?)\)")

_SIDEBARS_EN = {
    "**": [
        "navbar-logo.html",
        "icon-links.html",
        "search-button-field.html",
        "sbt-sidebar-nav.html",
        "en-lang-nav.html",
    ]
}
_SIDEBARS_JA = {
    "**": [
        "navbar-logo.html",
        "icon-links.html",
        "search-button-field.html",
        "sbt-sidebar-nav.html",
        "ja-extra-nav.html",
    ]
}


def _configure_language(app, config):
    """Split the bilingual build by ``-D language=ja`` — command-line
    overrides apply after this file executes and before ``config-inited``."""
    if config.language == "ja":
        if "ja" in config.exclude_patterns:
            config.exclude_patterns.remove("ja")
        config.html_title = f"{config.project}"
        config.html_sidebars = _SIDEBARS_JA
    else:
        config.html_sidebars = _SIDEBARS_EN


def _rewrite_outside_fences(text, pattern, replacement):
    """Rewrite Markdown links line by line, skipping fenced code blocks."""
    lines = text.split("\n")
    fence = None
    for index, line in enumerate(lines):
        run = _FENCE.match(line)
        if fence is not None:
            if (
                run
                and run.group(1)[0] == fence[0]
                and len(run.group(1)) >= fence[1]
                and not run.group(2).strip()
            ):
                fence = None
            continue
        if run:
            fence = (run.group(1)[0], len(run.group(1)))
            continue
        lines[index] = pattern.sub(replacement, line)
    return "\n".join(lines)


def _rewrite_cross_language_links(app, docname, source):
    """Point cross-language ``.md`` links at the other build's HTML —
    the two builds ship side by side under ``docs/_build/html``."""
    if app.config.language == "ja":
        replacement = r'<a href="../\2.html\3">\1</a>'
        source[0] = _rewrite_outside_fences(source[0], _JA_TO_EN_LINK, replacement)
    else:
        replacement = r'<a href="ja/\2.html\3">\1</a>'
        source[0] = _rewrite_outside_fences(source[0], _EN_TO_JA_LINK, replacement)


def setup(app):
    app.connect("autodoc-process-docstring", _sanitize_pyo3_docstring)
    app.connect("config-inited", _configure_language)
    app.connect("source-read", _rewrite_cross_language_links)
