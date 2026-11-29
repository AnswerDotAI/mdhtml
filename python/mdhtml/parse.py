r"""Parse `md` and MediaWiki into immutable semantic `Document` trees, inspect source spans, and rewrite markup selectively.

`parse_md` and `parse_wiki` return a shared immutable `Document` consumed by every exporter (`mdhtml2html`, `mdhtml2gfm`, `mdhtml2typst`, `mdhtml2pdf`). Direct helpers (`md2mdhtml`, `mdhtml2md`, `md2dom`, `wrap_md`) convert strings or mutable `fast5ever` DOMs without managing a `Document` manually.

```{python}
doc = parse_md("# Overview\n\nSee [@sec-setup].\n\n## Setup {#sec-setup}\n\nReady.")
assert not doc.warnings and "sec-setup" in doc.mdhtml()
rewritten = rewrite("Check [docs](old.md).", {"link": lambda n: {"url": n["url"].replace("old.md", "new.md")}})
assert rewritten == "Check [docs](new.md)."
```

Invalid option values, duplicate `TemplateDelimiter.open` strings, non-positive `wrap_md` widths, or unknown `rewrite` field keys raise `ValueError`; invalid `templates` items or `rewrite` callback return types raise `TypeError`.
"""
# - order: 1
# - title: Parsing and rewriting

from __future__ import annotations

import re
from collections.abc import Iterable
from dataclasses import dataclass
from html import escape
from types import MappingProxyType
from typing import Literal

from fast5ever import Element, Node
from ._native import (blocks as _blocks, frontmatter_meta as _frontmatter_meta, inlines as _inlines,
    parse_md as _parse_md, source_nodes as _source_nodes)
from .md import _normalize_offsets

__all__ = [
    "parse_md", "parse_wiki", "Document",
    "md2mdhtml", "Mdhtml", "mdhtml2md", "wiki2mdhtml", "md2dom", "mdhtml2dom", "wrap_md",
    "blocks", "inlines", "rewrite", "replacements", "DASHES", "TemplateDelimiter", "ops",
    "split_frontmatter", "highlight_md",
]

MathMode = Literal["brackets", "dollars", "off"]

# Pandoc-style typography pairs: em/en dashes and ellipsis, guarded against longer punctuation runs
DASHES = ((r"(?<!-)---(?!-)", "—"), (r"(?<!-)--(?!-)", "–"), (r"(?<!\.)\.\.\.(?!\.)", "…"))

_REWRITE_FIELDS = dict(image={"url"}, link={"url"}, math_inline={"tex"})


def _template_args(templates):
    if templates is None: return None
    templates = list(templates)
    if any(not isinstance(x, TemplateDelimiter) for x in templates): raise TypeError("templates must contain TemplateDelimiter objects")
    opens = [x.open for x in templates]
    if len(opens) != len(set(opens)): raise ValueError("each template opening delimiter must be unique")
    return [(x.syntax, x.open, x.close, x.balance, x.form, x.sigils) for x in templates]


def _source_offsets(markdown, parser, **kwargs):
    normalized, offsets = _normalize_offsets(markdown)
    nodes = parser(normalized, **kwargs)
    for node in nodes:
        for k in ("start", "end", "url_start", "url_end"):
            if node.get(k) is not None: node[k] = offsets[node[k]]
    return nodes


"""## Semantic documents

Use `parse_md` for `md` source, `parse_wiki` for MediaWiki source, and `import_mdhtml` (in `mdhtml.export`) to import an existing MDHTML string into a `Document`.
"""


def parse_md(
    markdown: str,                                  # Source text in the `md` dialect
    *,
    math: MathMode = "brackets",                    # Math syntax mode (`'brackets'`, `'dollars'`, or `'off'`)
    bare_autolinks: bool = True,                    # Link bare `http://`/`https://` URLs in prose?
    implicit_figures: bool = False,                 # Promote image-only paragraphs to `<figure>` elements?
    frontmatter: bool = True,                       # Extract leading `---` YAML frontmatter?
    templates: Iterable[TemplateDelimiter] | None = None, # Template delimiters to lower into inert `template` elements
    max_block_depth: int | None = None,             # Maximum nested container depth (`None` uses default limit)
    max_link_paren_depth: int | None = None,        # Maximum nested parenthesis depth in inline link URLs
) -> Document:                                      # Immutable semantic document
    "Parse `md` source into the shared semantic `Document`, normalizing embedded HTML as a complete fragment."
    return _parse_md(markdown, math=math, bare_autolinks=bare_autolinks, implicit_figures=implicit_figures,
        frontmatter=frontmatter, templates=_template_args(templates), max_block_depth=max_block_depth, max_link_paren_depth=max_link_paren_depth)


