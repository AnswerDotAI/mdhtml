"""Bounded-time, Pandoc-leaning Markdown parser (`md`) with semantic `Document` trees, HTML/GFM/Typst/PDF exporters, template filling, and chunking.

Top-level convenience re-exports for `mdhtml.parse`, `mdhtml.export`, `mdhtml.md`, `mdhtml.typst`, `mdhtml.fill`, and `mdhtml.chunk`. See `doc(mdhtml.parse)` for parsing and rewriting, `doc(mdhtml.export)` / `doc(mdhtml.md)` / `doc(mdhtml.typst)` for exporters, and `doc(mdhtml.fill)` / `doc(mdhtml.chunk)` for templates and chunking.
"""

"""## Parsing and rewriting"""
from .parse import (DASHES, Document, Mdhtml, TemplateDelimiter, blocks, highlight_md, inlines, md2dom, md2mdhtml,
    mdhtml2dom, mdhtml2md, ops, parse_md, parse_wiki, replacements, rewrite, split_frontmatter, wiki2mdhtml, wrap_md)

"""## Exporting"""
from .export import bake_mdhtml, dialect_css, import_mdhtml, math_js, mdhtml2html, meta_table
from .md import md2gfm, mdhtml2gfm
from .typst import mdhtml2pdf, mdhtml2typst

"""## Templates and chunking"""
from .fill import fill_md, frontmatter_data, instantiate, tokens
from .chunk import md_chunks, md_chunks_greedy, md_chunks_structural, md_chunks_structural_batch, score_chunks

__all__ = [
    "Document", "parse_md", "parse_wiki", "import_mdhtml", "TemplateDelimiter", "DASHES",
    "replacements", "mdhtml2dom", "md2dom", "md2mdhtml", "mdhtml2md", "md2gfm", "mdhtml2gfm",
    "bake_mdhtml", "wrap_md", "wiki2mdhtml", "md_chunks", "md_chunks_greedy",
    "md_chunks_structural", "md_chunks_structural_batch", "score_chunks", "ops", "blocks",
    "inlines", "rewrite", "mdhtml2html", "fill_md", "instantiate", "tokens", "frontmatter_data",
    "split_frontmatter", "math_js", "meta_table", "dialect_css", "highlight_md", "mdhtml2typst",
    "mdhtml2pdf",
]
