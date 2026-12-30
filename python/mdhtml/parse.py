r"""Parse `md` and MediaWiki into immutable semantic `Document` trees, inspect source spans, and rewrite markup selectively.

`parse_md` and `parse_wiki` return a shared immutable `Document` consumed by every exporter (`mdhtml2html`, `mdhtml2gfm`, `mdhtml2typst`, `mdhtml2pdf`). Direct helpers (`md2mdhtml`, `mdhtml2gfm`, `md2dom`, `wrap_md`) convert strings or mutable `fast5ever` DOMs without managing a `Document` manually.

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
from fastcore.meta import delegates
from fastcore.tools import replace_spans
from ._native import (blocks as _blocks, frontmatter_meta as _frontmatter_meta, inlines as _inlines,
    parse_md as _parse_md, source_nodes as _source_nodes, template_arg as _template_arg)
from .export import _Export

__all__ = [
    "parse_md", "parse_wiki", "Document",
    "md2mdhtml", "Mdhtml", "wiki2mdhtml", "md2dom", "mdhtml2dom", "wrap_md",
    "blocks", "inlines", "rewrite", "replacements", "DASHES", "dashes", "TemplateDelimiter", "ops",
    "split_frontmatter", "highlight_md",
]

MathMode = Literal["brackets", "dollars", "off"]

# Pandoc-style typography pairs: em/en dashes and ellipsis, guarded against longer punctuation runs
DASHES = ((r"(?<!-)---(?!-)", "—"), (r"(?<!-)--(?!-)", "–"), (r"(?<!\.)\.\.\.(?!\.)", "…"))


def dashes(s):
    "`s` with `--`, `---` and `...` replaced by an en dash, an em dash and an ellipsis"
    for pat,rep in DASHES: s = re.sub(pat, rep, s)
    return s


def _template_args(templates):
    if templates is None: return None
    templates = list(templates)
    if any(not isinstance(x, TemplateDelimiter) for x in templates): raise TypeError("templates must contain TemplateDelimiter objects")
    return [x._arg for x in templates]


def _normalize_offsets(src: str) -> tuple[str, list[int]]:
    out, offsets = [], [0]
    for i,ch in enumerate(src):
        if ch == "\r" and src.startswith("\n", i+1): continue
        out.append("\n" if ch == "\r" else ch)
        offsets.extend([i] * (len(ch.encode()) - 1))
        offsets.append(i+1)
    return "".join(out), offsets


def _source_offsets(markdown, parser, **kwargs):
    if markdown.isascii(): return parser(markdown, **kwargs)
    normalized, offsets = _normalize_offsets(markdown)
    nodes = parser(normalized, **kwargs)
    for node in nodes:
        for k in ("start", "end", "url_start", "url_end"):
            if node.get(k) is not None: node[k] = offsets[node[k]]
        if "extent" in node: node["extent"] = tuple(offsets[i] for i in node["extent"])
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
    "Parse `md` source into the shared semantic `Document`, importing each raw HTML block separately."
    return _parse_md(markdown, math=math, bare_autolinks=bare_autolinks, implicit_figures=implicit_figures,
        frontmatter=frontmatter, templates=_template_args(templates), max_block_depth=max_block_depth, max_link_paren_depth=max_link_paren_depth)


from ._native import parse_wiki, Document


"""## Direct conversions and DOM