from ._native import parse_wiki, Document


"""## Direct conversions and DOM

Convert `md` or MediaWiki directly to canonical MDHTML (`Mdhtml`), normalized `md`, or a mutable `fast5ever` DOM.
"""


def md2mdhtml(
    markdown: str,                                  # Source text in the `md` dialect
    *,
    math: MathMode = "brackets",                    # Math syntax mode (`'brackets'`, `'dollars'`, or `'off'`)
    bare_autolinks: bool = True,                    # Link bare `http://`/`https://` URLs in prose?
    implicit_figures: bool = False,                 # Promote image-only paragraphs to `<figure>` elements?
    frontmatter: bool = True,                       # Extract leading `---` YAML frontmatter?
    templates: Iterable[TemplateDelimiter] | None = None, # Template delimiters to recognize
    callbacks: dict | None = None,                  # Render callbacks keyed by block/inline node type
    max_block_depth: int | None = None,             # Maximum nested container depth
    max_link_paren_depth: int | None = None,        # Maximum nested parenthesis depth in inline link URLs
) -> Mdhtml:                                        # Canonical MDHTML fragment carrying `.warnings`, `.frontmatter`, and `.meta`
    "Render `md` source to a canonical `Mdhtml` fragment."
    document = parse_md(markdown, math=math, bare_autolinks=bare_autolinks, implicit_figures=implicit_figures,
        frontmatter=frontmatter, templates=templates, max_block_depth=max_block_depth, max_link_paren_depth=max_link_paren_depth)
    return Mdhtml(document.mdhtml(callbacks=callbacks), document.warnings, document.frontmatter)


class Mdhtml(str):
    "An MDHTML fragment (`str` subclass) carrying `.warnings`, raw `.frontmatter`, and a read-only `.meta` mapping."

    def __new__(
        cls,
        s: str,           # Canonical MDHTML HTML fragment
        warnings: list,   # Parse warnings collected for the fragment
        frontmatter: str, # Raw leading YAML frontmatter string
    ):
        self = super().__new__(cls, s)
        self.warnings, self.frontmatter = warnings, frontmatter
        return self

    @property
    def meta(self) -> MappingProxyType:
        "Read-only frontmatter key/value metadata derived from `.frontmatter`."
        return MappingProxyType(dict(_frontmatter_meta(self.frontmatter)))

    def __getnewargs__(self): return (str(self), self.warnings, self.frontmatter)


def mdhtml2md(
    src: str | Document | Node, # Canonical MDHTML string, `Document`, or `fast5ever` DOM node
) -> str:                       # Deterministic `md` dialect source with frontmatter retained
    "Serialize MDHTML or a `Document` to normalized `md` dialect source, retaining attached frontmatter."
    from .export import import_mdhtml
    return import_mdhtml(src).markdown()


def wiki2mdhtml(
    wikitext: str, # MediaWiki source text
) -> Mdhtml:       # Canonical MDHTML fragment carrying `.warnings` and `.frontmatter`
    "Render MediaWiki source to canonical MDHTML, preserving expansion-dependent constructs as semantic instructions or raw wikitext."
    document = parse_wiki(wikitext)
    return Mdhtml(document.mdhtml(), document.warnings, document.frontmatter)


