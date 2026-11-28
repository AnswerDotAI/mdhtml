---
title: Parsing and rewriting
description: Parse md and MediaWiki into semantic Documents, inspect source spans, and rewrite markup
order: 1
module: mdhtml
---

`mdhtml` parses `md` (its Pandoc-leaning Markdown dialect) and MediaWiki into a shared immutable `Document`. All exporters (`mdhtml2html`, `mdhtml2gfm`, `mdhtml2typst`, `mdhtml2docx`) consume either a `Document` or symbolic MDHTML.

## Semantic documents

Use `parse_md` for `md` source, `parse_wiki` for MediaWiki source, and `import_mdhtml` to turn an existing MDHTML string into a `Document` (or pass through an existing `Document` unchanged).

```python
doc = parse_md("# Overview\n\nSee [@sec-setup].\n\n## Setup {#sec-setup}\n\nReady.")
doc.warnings
doc.meta
frag = doc.mdhtml()
```

`Document` exposes `.meta`, `.frontmatter`, `.warnings`, `.blocks`, and `.footnotes`. Call `.prepare(...)` to compute numbering, citations, and bibliography layout while keeping native reference fields, or `.bake(...)` to resolve references in place.

{{< doc parse_md >}}

{{< doc parse_wiki >}}

{{< doc import_mdhtml >}}

{{< doc Document >}}

{{< doc Document.from_mdhtml >}}

{{< doc Document.mdhtml >}}

{{< doc Document.markdown >}}

{{< doc Document.prepare >}}

{{< doc Document.bake >}}

{{< doc Document.index >}}

{{< doc Document.map_urls >}}

## Direct conversions and DOM

When you only need an MDHTML string, normalized `md`, or a mutable `fast5ever` DOM, use the direct conversion functions. `md2mdhtml` returns an `Mdhtml` string subclass carrying `.warnings`, `.frontmatter`, and `.meta`.

```python
frag = md2mdhtml("# Title\n\nSome *text*.")
dom = md2dom("# Title\n\nSome *text*.")
md = mdhtml2md(frag)
```

{{< doc md2mdhtml >}}

{{< doc mdhtml2md >}}

{{< doc wiki2mdhtml >}}

{{< doc md2dom >}}

{{< doc mdhtml2dom >}}

{{< doc wrap_md >}}

## Source spans and rewriting

`blocks` and `inlines` report source character offsets and parsed node types for every top-level block and inline construct. `rewrite` edits `md` source selectively through callbacks keyed by block or inline node type, leaving untouched regions byte-identical.

```python
out = md2mdhtml("One -- two...", callbacks={"text": replacements(*DASHES)})
rewritten = rewrite("Check [docs](old.md).", link=lambda n: n["source"].replace("old.md", "new.md"))
```

{{< doc blocks >}}

{{< doc inlines >}}

{{< doc rewrite >}}

{{< doc replacements >}}

{{< doc ops >}}

## Helpers

{{< doc split_frontmatter >}}

{{< doc highlight_md >}}