Convert `md` or MediaWiki directly to MDHTML (`Mdhtml`) or a mutable `fast5ever` DOM.
"""


@delegates(parse_md, but='return')
def md2mdhtml(
    markdown: str,                                  # Source text in the `md` dialect
    *,
    callbacks: dict | None = None,                  # Render callbacks keyed by block/inline node type
    **kwargs
) -> Mdhtml:                                        # MDHTML fragment carrying `.warnings`, `.frontmatter`, and `.meta`
    "Render `md` to MDHTML. Each callback returns markup that fits the node’s position or `None` to keep the default."
    return _to_mdhtml(parse_md(markdown, **kwargs), callbacks)


def _to_mdhtml(document, callbacks=None):
    return Mdhtml(document.mdhtml(callbacks=callbacks), document.warnings, document.frontmatter)


class Mdhtml(_Export):
    "An MDHTML fragment (`str` subclass) carrying `.warnings`, raw `.frontmatter`, and a read-only `.meta` mapping."

    def __new__(cls, s: str, warnings: list, frontmatter: str):
        self = super().__new__(cls, s, warnings)
        self.frontmatter = frontmatter
        return self

    @property
    def meta(self) -> MappingProxyType:
        "Read-only frontmatter key/value metadata derived from `.frontmatter`."
        return MappingProxyType(dict(_frontmatter_meta(self.frontmatter)))

    def __getnewargs__(self): return (str(self), self.warnings, self.frontmatter)


def wiki2mdhtml(wikitext: str) -> Mdhtml:
    "Render MediaWiki source to MDHTML, preserving expansion-dependent constructs as semantic instructions or raw wikitext."
    return _to_mdhtml(parse_wiki(wikitext))


@delegates(md2mdhtml, but='return')
def md2dom(
    markdown: str,                                  # Source text in the `md` dialect
    **kwargs
) -> Node:                                          # Mutable `fast5ever` DOM `Document` for the rendered body
    "Parse the rendered body into a mutable `fast5ever` DOM. Use `md2mdhtml` to retain frontmatter."
    return mdhtml2dom(md2mdhtml(markdown, **kwargs))


from fast5ever import parse_fragment as mdhtml2dom
from ._native import wrap_md as _wrap_md


@delegates(parse_md, but='return')
def wrap_md(
    markdown: str,            # Source text in the `md` dialect
    width: int | None = None, # Target columns including container prefixes, or `None` to unwrap
    **kwargs
) -> str:
    "Reflow paragraphs using the same options as `parse_md`. Leave paragraphs containing multiline inline atoms intact."
    return _wrap_md(markdown, width, templates=_template_args(kwargs.pop('templates', None)), **kwargs)


"""## Source spans and rewriting

Inspect parsed source offsets with `blocks` and `inlines`, edit `md` source selectively via `rewrite`, transform prose with `replacements`, configure inert template recognition via `TemplateDelimiter`, or walk semantic `data-op` nodes with `ops`.
"""


def blocks(
    markdown: str,                                  # Source text in the `md` dialect
    *,
    math: MathMode = "brackets",                    # Math syntax mode (`'brackets'`, `'dollars'`, or `'off'`)
    templates: Iterable[TemplateDelimiter] | None = None, # Template delimiters to recognize
    nested: bool = False,                           # Include blocks nested inside containers?
) -> list[dict]:                                    # Block span dicts with `type`, `start`, `end`, `depth`, and node fields
    "Report parsed block source spans, including template-token promotion."
    return _blocks(markdown, math=math, templates=_template_args(templates), nested=nested)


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
) -> str:                                           # Rewritten `md` source with untouched regions byte-identical
    """Rewrite block and inline nodes through callbacks keyed by node type, leaving untouched regions byte-identical.

    Each callback receives the parsed node dict plus `node['source']`. Return `None` to keep it unchanged, a replacement string to replace the full span, or a field dict (`{'url': ...}` for inline `link`/`image`, `{'tex': ...}` for `math_inline`) to edit just that subspan.
    """
    nodes = _source_offsets(markdown, _source_nodes, math=math, templates=_template_args(templates))
    edits, replaced = [], 0
    for node in nodes:
        t, start, end = node["type"], node["start"], node["end"]
        callback = callbacks.get(t)
        if callback is None or start < replaced or node.get("form") == "reference": continue
        replacement = callback(dict(node, source=markdown[start:end]))
        if replacement is None: continue
        if isinstance(replacement, str):
            edits.append(((start, end), replacement))
            replaced = end
            continue
        if not isinstance(replacement, dict): raise TypeError(f"{t} callback must return None, str, or dict")
        for field, value in replacement.items():
            if field == "url" and t in ("image", "link"): span = node["url_start"], node["url_end"]
            elif field == "tex" and t == "math_inline":
                n = len(node["delimiter"])
                span = start + n, end - n
            else: raise ValueError(f"unknown {t.replace('_inline', '')} replacement field: {field}")
            if not isinstance(value, str): raise TypeError(f"{t} replacement fields must be strings")
            edits.append((span, value))
    return replace_spans(markdown, edits)


def replacements(*pairs: tuple[str, str]):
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
        arg = _template_arg(self.syntax, self.open, self.close, self.form, self.balance or (), self.sigils or ())
        object.__setattr__(self, '_arg', arg)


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