def md2dom(
    markdown: str,                                  # Source text in the `md` dialect
    *,
    math: MathMode = "brackets",                    # Math syntax mode (`'brackets'`, `'dollars'`, or `'off'`)
    bare_autolinks: bool = True,                    # Link bare `http://`/`https://` URLs in prose?
    implicit_figures: bool = False,                 # Promote image-only paragraphs to `<figure>` elements?
    frontmatter: bool = True,                       # Extract leading `---` YAML frontmatter?
    templates: Iterable[TemplateDelimiter] | None = None, # Template delimiters to recognize
    callbacks: dict | None = None,                  # Render callbacks keyed by block/inline node type
    max_block_depth: int | None = None,             # Maximum nested container depth
    max_link_paren_depth: int | None = None,        # Maximum nested parenthesis depth in inline link URLs
) -> Node:                                          # Mutable `fast5ever` DOM `Document` for the rendered body
    "Render `md` source into a mutable `fast5ever` DOM; use `md2mdhtml` to retain frontmatter."
    return mdhtml2dom(md2mdhtml(markdown, math=math, bare_autolinks=bare_autolinks, implicit_figures=implicit_figures,
        frontmatter=frontmatter, templates=templates, callbacks=callbacks, max_block_depth=max_block_depth, max_link_paren_depth=max_link_paren_depth))


from fast5ever import parse_fragment as mdhtml2dom
from ._native import wrap_md


"""## Source spans and rewriting

Inspect parsed source offsets with `blocks` and `inlines`, edit `md` source selectively via `rewrite`, transform prose with `replacements`, configure inert template recognition via `TemplateDelimiter`, or walk semantic `data-op` nodes with `ops`.
"""


def blocks(
    markdown: str,                                  # Source text in the `md` dialect
    *,
    math: MathMode = "brackets",                    # Math syntax mode (`'brackets'`, `'dollars'`, or `'off'`)
    implicit_figures: bool = False,                 # Promote image-only paragraphs to figures?
    templates: Iterable[TemplateDelimiter] | None = None, # Template delimiters to recognize
    nested: bool = False,                           # Include blocks nested inside containers?
) -> list[dict]:                                    # Block span dicts with `type`, `start`, `end`, `depth`, and node fields
    "Report parsed block source spans, using the same figure and template-token promotion as rendering."
    return _blocks(markdown, math=math, implicit_figures=implicit_figures, templates=_template_args(templates), nested=nested)


def inlines(
    markdown: str,                                  # Source text in the `md` dialect
    *,
    math: MathMode = "brackets",                    # Math syntax mode (`'brackets'`, `'dollars'`, or `'off'`)
    bare_autolinks: bool = True,                    # Recognize bare URLs as links?
    templates: Iterable[TemplateDelimiter] | None = None, # Template delimiters to recognize
) -> list[dict]:                                    # Inline span dicts in document order with character `start`/`end` offsets and `depth`
    "Report every inline construct and plain `text` run in document order with character offsets into `markdown`."
    return _source_offsets(markdown, _inlines, math=math, bare_autolinks=bare_autolinks, templates=_template_args(templates))


def rewrite(
    markdown: str,                                  # Source text in the `md` dialect
    callbacks: dict,                                # Mapping of block/inline node type to `cb(node) -> None | str | dict`
    *,
    math: MathMode = "brackets",                    # Math syntax mode (`'brackets'`, `'dollars'`, or `'off'`)
    templates: Iterable[TemplateDelimiter] | None = None, # Template delimiters to recognize
    implicit_figures: bool = False,                 # Promote image-only paragraphs to figures?
) -> str:                                           # Rewritten `md` source with untouched regions byte-identical
    """Rewrite block and inline nodes through callbacks keyed by node type, leaving untouched regions byte-identical.

    Each callback receives the parsed node dict plus `node['source']`. Return `None` to keep it unchanged, a replacement string to replace the full span, or a field dict (`{'url': ...}` for inline `link`/`image`, `{'tex': ...}` for `math_inline`) to edit just that subspan.
    """
    nodes = _source_offsets(markdown, _source_nodes, math=math, templates=_template_args(templates), implicit_figures=implicit_figures)
    edits, replaced = [], 0
    for node in nodes:
        t, start, end = node["type"], node["start"], node["end"]
        callback = callbacks.get(t)
        if callback is None or start < replaced: continue
        if t in ("image", "link") and node.get("form") != "inline": continue
        node["source"] = markdown[start:end]
        replacement = callback(node)
        if replacement is None: continue
        if isinstance(replacement, str):
            edits.append((start, end, replacement))
            replaced = end
            continue
        if not isinstance(replacement, dict): raise TypeError(f"{t} callback must return None, str, or dict")
        allowed = _REWRITE_FIELDS.get(t, set())
        unknown = replacement.keys() - allowed
        if unknown: raise ValueError(f"unknown {t.replace('_inline', '')} replacement field: {sorted(unknown)[0]}")
        if any(not isinstance(value, str) for value in replacement.values()): raise TypeError(f"{t} replacement fields must be strings")
        if t in ("image", "link") and "url" in replacement: edits.append((node["url_start"], node["url_end"], replacement["url"]))
        if t == "math_inline" and "tex" in replacement:
            n = len(node["delimiter"])
            edits.append((start + n, end - n, replacement["tex"]))
    for start, end, replacement in sorted(edits, reverse=True): markdown = markdown[:start] + replacement + markdown[end:]
    return markdown


