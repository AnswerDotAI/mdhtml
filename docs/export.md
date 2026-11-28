---
title: Exporting
description: Export MDHTML to standalone HTML, GitHub Markdown, Typst, and PDF
order: 2
module: mdhtml
---

Every exporter accepts either a parsed `Document` or a symbolic MDHTML string without mutating its input. Cross-references, heading numbers, figure and table captions, and citations resolve through the shared Rust index.

## HTML

`mdhtml2html` lowers a `Document` or MDHTML fragment into finished HTML with resolved cross-references, numbered headings and captions, syntax-highlighted code blocks, and optional table of contents. Combine it with `dialect_css`, `math_js`, and `meta_table` when building standalone HTML pages.

```python
frag = md2mdhtml("# Guide\n\n```python\nprint(1)\n```")
html = mdhtml2html(frag, toc=True)
css = dialect_css()
```

{{< doc mdhtml2html >}}

{{< doc bake_mdhtml >}}

{{< doc dialect_css >}}

{{< doc math_js >}}

{{< doc meta_table >}}

## GitHub Markdown

`md2gfm` converts `md` source directly to GitHub-flavored Markdown. `mdhtml2gfm` starts from an existing `Document` or MDHTML string and resolves numbering, citations, and cross-references with the same rules as HTML export.

{{< doc md2gfm >}}

{{< doc mdhtml2gfm >}}

## Typst and PDF

`mdhtml2typst` emits native Typst markup with live cross-references, numbering, tables, footnotes, and math via `mitex`. `mdhtml2pdf` compiles the emitted Typst to a PDF using the `typst` CLI.

```python
doc = parse_md("# Report\n\nSummary paragraph.")
typst_src = mdhtml2typst(doc)
mdhtml2pdf(doc, "report.pdf")
```

{{< doc mdhtml2typst >}}

{{< doc mdhtml2pdf >}}
