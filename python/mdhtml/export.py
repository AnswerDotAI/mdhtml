r"""Export semantic `Document` trees and MDHTML fragments to finished HTML, with resolved cross-references, numbering, captions, and syntax highlighting.

Every exporter accepts a `Document`, symbolic MDHTML string, or `fast5ever` DOM without mutating its input. Combine `mdhtml2html` with `dialect_css`, `math_js`, and `meta_table` when assembling standalone HTML pages.

```{python}
from mdhtml import parse_md
html = mdhtml2html(parse_md("# Guide\n\nSome *text*."), toc=True, hl=None)
assert "Guide" in html and not html.warnings
```

Invalid reference targets in `refs='resolve'` mode, unknown heading-numbering schemes, or invalid `cite_style` values raise `ValueError`.
"""
# - order: 2
# - title: HTML export

from __future__ import annotations

import json
from html import escape
from pathlib import Path
from typing import Literal
from urllib.parse import unquote, urlsplit

from ._native import Document, REFTYPES, SCHEMES, parse_colwidths, export_html as _export_html, math_js as _math_js

__all__ = [
    "mdhtml2html", "Html", "import_mdhtml", "image_source", "parse_colwidths",
    "dialect_css", "math_js", "meta_table",
    "ReferenceIndex", "BlockRenderer", "SCHEMES", "REFTYPES",
]

class BlockRenderer:
    "Render blocks with the heading classes inherited from their enclosing blocks."
    unnumbered = unlisted = external_numbering = False

    def _reference_parts(self, node):
        for part in self.index.plan(node['items']):
            if not self.external_numbering and part.get('kind') == 'heading' and part['variant'] not in ('text', 'page') and part['number'] is None:
                raise ValueError(f"heading #{part['target']} has no number; use {{ref=text}}")
            yield part

    def block(self, node, *args):
        "Call the exporter's `_block(node, *args)` with the current `unnumbered` and `unlisted` flags."
        if node.get('tag') == 'a' and (href := node['attrs'].get('href')):
            children = node['children']
            if len(children) == 1 and children[0]['type'] == 'heading':
                heading = children[0]
                link = dict(type='link', attrs=node['attrs'], url=href, children=heading['children'])
                node = dict(node, children=[dict(heading, children=[link])])
            else: self.warnings.append(f'block link to {href!r} left as text')
        return self.with_classes(node, self._block, *args)

    def with_classes(self, node, render, *args):
        "Call `render(node, *args)` with the heading flags inherited from the block or list item."
        classes = node['attrs'].get('class', '').split()
        prev = self.unnumbered, self.unlisted
        self.unnumbered |= 'unnumbered' in classes
        self.unlisted |= 'unlisted' in classes
        try: return render(node, *args)
        finally: self.unnumbered, self.unlisted = prev

def image_source(src):
    "Return (local path, network link) for an image URL. Schemes without a host have neither."
    url = urlsplit(src)
    if url.netloc: return None, src
    return None if url.scheme else unquote(url.path), None

def _fastpylight():
    try: import fastpylight
    except ImportError: return None
    return fastpylight


def _hl_fn(highlight):
    fp = _fastpylight()
    if fp is None and highlight is None: return None
    def go(text, lang, tokens):
        if highlight and (inner := highlight(text, lang)) is not None: return False, inner
        if fp is None: return None
        fn = fp.highlight_ranges if tokens else fp.highlighted_inner
        try: return tokens, fn(text, lang)
        except ValueError: return None  # Unknown language.
    return go


