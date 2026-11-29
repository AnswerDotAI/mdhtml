r"""Export `md` source or semantic `Document` trees as GitHub-flavored Markdown (GFM).

Both `md2gfm` and `mdhtml2gfm` resolve cross-references, numbering, captions, and citations through the shared Rust index without mutating their input, retaining complete YAML frontmatter.

```{python}
gfm = md2gfm("# Intro\n\nSee [@sec-a].\n\n## Details {#sec-a}\n\nDone.")
assert "Details" in gfm and not gfm.warnings
```

Invalid reference targets, heading-numbering schemes, or `cite_style` values raise `ValueError`.
"""
# - order: 3
# - title: GitHub Markdown export

from __future__ import annotations

import os
from hashlib import sha256
from pathlib import Path
from typing import Literal

from fastcore.xtras import from_data_url

from .export import import_mdhtml

__all__ = ["md2gfm", "mdhtml2gfm", "Md"]


def _normalize_offsets(src: str) -> tuple[str, list[int]]:
    out, offsets = [], [0]
    i = 0
    while i < len(src):
        start = i
        if src[i] == "\r":
            n = 2 if i + 1 < len(src) and src[i + 1] == "\n" else 1
            ch = "\n"
            i += n
        else:
            ch = src[i]
            i += 1
        out.append(ch)
        offsets.extend([start] * (len(ch.encode()) - 1))
        offsets.append(i)
    return "".join(out), offsets


class _GfmFiles:
    def __init__(self, imgdir, imgbase, link): self.imgdir, self.imgbase, self.link = imgdir, imgbase, link

    def rewrite(self, url, image):
        if image and self.imgdir is not None and (parsed := from_data_url(url)): return self._extract_img(*parsed)
        return self.link(url) if self.link is not None else None

    def _extract_img(self, data, mime):
        ext = {"image/jpeg": "jpg", "image/svg+xml": "svg"}.get(mime, mime.rpartition("/")[2])
        self.imgdir.mkdir(parents=True, exist_ok=True)
        path = self.imgdir/f"{sha256(data).hexdigest()[:12]}.{ext}"
        path.write_bytes(data)
        return Path(os.path.relpath(path, self.imgbase)).as_posix()


def md2gfm(
    src: str,                                       # Source text in the `md` dialect
    dest: str | Path | None = None,                 # Optional output file path
    reftypes: dict | None = None,                   # Override reference-type prefixes
    number_headings: str | dict | bool | None = None,# Heading numbering scheme, `False`, or `None`
    math: Literal["brackets", "dollars", "off"] = "brackets", # Math syntax mode
    implicit_figures: bool = False,                 # Promote image-only paragraphs to figures?
    templates=None,                                 # Optional `TemplateDelimiter` sequence
    tmpl=None,                                      # Optional `(node) -> str | None` renderer for semantic operations
    raw: tuple[str, ...] = ("md", "gfm"),           # Raw block/inline formats to pass through verbatim
    imgdir: str | Path | None = None,               # Optional directory to extract `data:` URI images into
    link=None,                                      # Optional `(url) -> str | None` URL rewriter
    cite_style: Literal["author-year", "numeric"] | None = None, # Citation style (`None` inherits metadata)
) -> Md:                                            # Exported GFM (`str` subclass) carrying `.warnings`
    "Convert `md` source directly to GitHub-flavored Markdown through the shared `Document` representation."
    from .parse import parse_md
    document = parse_md(src, math=math, implicit_figures=implicit_figures, templates=templates)
    return mdhtml2gfm(document, dest=dest, reftypes=reftypes, number_headings=number_headings, tmpl=tmpl, raw=raw, imgdir=imgdir, link=link,
        cite_style=cite_style)


def mdhtml2gfm(
    src,                                            # `Document`, symbolic MDHTML string, or `fast5ever` DOM
    dest: str | Path | None = None,                 # Optional output file path
    reftypes: dict | None = None,                   # Override reference-type prefixes
    number_headings: str | dict | bool | None = None,# Heading numbering scheme, `False`, or `None`
    tmpl=None,                                      # Optional `(node) -> str | None` renderer for semantic operations
    raw: tuple[str, ...] = ("md", "gfm"),           # Raw block/inline formats to pass through verbatim; others are omitted
    imgdir: str | Path | None = None,               # Optional directory to extract `data:` URI images into
    link=None,                                      # Optional `(url) -> str | None` URL rewriter for non-extracted URLs
    cite_style: Literal["author-year", "numeric"] | None = None, # Citation style (`None` inherits metadata, defaulting to `'author-year'`)
) -> Md:                                            # Exported GFM (`str` subclass) carrying `.warnings`
    "Export a `Document` or symbolic MDHTML as GitHub-flavored Markdown with shared Rust numbering, citations, and reference text."
    document = import_mdhtml(src)
    prepared = document.bake(reftypes=reftypes, number_headings=number_headings, links=False, cite_style=cite_style)
    if imgdir is not None or link is not None:
        files = _GfmFiles(None if imgdir is None else Path(imgdir), Path(dest).parent if dest is not None else Path("."), link)
        prepared = prepared.map_urls(files.rewrite)
    result = Md(prepared.markdown(gfm=True, raw=raw, tmpl=tmpl), prepared.warnings)
    if dest is not None: Path(dest).write_text(result, encoding="utf-8")
    return result


class Md(str):
    "Exported Markdown (`str` subclass) carrying the export's `.warnings` list."

    def __new__(
        cls,
        s: str,         # Exported Markdown text
        warnings: list, # Export warning strings
    ):
        self = super().__new__(cls, s)
        self.warnings = warnings
        return self

    def __getnewargs__(self): return (str(self), self.warnings)

