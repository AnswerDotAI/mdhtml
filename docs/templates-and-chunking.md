---
title: Templates and chunking
description: Parse and fill Mustache-style Markdown templates and split documents into structural chunks
order: 3
module: mdhtml
---

`mdhtml` includes two document-level toolsets built directly on its parser: inert template token recognition and filling, and structure-aware Markdown chunking.

## Template delimiters and tokens

`TemplateDelimiter` configures template token recognition (Mustache, Jinja, or custom delimiters) during `parse_md` and `md2mdhtml`. Recognized tokens lower into inert MDHTML `template` elements without executing anything. `tokens` lists every template token and its byte offsets in document order, and `frontmatter_data` extracts the `formdata:` YAML mapping with string-preserving scalar values.

```python
src = "Hello {{name}}, {{#items}}- {{.}}\n{{/items}}"
toks = tokens(src)
filled = fill_md(src, {"name": "Ada", "items": ["parse", "export"]})
```

{{< doc TemplateDelimiter >}}

{{< doc tokens >}}

{{< doc frontmatter_data >}}

## Filling and instantiating templates

`fill_md` is a pure text-to-text template renderer with no code execution or filesystem I/O. `instantiate` layers frontmatter `formdata:` loading and executes `{python}` active-code blocks (using `execnb` from the `fill` extra) before filling tokens. `instantiate_nb` runs participating cells of a notebook or dialog `.ipynb` template.

{{< doc fill_md >}}

{{< doc instantiate >}}

{{< doc mdhtml.fill.instantiate_nb >}}

## Chunking

Use `md_chunks_structural` (or `md_chunks_structural_batch` for a corpus with one GIL release) to split Markdown hierarchically at parsed top-level block boundaries. `md_chunks_greedy` uses a local boundary-and-length score, `md_chunks` implements the original heading/paragraph splitter, and `score_chunks` evaluates chunk boundary quality against a target word count.

```python
chunks = md_chunks_structural(long_markdown, target_words=500)
score = score_chunks(chunks, target_words=500)
```

{{< doc md_chunks_structural >}}

{{< doc md_chunks_structural_batch >}}

{{< doc md_chunks_greedy >}}

{{< doc md_chunks >}}

{{< doc score_chunks >}}