def mdhtml2html(
    src: str | Document,                            # `Document`, symbolic MDHTML string, or `fast5ever` DOM (never mutated)
    dest: str | Path | None = None,                 # Optional output file path to write the rendered HTML
    reftypes: dict | None = None,                   # Override reference-type prefixes (`{prefix: (singular, plural)}`)
    number_headings: str | dict | bool | None = None,# Scheme name, `{lvlText: numFmt}` dict, `False` to disable, or `None` to inherit/auto-number
    hl: Literal["spans", "api"] | None = "spans",   # Code highlighting mode (`'spans'`, `'api'`, or `None` for plain code blocks)
    auto_ids: bool = True,                          # Derive Pandoc-style ids for headings without an authored id?
    toc: bool = False,                              # Prepend a generated table of contents?
    refs: Literal["resolve", "ids", "lenient"] = "resolve", # Cross-reference mode (`'resolve'`, `'ids'`, or `'lenient'`)
    id_prefix: str = "",                            # Prefix applied to every emitted element id and in-fragment href
    fn_salt: str = "",                              # Extra prefix applied to footnote ids (`fn-*`/`fnref-*`)
    hl_lang=None,                                   # Optional `(text, lang) -> lang` callback overriding a fence's language
    code_wrap=None,                                 # Optional `(html, lang, text) -> html | None` callback wrapping highlighted blocks
    gh_ids: bool = False,                           # Derive heading ids using GitHub slugger rules instead of Pandoc rules?
    cite_style: Literal["author-year", "numeric"] | None = None, # Citation style (`None` inherits metadata, defaulting to `'author-year'`)
    highlight=None,                                 # Optional (text, lang) -> inner HTML for non-Markdown languages; None uses the default
    callbacks: dict | None = None,                  # Optional `{node_type: (node, default_html) -> html | None}` callbacks run during export
    unlisted_divs: tuple[str, ...] = (),            # Div classes whose headings should have no TOC entries or automatic ids
) -> Html:                                          # Rendered HTML (`str` subclass) carrying `.warnings`
    """Lower a `Document` or symbolic MDHTML fragment to finished HTML with resolved cross-references, numbering, captions, `{=html}` splicing, and optional code highlighting.

    Open/closed disclosure panels (`div[data-panel]`) lower to `<details>` with their header as `<summary>`. Authored ids also carry `data-id`. Headings with class `unlisted` or inside an `.unlisted` ancestor are omitted from the TOC and automatic ids while keeping any authored id. Pass `auto_ids=False` when combining multiple fragments on one page to avoid derived-id collisions. `refs='ids'` emits target ids as `.xref` links without requiring targets in the fragment; `refs='lenient'` resolves known targets and falls back to `.xref` links with warnings for missing ones. Mdhtml highlights Markdown itself. For other labelled blocks, `highlight` takes priority over optional `fastpylight` (`pip install 'mdhtml[hl]'`). Without either, the exporter leaves the code plain and warns.

    A render callback receives the prepared node and its default HTML. `node["in_link"]` is true inside an enclosing link. Return `None` to keep it or a replacement string to insert verbatim. The exporter does not repair or postprocess replacements.
    """
    document = import_mdhtml(src)
    hl_fn = None if hl is None else _hl_fn(highlight)
    out, warnings = _export_html(document, reftypes, number_headings, hl, toc, refs, id_prefix, fn_salt, hl_lang, code_wrap, hl_fn,
        auto_ids, gh_ids, cite_style, unlisted_divs, callbacks)
    return Html(out, warnings)._write(dest)


class _Export(str):
    def __new__(cls, s: str, warnings: list):
        self = super().__new__(cls, s)
        self.warnings = warnings
        return self

    def __getnewargs__(self): return (str(self), self.warnings)

    def _write(self, dest):
        if dest is not None: Path(dest).write_text(self, encoding="utf-8")
        return self


class Html(_Export):
    "Exported HTML (`str` subclass) carrying the export's `.warnings` list."


def import_mdhtml(src: str | Document) -> Document:
    "Import symbolic MDHTML (or a `fast5ever` DOM) into a semantic `Document`, returning an existing `Document` unchanged."
    if isinstance(src, Document): return src
    return Document.from_mdhtml(src if isinstance(src, str) else src.to_html(),
        frontmatter=getattr(src, 'frontmatter', ''), warnings=list(getattr(src, 'warnings', ())))


from ._native import dialect_css


def math_js(
    fn: str | None = None, # Optional JS function name to emit (omit to render the whole document immediately)
    **opts,                # Extra `katex.render` options merged into the call (e.g. `minRuleThickness=0.06`)
) -> str:                  # JavaScript source rendering MDHTML math carriers with a preloaded `katex` global
    "Emit JavaScript that renders MDHTML math carriers in place using KaTeX, guarded against re-rendering."
    return _math_js(fn, "".join(f", {k}: {json.dumps(v)}" for k, v in opts.items()))


def meta_table(meta: dict[str, str]) -> str:
    "Render a frontmatter `meta` dict as an HTML `<table class=\"frontmatter\">` for prepending to a page."
    rows = "".join(f"<tr><th>{escape(k)}</th><td>{escape(v)}</td></tr>" for k, v in meta.items())
    return f'<table class="frontmatter">{rows}</table>'


"""## Reference indexing

Low-level Rust reference index shared by HTML, GFM, Typst, and DOCX exporters.
"""

from ._native import ReferenceIndex