def replacements(
    *pairs: tuple[str, str], # `(regex_pattern, replacement)` pairs applied sequentially to plain-text runs
):
    "Build a `text` render callback applying regex/replacement `pairs` to plain text, e.g. `callbacks={'text': replacements(*DASHES)}`."
    pats = [(re.compile(p), r) for p, r in pairs]
    def cb(node, html):
        txt = node["text"]
        for p, r in pats: txt = p.sub(r, txt)
        return None if txt == node["text"] else escape(txt, quote=False)
    return cb


@dataclass(frozen=True)
class TemplateDelimiter:
    "A template syntax lowered to semantic instructions in inert MDHTML `template` elements."
    syntax: str                                   # Syntax label recorded in `data-op` (e.g. `'mustache'`, `'jinja'`)
    open: str                                     # Opening delimiter literal (e.g. `'{{'`)
    close: str                                    # Closing delimiter literal (e.g. `'}}'`)
    balance: tuple[str, str] | None = None        # Optional `(open_char, close_char)` pair to balance inside a token
    form: Literal["auto", "inline", "block"] = "auto" # Placement rule (`'auto'`, `'inline'`, or `'block'`)
    sigils: tuple[str, str, str] | None = None    # Optional `(open, inverted, close)` range sigils, e.g. `('#', '^', '/')`

    def __post_init__(self):
        if not isinstance(self.syntax, str) or not self.syntax: raise ValueError("template syntax must be a non-empty string")
        if not isinstance(self.open, str) or not self.open: raise ValueError("template open delimiter must be a non-empty string")
        if not isinstance(self.close, str) or not self.close: raise ValueError("template close delimiter must be a non-empty string")
        if self.form not in {"auto", "inline", "block"}: raise ValueError("template form must be 'auto', 'inline', or 'block'")
        if self.balance is not None:
            if not isinstance(self.balance, tuple) or len(self.balance) != 2 or any(not isinstance(x, str) or len(x) != 1 for x in self.balance):
                raise ValueError("template balance must be a pair of single characters")
            if self.balance[0] == self.balance[1]: raise ValueError("template balance characters must differ")
        if self.sigils is not None:
            if not isinstance(self.sigils, tuple) or len(self.sigils) != 3 or any(not isinstance(x, str) or not x for x in self.sigils):
                raise ValueError("template sigils must be a (open, inverted, close) triple of non-empty strings")
            if len(set(self.sigils)) != 3: raise ValueError("template sigils must be distinct")


def ops(
    node: Node,               # `fast5ever` DOM node to walk
    syntax: str | None = None,# Optional syntax prefix filter (e.g. `'mustache'`)
    inner_first: bool = False,# Yield nested inner operations before their enclosing operation?
) -> list[Element]:           # Matching `data-op` elements, including those inside `<template>` contents
    "Collect semantic `data-op` elements from a `fast5ever` DOM, descending into inert `<template>` contents."
    found = []
    def visit(node):
        op = node.attrs.get("data-op") if isinstance(node, Element) else None
        match = op is not None and (syntax is None or op.partition(":")[0] == syntax)
        if match and not inner_first: found.append(node)
        content = node.content
        for child in content.children if content is not None else node.children: visit(child)
        if match and inner_first: found.append(node)
    visit(node)
    return found


"""## Helpers"""

from ._native import split_frontmatter, highlight_md
