# mdhtml

`mdhtml` is a Rust markup parser with a Python API and document-conversion tools. It parses `md`, this project's Markdown dialect, into a semantic Document shared by importers and exporters. MDHTML is its browser-readable HTML encoding. The Rust crate provides the typed model, bounded scanners, diagnostics, numbering, reference analysis and serializers.

The Python package is `mdhtml` on PyPI. The Rust package is `mdhtml-crate` on crates.io, where the name `mdhtml` belongs to an unrelated crate. Add `mdhtml-crate = "0.2"` as the Rust dependency. Its library name is `mdhtml`, used in code as `use mdhtml::`.

The default Rust `dom` feature enables fast5ever-backed HTML import and finished-HTML processing. Use `mdhtml-crate = { version = "0.2", default-features = false }` for direct md/wikitext parsing, source inspection, reference baking and GFM and MDHTML output without fast5ever. Embedded HTML stays opaque on that direct path.

The parser preserves document structure and attributes in a tree. It does not preserve the original source text for round-tripping. The `md` dialect draws on CommonMark and GFM. Where extensions disagree, it generally follows Pandoc. The exceptions are explained below. [docs/DIALECT.md](docs/DIALECT.md) specifies the authoring rules, output format, and converter requirements. We use *Markdown* for the general family of formats, and specific names (`md`, CommonMark, GFM) for particular dialects; familiar parameter and attribute names such as `markdown=` remain unchanged.

mdhtml is largely implemented using AI, except for the tests. The tests are largely adapted from [`cmark-gfm`](https://github.com/github/cmark-gfm), [PHP Markdown Extra](https://github.com/michelf/php-markdown), [kramdown](https://github.com/gettalong/kramdown), [Pandoc](https://github.com/jgm/pandoc), and [Mistlefoot](https://github.com/AnswerDotAI/mistlefoot/). Credit for mdhtml really belongs to the authors of these tests, and of the CommonMark docs, which is where the hard work was done.

## Why not exactly CommonMark

The dialect deviates from CommonMark for three reasons:

- **Text should render the way it reads.** CommonMark lazy continuation includes an unprefixed line in the preceding quote or list. Setext syntax turns a paragraph followed by `---` into a heading. Two invisible trailing spaces produce a hard break, although editors often strip them. The `md` dialect omits all three rules. Use `\` at line end for a hard break.
- **Pasting must be safe.** Raw HTML is limited to elements that `md` can emit, conventional phrasing tags, and custom elements. Other tags render as literal text, including well-formed `<style>` and `<script>` tags. CSS affects the whole document. A pasted style rule could otherwise restyle the application displaying the `md`. Scripts could execute in that application. Use an explicit `{=html}` fence when you intend to include unrestricted HTML.
- **Rarely used syntax has a maintenance cost.** HTML error recovery can consume text after malformed markup. A bogus comment can consume text up to the next `>`, and an unclosed `<!--` can consume the rest of the document. Here, malformed input remains visible as literal text or receives a closing delimiter and a warning. The dialect also omits setext headings, abbreviation and attribute-list definitions, and grid tables. Use the supported alternatives: `:::` divs, ATX headings, raw `<abbr>`, and HTML tables.

## Implemented syntax

- Core block syntax: paragraphs, ATX headings, thematic breaks, block quotes, ordered/unordered lists, indented code, raw HTML, link reference definitions. An image alone on a line is also a block, and needs no blank lines around it.
- Tables: GFM/PHP Extra pipe tables with alignment. Prefer explicit widths such as `{: colwidths="1fr 3fr"}`. Unequal separator dash counts provide shorthand (`-|---` requests a 25% / 75% split); equal counts leave sizing automatic. Explicit `colwidths` overrides dash widths. Use raw HTML for tables with row spans, column spans, or block content in cells. Table elements are included in the HTML subset.
- GFM: task lists, `~~x~~` strikethrough, angle autolinks, and bare autolinks. Bare URL and email autolinking is on by default. Disable it with `bare_autolinks=False`. Explicit CommonMark angle autolinks remain enabled.
- Code: backtick/tilde fenced code blocks, info strings, and Pandoc-style code attributes.
- HTML-in-md: elements that `md` can emit, conventional phrasing tags (`u`, `kbd`, `b`, `i`, `ins`, `s`), and custom elements. Other tags render as literal text. `{=html}` raw blocks pass arbitrary HTML through.
- HTML comments stay in HTML and GitHub Markdown. The reader ignores their contents and keeps the surrounding line breaks.
- Math: use `\(...\)` inline. The default `brackets` mode accepts `\[` and `$$` as block fences, including beside a list marker. A single formula occupying a whole line, such as `$$x$$`, is also a block. `1. $$x$$` and `$$a$$ and $$b$$` are text. Use `dollars` to also recognize inline `$...$`, `on` to keep bracket delimiters for client-side renderers such as KaTeX, or `off` to disable math parsing. An id on a closing fence, such as `\]{#eq-energy}`, requests equation numbering on export. Cite it with `[@eq-energy]`.
- Attributes and inline spans: Pandoc/kramdown-style `{#id .class key="value"}`, block IALs `{: ...}`, span IALs, superscript `^x^`, subscript `~x~`, and highlight `==x==`.
- Lists: a blank line between items starts a new list. An indented block after a blank still belongs to the preceding item. Numbered lists start at `1.` and can resume after an intervening block. Repeating `1.` displays 1 each time.
- Definition lists: a `Term` line immediately followed by single-line `: definition` entries. Definitions contain inline content only. Adjacent definition lists merge into one `dl`.
- Footnotes: `[^id]` refers to a `[^id]:` definition. As in lists, the text beside the marker has no `<p>` wrapper. Indented continuation paragraphs keep theirs.
- Abbreviations: raw `<abbr title="...">` is in the HTML subset (there is no definition syntax).
- Fenced divs: Pandoc/Quarto/Djot-style `:::` containers with attributes or a single class word.
- Panels: `::: callout-note` (also `tip`, `important`, `warning`, `caution`) creates a callout. Add `collapse="true"` or `collapse="false"` for initially closed/open disclosure, or use `::: details` without a callout kind. The first heading is the panel title, not a document heading. These normalize to `div[data-panel]` with an optional `header` title and independent `data-callout` / `data-disclosure` properties. Ordinary divs stay ordinary.
- Raw passthrough: a Pandoc-style raw attribute names the payload's format. Use exactly `{=name}` as a fenced code block's info string or immediately after inline code. Both forms render as an inert `<script type="application/vnd.mdhtml.raw" data-format="name">`. Payload text stays literal unless it contains an HTML script-data hazard. [The dialect specification](docs/DIALECT.md#converter-specific-raw-data) defines the encoding rule.
- Template tokens: Jinja, Mustache, or other configured delimiters. Token recognition is opt-in. Tokens become semantic operations in inert HTML template elements. Overlapping opening delimiters use the longest match. Optional balanced scanning handles nested expressions.
- Cross-references: Quarto-style bracketed references to identified elements. `[@sec-pay]` renders as `<a data-ref href="#sec-pay"></a>`. Each converter resolves the reference for its output format. `[-@sec-pay]` adds the independent `bare` token. `[Clause @sec-pay]` supplies override text. `[@sec-a; @sec-b]` groups references in a `span` marked with `data-refs`. A trailing `{ref=page}` selects the `page` variant. The parser never resolves numbers or checks that targets exist.
- Bibliographies: `::: bibliography` contains a definition list. Each term supplies citation-author text, an id, and optional `year` text. Each definition supplies a formatted `md` entry. Citations use the existing reference syntax, with author-year or numeric presentation.
- Table captions and figures: place `: caption {attrs}` immediately after the table's last row, with no blank line. This uses Quarto's caption format but requires the caption to follow the table. The attributes apply to the table. With `implicit_figures=True`, a block image becomes a Figure with a structured caption and plain-text image alt. The image's id and classes move to the Figure. Both the caption and original alt are retained by MDHTML encoding.
- Inline footnotes: pandoc-style `^[an inline note]`, numbered together with `[^id]` references.

## Attributes

A braced group is an attribute list only when it starts with `:`, `#`, `.`, or a `key=value` pair. Other braced groups remain ordinary text, as in `use {braces} freely`. The marker forms follow Pandoc: `{#id .class key="value"}`. The colon form follows kramdown: `{: ...}`. A bare word in a colon-marked list is ignored, but the parser still consumes the list.

Attribute lists attach to:

- Headings: `# Head {#h}`. The parser emits only authored ids. During export, `mdhtml2html` generates ids for other headings unless `auto_ids=False`. It uses Pandoc-style ids derived from the heading text: lowercase, punctuation removed, and spaces replaced by hyphens. Duplicates receive suffixes such as `-1`.
- Fenced code: in the info string, `python {.numberLines}` after the opening fence.
- Fenced divs: in the `:::` opener.
- Tables: a trailing list on the glued `: caption` line applies to the table.
- Link reference definitions: `[r]: /url "title" {.external}` applies the attributes to every link resolved through that reference.
- Any block, through a standalone inline attribute list (IAL) line `{: ...}`. An IAL directly below a paragraph ends it and applies to it, even if text follows on the next line. It can also follow another block, such as a table. Without a block immediately above, an IAL can modify the block immediately below. Blank lines on both sides make an IAL literal text. Paragraph attributes require a standalone IAL. A brace group at the end of a paragraph's text is always literal.
- Inline constructs, when the list follows immediately with no space: spans `[x]{.c}`, links, images, code spans, emphasis, strong, strikethrough, superscript, subscript, highlight, and math.

Write attributes for raw HTML blocks in the HTML itself. `md` attribute lists do not apply to these blocks.


## Usage

### In the browser

The npm package `@answerdotai/mdhtml` runs the same parser in the browser, through WebAssembly. Call `init` once to load the module. `md2mdhtml` then converts Markdown to MDHTML, and `renderInto` puts HTML on the page:

```js
import init, {md2mdhtml, renderInto} from '@answerdotai/mdhtml'

await init()
const html = md2mdhtml('**Hello** $x$', {math: 'dollars'})
const added = renderInto(document.querySelector('#reply'), html)
```

`math` and `templates` have the same values and defaults as in Python. For invalid options JavaScript throws a `RangeError` with the same message as Python's `ValueError`. Pass each template delimiter as an object, such as `{syntax: 'mustache', open: '{{', close: '}}', sigils: ['#', '^', '/']}`.

Convert the whole text and call `renderInto` again as more arrives. It keeps the elements at the start that come out the same as in the last call for that element, with any text selected in them. It replaces everything from the first difference and returns the new elements, for you to highlight or typeset. You can change what's inside the elements, but leave them in place.

The output isn't sanitized. If you don't trust the source, filter the HTML before it goes on the page, for example with DOMPurify: `renderInto(el, DOMPurify.sanitize(md2mdhtml(source)))`.

For client-side previews of streaming LLM output, [mdhtml-lite](lite/README.md) provides a small JavaScript parser without WASM. Its [preview dialect](lite/dialect-mini.md) covers basic `md`; applications replace the preview with full mdhtml output when streaming finishes.

Install via pip to get both the Python API and the `md2mdhtml` CLI:

```bash
pip install mdhtml
```

The base install has no syntax-highlighter dependency. Install `mdhtml[hl]` for fastpylight highlighting and the theme assets used by `md2html` and `viewmd`:

```bash
pip install 'mdhtml[hl]'
```

The CLI reads `md` from stdin or from an optional file path and writes an MDHTML fragment to stdout:

```bash
echo '# Hello' | md2mdhtml
md2mdhtml input.md > out.html
md2mdhtml --math=on input.md > out.html
md2mdhtml --math=dollars input.md > out.html
md2mdhtml --implicit-figures input.md > out.html
md2mdhtml --no-bare-autolinks input.md > out.html
```

### HTML pages

`md2html` converts `md` to a complete HTML page. It resolves reference text, numbers headings and captions, and displays mustache tokens as styled pills. It highlights fences labelled `md` or `markdown` itself and uses the optional fastpylight extra for other languages. Mermaid.js renders code fences marked `mermaid` as diagrams. The page includes the required assets: `dialect_css`, light and dark fastpylight themes, KaTeX, and `math_js`.

Without `--out`, the command writes the page under `~/.cache/md2html/` and opens it in a browser. Local images are inlined to make the page independent of their paths. When piped, the command writes to stdout. Use `--out -` to select stdout at a terminal too. `--fragment` emits only the body. `--frontmatter` recognizes a leading metadata block, described below.

Choose how to render references:

- `--refs=ids` is the default. Links display their target ids without requiring the targets to exist.
- `--refs=resolve` numbers references and raises on a broken reference.
- `--refs=lenient` numbers references that resolve and warns about the others.

```bash
md2html input.md
md2html examples/sample.md
md2html --refs=lenient draft.md
md2html --number-headings=legal --toc input.md --out out.html
md2html --theme=onedark --hl=api input.md --out -
```

### Browser viewer

`viewmd` opens an HTML page in a browser with these controls:

- A theme picker and light/dark toggle.
- A collapsible table of contents that tracks the current section while scrolling. Its layout responds to the viewport breakpoint. Use ☰ to pin it open or closed.
- Fold triangles on headings. Shift-click also folds the section's subsections.
- Copy buttons on code blocks.

The viewer renders Mermaid diagrams in place. It recognizes frontmatter by default. Use `--no-frontmatter` to leave that text unprocessed. It applies `DASHES` typography to plain text for en dashes, em dashes, and ellipses. References default to `--refs=lenient`.

Use `--head` to inline additional `.css` and `.js` files. `examples/sample.css` and `examples/sample.js` demonstrate styling the sample's custom attributes.

Pass a `.ipynb` file to view a Jupyter notebook. Code cells appear as highlighted Python blocks. A bordered `output` section below each cell shows its stored outputs. Streams, results, and tracebacks appear as text. HTML display objects, such as DataFrames, render as HTML. Images are inlined. Markdown cells support cross-references, footnotes, math, and frontmatter. See `examples/nbsample.ipynb` for a demonstration.

Use `--fill` to view a Markdown or notebook template filled from its `formdata`. This executes the template's participating code, as `fillmd` does. Unresolved fields remain visible and produce warnings. Filled notebooks use exported messages when any exist, otherwise non-pinned messages.

In Solveit dialogs, each prompt appears in a bordered `prompt` section. Its AI reply is indented below it in a `reply` section. Tool calls encoded as fastllm fenced JSON blocks appear as folded details with code-span labels.

```bash
viewmd README.md
viewmd draft.md --refs=ids
viewmd examples/sample.md --head examples/sample.css --head examples/sample.js
viewmd examples/nbsample.ipynb
viewmd template.ipynb --fill
```

### Filling templates

`fillmd` fills an `md` template from frontmatter `formdata:` and an optional YAML values file. YAML scalar values remain strings. The command executes the template's `{python}` blocks and writes the filled `md` to stdout or `--out`.

Use `--lenient` for staged fills. Unresolved tokens remain in the document and produce warnings instead of errors. Code execution requires `execnb`, installed by `pip install 'mdhtml[fill]'`. Other filling operations work without this dependency.

A dialog or notebook `.ipynb` can also be a template. Its code cells are the executable blocks, except those marked `eval: false`. Rendered cell outputs replace the cell source in the filled document. Message selection follows aidialog's `export_filter`: use exported messages when any exist, otherwise use non-pinned messages. A leading frontmatter message supplies `formdata:` and is not included in the output.

```bash
fillmd offer.md --data matter.yml --out offer-filled.md
fillmd offer.md --lenient
fillmd report.ipynb --out report.md
```

### Notebook READMEs

`mdhtml-readme` creates README.md from a notebook without requiring Quarto. It reads `ship-path` and `readme-nb` from `ship.toml` or `[tool.fastship]` (or `nbs_path` and `readme_nb` from `[tool.nbdev]`) in the nearest project config. The default notebook path is `ship/index.ipynb` (or `nbs/index.ipynb`).

The command uses stored outputs and does not execute code. It omits `hide` cells and removes `#|` directive lines. Embedded images are saved beside the output in `README_files/`, with names based on their content hashes. Repeated runs produce identical bytes.

The output begins with `<!-- WARNING: THIS FILE WAS AUTOGENERATED! DO NOT EDIT! -->`. Use `--head` to replace that comment or `--head ''` to remove it.

```bash
mdhtml-readme
mdhtml-readme notes/overview.ipynb --out docs/overview.md
```

### Reflowing prose

`mdhtml-wrap` reflows paragraphs without changing headings, tables, code, math, raw HTML, or other non-prose blocks. Without a width, it removes soft source wrapping. `--width`/`-w` wraps to that column, including list and quote prefixes. Explicit `\` hard breaks are preserved. A line is not broken where the next one would start another block, so some lines can be longer than the width. If reflowing a paragraph would turn part of it into another block, the paragraph is left unchanged.

A named file is replaced atomically. Input from stdin or `-` is written to stdout. Use `-i.bak` to copy the original file before replacing it.

```bash
mdhtml-wrap README.md
mdhtml-wrap -w 88 README.md
mdhtml-wrap -w 88 -i.bak README.md
cat README.md | mdhtml-wrap -w 88
```


## Python API

Conversion names always state both representations as `x2y`: `md`, `mdhtml`, `wiki`, `gfm`, `html`, `typst`, `pdf`, or `dom`. Operations within one representation keep ordinary names such as `blocks`, `rewrite`, and `fill_md`.

```python
from mdhtml import md2mdhtml

html = md2mdhtml(r"\(x^2\)")
html_for_katex = md2mdhtml(r"\(x^2\)", math="on")
html_with_dollars = md2mdhtml("$x$", math="dollars")
html_with_inferred_structure = md2mdhtml(markdown, implicit_figures=True)
html_without_bare_links = md2mdhtml(markdown, bare_autolinks=False)
```

`wrap_md(markdown, width=None)` provides paragraph reflowing in Python. It preserves unrelated source text. Inline code, link targets, math, and other indivisible inline constructs are not split across lines.

`md2mdhtml` returns a `str` subclass with a `warnings` list. Warnings identify unclosed `:::` divs, code fences, math blocks, raw HTML containers, and comments by their opening line number. The renderer closes these constructs at the end of input. A viewer can display the page and its warnings. Both `md2mdhtml` and `md2html` print warnings to stderr.

The result's `frontmatter` holds the complete recognized fenced YAML, including nested values, comments, and quoted strings. `meta` is a derived read-only mapping of simple top-level string values. Frontmatter recognition is on by default; pass `frontmatter=False` to disable it. Recognized frontmatter is removed from the document body and retained by GFM export.

A frontmatter block starts with `---`, begins with a mapping entry after any blank lines or comments, and ends with `---` or `...`. Recognition does not validate the YAML payload. A leading `---` followed by prose rather than a mapping remains a thematic break. `split_frontmatter(source)` returns the recognized YAML payload without fences and the remaining body. Structured form data uses the existing string-preserving YAML loader.

`md2html --frontmatter` uses `meta` to title the page and prepend a metadata table. `viewmd` enables this by default. Use `meta_table(meta)` to build the table separately.

### Semantic documents

`parse_md` and `parse_wiki` return an immutable native `Document`. Pass it directly to HTML, GFM, Typst or DOCX exporters without serializing and reimporting it:

```python
from mdhtml import parse_md, mdhtml2gfm, mdhtml2html, mdhtml2typst

document = parse_md('## Intro {#sec-intro}\n\nSee [@sec-intro].\n')
html = mdhtml2html(document)
gfm = mdhtml2gfm(document)
typst = mdhtml2typst(document)
```

`document.blocks` and `document.footnotes` expose semantic dictionaries for custom exporters. Each node has a `type`, flat `attrs`, and its actual content:

- Panels have `kind`, `disclosure`, optional `title`, and block `body`.
- Images have `alt`, `url` and `title`. An image alone on a line is an `image_block`, a paragraph whose one child is the `image`.
- Figures have block `body`, inline `caption`, and `caption_text`. Tables have ordered `head`/`rows`/`foot`, a shared `columns` count, and block-capable cells.
- Text beside a list marker or footnote label and bare prose in tables and definitions are `plain`. Separate paragraphs are `paragraph`.
- `math_inline` and `math_block` both have `tex`. References have symbolic `items`, each with a target, tokens and optional authored prefix.
- Operations have `syntax`, `action`, `name`, block-capable `args`, and an optional selected `content` argument index. Their operands are inert unless a renderer explicitly uses them.

`document.bake(...)` returns a new Document with assigned numbers and reference text computed in Rust. It accepts `reftypes`, `number_headings`, `refs`, `links` and `cite_style`. `document.index(...)` supplies target information. `document.prepare(...)` returns `(document, index)` with citation text and bibliography layout prepared, retaining symbolic cross-references. Typst and DOCX render the index's shared plan of ordinary inline content and native `reference_field` instructions. Section and page fields remain live.

`document.mdhtml(callbacks=...)` encodes MDHTML. For GitHub Markdown, use `mdhtml2gfm(document)` or call `document.bake(links=False).gfm()` directly. `document.map_urls(callback)` returns a rewritten Document and leaves operation operands inert. Complete YAML, derived `meta` and `warnings` remain attached.

`Document.from_mdhtml(...)` and `import_mdhtml(...)` import symbolic MDHTML. Finished numbered output is not symbolic interchange input. Import normalizes a complete HTML5 fragment, not individual tag strings. Source positions and spellings remain available separately through `blocks`, `inlines`, and `rewrite`.

### Citations and bibliographies

```markdown
The method builds on [@howard2018]. [@howard2018]{ref=text} report the results. See also [see @merity2017, p. 3].

::: bibliography
Howard and Ruder {#howard2018 year=2018}
: Jeremy Howard and Sebastian Ruder. 2018. *Universal Language Model Fine-tuning for Text Classification*. Proceedings of ACL.

Merity et al. {#merity2017 year=forthcoming}
: Stephen Merity et al. *Regularizing and Optimizing LSTM Language Models*.
:::
```

The term is explicit citation-author text. `year` is an optional string, including values such as `2018a`, `n.d.` or `forthcoming`. The definition is the complete formatted entry. No author names, dates, or publication fields are inferred from prose. Bibliography generators own entry formatting, author abbreviation and date disambiguation. Definitions use the dialect's existing single-line definition syntax.

`[@howard2018]` produces `(Howard and Ruder, 2018)`. `{ref=text}` selects `Howard and Ruder (2018)`. `[-@howard2018]` suppresses the author and produces `(2018)`. Prefix and suffix text are supported per item, as in `[see @howard2018, p. 3; @merity2017]`. Ordinary cross-references also retain suffix text.

Use frontmatter `cite_style: numeric`, or `cite_style='numeric'` on an exporter, for `[1]` citations and numbered entries. Author-year is the default. Numbers follow bibliography order across the document, all entries remain included, and citation groups retain their authored order. HTML, GFM, Typst, PDF, DOCX and terminal output share the Rust preparation machinery. Exporter options override frontmatter.

Bibliography entries expose `attrs`, inline `author`, optional `year` and block `body` in `Document.blocks`. Symbolic MDHTML retains these fields. Preparation lowers bibliography layout to ordinary blocks and citations to ordinary text and links. A prepared document no longer contains the original citation data. Change styles by preparing the original document again.

An entry requires an id and author text. A malformed bibliography, duplicate target id, unknown citation style, or invalid reference produces a conversion error. `refs='lenient'` preserves unresolved references as ids with warnings. Citation groups cannot mix bibliography entries and other targets. A narrative citation requires one work and no prefix. Citations do not support `page`, `leaf`, or `rel`.

### md chunks

Choose among three chunking algorithms:

- `md_chunks` uses the original text-based H2/H3/H4/paragraph algorithm.
- `md_chunks_structural` applies those passes only at parsed top-level block boundaries.
- `md_chunks_greedy` chooses parsed boundaries using a local length-and-boundary score.

All three return the same format with heading breadcrumbs. Each chunk records its original boundary independently of copied headings. `score_chunks` adds the mean boundary penalty to the mean absolute difference from the target visible-word count.

```python
from mdhtml import md_chunks_structural, score_chunks

chunks = md_chunks_structural(markdown, target_words=700)
# [{'md': '# Topic\n\n...', 'start': 'h1'}, ...]
result = score_chunks(chunks, target_words=700, length_scale=50)
```

In Rust, `document_chunk_ranges_structural` writes a `Document` to GFM once and returns `(gfm, chunks)`. Each chunk has a UTF-8 byte range into `gfm` and a heading prefix. The output includes frontmatter and footnotes. Chunk ranges exclude footnote definitions. `document_chunks_structural` returns the chunk contents instead. For Markdown already stored as text, use `md_chunk_ranges_structural` to get offsets into that exact text.

### MediaWiki import

`wiki2mdhtml` parses MediaWiki source into the shared `Document` model and renders MDHTML. It handles headings, paragraphs, emphasis, lists, internal and external links, simple tables, math, references, and media links. Supported literal HTML includes spans, superscripts, subscripts, line breaks, and block quotes.

Comments, categories, behavior switches, and media source details remain identifiable in the document structure. Downstream cleanup can use them to apply article policy.

Complex wikitext tables that cannot become structured tables are parsed as visible text. Table markers may remain in the output. Nested links, templates, math, and formatting still become ordinary document nodes. Extension blocks and unsupported block HTML remain inert raw `{=wikitext}` nodes.

```python
from mdhtml import wiki2mdhtml

html = wiki2mdhtml("== Life ==\n\n'''Alan Turing''' was a [[mathematician]].")
```

The importer never expands templates. Balanced calls become instructions such as `<template data-op="mediawiki:transclude" data-name="lang">…</template>`. Ordered and named arguments become child elements marked with `data-arg`. Parser functions, magic words, parameters, and module invocations use distinct `mediawiki:*` operations.

Calls that produce partial wikitext syntax, such as `{{!}}`, remain raw-wikitext nodes. A table containing such a call cannot become a structured table. Its surrounding content is still parsed.


### Template tokens

`TemplateDelimiter` recognizes template-language tokens without executing them. The semantic `Operation` records syntax, action and name separately from its inert operands. MDHTML encodes these as `template[data-op="syntax:action"][data-name="name"]` with marked operand containers. MDHTML does not retain source delimiters or sigils.

```python
from mdhtml import TemplateDelimiter, md2mdhtml

delims = [
    TemplateDelimiter("mustachebare", "{{{", "}}}"),
    TemplateDelimiter("mustache", "{{", "}}"),
]
html = md2mdhtml("Hello {{ name }} and {{{ bio }}}", templates=delims)
```

This produces:

```html
<p>Hello <template data-op="mustache:value" data-name="name"></template> and <template data-op="mustachebare:value" data-name="bio"></template></p>
```

The longest matching opening delimiter takes precedence, regardless of configuration order. Opening delimiters must be unique. Syntax names can be shared. Use `balance=("{", "}")` for expressions with nested braces:

```python
expressions = [TemplateDelimiter("expression", "${", "}", balance=("{", "}"))]
html = md2mdhtml('${make({"x": 1})}', templates=expressions)
```

`form="auto"`, the default, makes a token on an otherwise blank source line a block and an embedded token inline. `form="inline"` always keeps the token inline. `form="block"` recognizes it only on its own line.

Set `sigils=("#", "^", "/")` to recognize mustache section markers. Values and section markers map to `mustache:value`, `mustache:section`, `mustache:inverted`, and `mustache:end`. `mdhtml.mustache.MUSTACHE` provides this configuration. Another `TemplateDelimiter` can express the same operations with different source syntax.

For previews, `mustache_pill` renders tokens as spans with CSS classes. Inside tables, it uses full-width marker rows. `dialect_css()` supplies the styles. This displays the template without executing it and is the default in `viewmd`. For `md2gfm`, use `mustache_code` to wrap tokens in code spans.

`mdhtml.fill` fills templates using mustache's data rules. `fill_md(src, data)` substitutes variables and resolves section ranges according to each value's type:

- A falsy value removes the section.
- A dictionary includes the section once, using that dictionary as its scope.
- A list repeats the section for each item.
- `{{^}}` inverts the section condition.

A section is valid only when its markers are siblings in the parsed DOM. Missing fields remain byte-identical for a later fill. Use `strict` to raise on missing fields instead.

`instantiate(src, data)` also gathers data from frontmatter `formdata:` and YAML files. YAML scalars remain strings. It executes `` ```{python} `` blocks through `execnb` and includes each block's result in the document. Template code runs only during instantiation.

`tokens(src)` returns every token in document order, including its spans, classification, and placement. Use the `fillmd` CLI for file-to-file template filling.

```python
from mdhtml import md2mdhtml, mdhtml2html, fill_md, instantiate
from mdhtml.mustache import MUSTACHE, mustache_pill

src = "Pay {{amt}} to {{name}}.\n\n{{#grants}}\nGrant {{d}}: {{n}} shares.\n{{/grants}}\n"
preview = mdhtml2html(md2mdhtml(src, templates=MUSTACHE, callbacks={"operation": mustache_pill}))
signed = fill_md(src, dict(amt="$1", name="Sam", grants=[dict(d="Jan", n="100"), dict(d="Jul", n="50")]))
```

The result remains `md` that can contain unresolved template tokens. A partially filled document is still a valid template. For example, fill the grant details now and the signing dates in a later call.

### Mutable MDHTML DOM

`md2dom` converts user-authored `md` to a mutable [fast5ever](https://github.com/AnswerDotAI/fast5ever) DOM. This forgiving import path normalizes provisional HTML, including malformed nesting; that recovery behavior is not the definition of valid `md`. fast5ever uses html5ever's WHATWG parsing and serialization with an arena tree:

```python
from mdhtml import mdhtml2dom, md2dom, ops

doc = md2dom("Hello *world*")
paragraph = doc.children[0]
paragraph.attrs["class"] = "intro"
em = paragraph.children[1]
em.replace_child(mdhtml2dom("everyone"), em.children[0])
paragraph.append_child(mdhtml2dom("!"))
html = doc.to_html()
```

Use `mdhtml2dom(source)` when the input is already MDHTML. Both functions parse in an HTML `body` fragment context, as required by the dialect. Inserting a `Document` inserts its children, following DocumentFragment semantics. Inserting a node from another tree copies it. Fast5ever's README documents `name`, `attrs`, `children`, `parent`, `text`, `to_html()`, `to_text()`, and the mutation methods.

`ops(doc, syntax=None, inner_first=False)` returns the DOM's `data-op` elements. It traverses inert `template.content` and ordinary children. Pass a syntax such as `"mediawiki"` to filter the results. Set `inner_first=True` to process nested operations before their containers.

The returned nodes support fast5ever mutation. `node.detach()` removes a node. `node.replace(mdhtml2dom("<em>replacement</em>"))` replaces it with an MDHTML fragment. Use `md2dom` for a block-level `md` replacement.

### md rewriting

`rewrite` changes `md` source without regenerating the rest of the document. Callbacks are keyed by any `blocks` or `inlines` node type. Every block, inline construct, and run of plain `text` can be rewritten. A callback returns `None` to leave a node alone, a string to replace the whole node, or a dict to replace one named field of a `link`, `image` or `math_inline` node.

This converts inline dollar math to bracket math:

```python
from mdhtml import rewrite

def bracket_math(node):
    if node["delimiter"] != "$": return None
    return rf"\({node['tex']}\)"

markdown = rewrite(markdown, {"math_inline": bracket_math}, math="dollars")
```

An image callback can save a data URL and replace only its destination. The alt text, title, attributes, and original spacing are preserved.

```python
from base64 import b64decode
from pathlib import Path
from mdhtml import rewrite

def save_image(node):
    if not node["url"].startswith("data:image/png;base64,"): return None
    path = Path("images/plot.png")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b64decode(node["url"].split(",", 1)[1]))
    return {"url": path.as_posix()}

markdown = rewrite(markdown, {"image": save_image})
```

Any node type can take a callback. This masks every code span with the same number of X characters. Offsets in the rest of the text stay valid:

```python
masked = rewrite(markdown, {"code": lambda node: "X" * len(node["source"])})
```

Callbacks run in source order, parents before children, including nested blocks. A construct inside one that a callback replaced with a string gets no callback; returning `None` allows its children to be visited. `rewrite` validates all edits and applies them using offsets in the original document. Exceptions from callbacks propagate unchanged.

Every callback node retains its `blocks` or `inlines` metadata, plus `source`, with block line ranges converted to character offsets. Its common fields are:

- `type`: the callback name, such as `heading`, `code_block`, `text`, `link`, `image` or `math_inline`.
- `source`: the exact source text for the construct.
- `start`, `end`: half-open character offsets into the original Python string.
- `depth`: the enclosing container count for blocks, or enclosing inline construct count for inlines, as in the inspection APIs.

Block `source` covers complete physical lines, including container prefixes and any terminating newline. Replacements are literal: no prefixes or newlines are restored automatically. Block-specific fields such as `fence_start` and `fence_end` remain line indices. Recognized frontmatter is left untouched.

Template tokens have one source owner. Auto tokens retain their exact inline source and metadata, even when rendered as standalone blocks. Explicit `form="block"` tokens use block source ranges and are opaque leaves: inline/text callbacks do not run inside them, including when another configured inline opener overlaps their syntax.

An `image` node has:

- `form`: currently always `inline`.
- `alt`: plain alt text.
- `url`: the decoded image destination.
- `title`: decoded title text, or `None`.

An image callback may return `{"url": "new destination"}`. Other image fields are read-only. Reference-style images such as `![alt][id]` are not callback targets.

A `link` node has the same `form`, `url`, and `title` fields as an image, and its callback may likewise return `{"url": "new destination"}`. Reference-style links are not callback targets.

A `math_inline` node has:

- `delimiter`: `\(` or, in dollars mode, `$`.
- `tex`: content without delimiters.

A math callback may return `{"tex": "new TeX"}` to preserve the delimiters, or a string to replace the entire construct. Dollar math is recognized only with `math="dollars"`, using the same dollar rules as rendering.

Inline callbacks are confined to inline-capable prose regions. Code, raw HTML, block math, and link reference definitions stay opaque to them; raw HTML's template tokens are the exception. Block callbacks can replace those blocks as a whole. Nodes inside link text, paragraphs, headings, lists, block quotes, definition bodies, footnotes, and pipe tables are supported.

### Callbacks

Render callbacks receive the same semantic dictionaries as `Document.blocks`, plus the node's default MDHTML. Return `None` to keep the default or return replacement MDHTML. Callbacks are keyed by `type`, including `panel`, `reference`, `element`, `element_inline`, and `operation` alongside the ordinary block and inline types.

Child callbacks run before their enclosing node. Operation operands remain inert. Image callbacks receive textual `alt`, `url` and `title`; callbacks do not run inside attributes. An `image` callback replaces the image alone, wherever it is. An `image_block` callback replaces the whole block, paragraph tags included. A Figure has structured `body` and `caption` fields independent of its images. Figure callbacks receive the rendered Figure as their default HTML, without source-image snapshots or separately rendered child fields.

Operation callbacks receive `syntax`, `action`, `name`, `args`, `content`, and `form` (`inline`, `block`, or `row`). Each argument has a name and block content; `content` is the selected argument's index or None. Document table projections and HTML row callbacks also include the enclosing table's `columns` count for full-width preview rows. Markdown template callbacks do not receive this HTML placement context.

A `text` callback receives each plain-text run in `node["text"]`. It never receives code, math, raw payloads, or alt/attribute text. Use it for typographic rewriting. `replacements(*pairs)` builds the callback from regex/replacement pairs and handles MDHTML escaping.

`DASHES` supplies Pandoc-style replacements: `--` for an en dash, `---` for an em dash, and `...` for an ellipsis. Apply them with `md2mdhtml(src, callbacks={"text": replacements(*DASHES)})`.

```python
from fastpylight import highlight
from mdhtml import md2mdhtml

def highlight_code(node, default_html):
    if node["lang"] != "python": return None
    return highlight(node["text"], node["lang"]) + "\n"

html = md2mdhtml(markdown, callbacks={"code_block": highlight_code})
```

Callbacks can also render bracket math as MathML:

```python
from math_core import LatexToMathML
from mdhtml import md2mdhtml

mathml = LatexToMathML()

def render_math(node, default_html):
    html = mathml.convert_with_local_state(node["tex"], displaystyle=node["type"] == "math_block")
    return html + ("\n" if node["type"] == "math_block" else "")

html = md2mdhtml(markdown, callbacks={"math_inline": render_math, "math_block": render_math})
```

### Block spans

`blocks` reports source positions for top-level blocks, excluding recognized frontmatter, consistently with rendering and `inlines`. Use the positions to extract each block's original `md` without regenerating it from a tree.

With `nested=True`, `blocks` also reports all blocks inside containers such as lists and block quotes. Each container comes before its contents. Text beside a list marker starts a paragraph span on the marker line.

Each returned dictionary contains `type` and half-open, zero-based `start`/`end` line indices. `depth` is 0 for a top-level block and adds one for each enclosing block quote, list, div, footnote, or markdown container. Types use the callback names above, plus `link_ref` and `footnote_def`. A block image is reported as a `paragraph`, and `inlines` reports the image in it. Additional fields depend on the block type:

- Blocks with parsed attributes include `attrs`, with `id`, `classes`, and a list of `(name, value)` `pairs`, matching render callbacks.
- Code and math blocks include their inner `text`.
- Fences include the full authored `info`, parsed `lang`, and opening `fence_start` / closing `fence_end` lines.
- Headings include `level`, `id`, and `text` with attributes removed.
- Tables include `id` and `caption`.

Pass the same `templates` configuration to identify standalone tokens as `template_token` blocks.

```python
from mdhtml import blocks

src = open("input.md").read()
lines = src.split("\n")
for b in blocks(src):
    print(b["type"], "\n".join(lines[b["start"]:b["end"]]))
```

### Inline spans

`inlines` reports every inline construct in a document's prose, and each run of plain text between their markup, in document order. Each returned dictionary contains `type`, half-open character offsets `start` and `end` into the original string, and `depth`. `depth` counts the constructs that enclose a node, so the text inside a link has depth 1.

A `text` node covers visible text only. It never includes markup, a link's target, or a container prefix such as `> `. A construct's range includes its delimiters, and it can cross a container prefix when the construct spans lines. Code spans, math, raw inlines, HTML tags, comments, autolinks, cross-references, footnote references, attribute groups, and template tokens are leaves with no child nodes. Explicit block-only template tokens are opaque blocks, not inline prose.

Types are `text`, `emph`, `strong`, `strike`, `highlight`, `superscript`, `subscript`, `code`, `link`, `image`, `autolink`, `xref`, `footnote_ref`, `footnote` (an inline `^[...]` note), `span`, `attrs`, `raw_inline`, `template_token`, `math_inline`, `html_inline`, and `comment`. Additional fields depend on the type:

- Links and images include `form` (`inline` or `reference`), `url`, and `title`. Inline links and images also include `url_start` and `url_end`, the destination's offsets. Images include plain `alt` text.
- Code spans include `text`. Raw inlines include `format` and `text`.
- Math includes `delimiter` and `tex`.
- Attribute groups include `id`.
- Cross-references include `refs` and `tokens`. Footnote references include `label`. Autolinks include `url`.
- Template tokens include `form` (always `inline`), `source`, `syntax`, `body`, `kind`, `name`, and `inverted`. Template tokens inside raw HTML blocks are reported too, at depth 0.

`inlines` accepts the same `math`, `bare_autolinks`, and `templates` options as `md2mdhtml`.

```python
from mdhtml import inlines

src = 'See [the docs](a.md "T") and `code`.'
links = [(n["url"], n["start"]) for n in inlines(src) if n["type"] == "link"]
```

### HTML export

`md2mdhtml` leaves document features unresolved in its output. Cross-reference anchors are empty. Captions and headings have no numbers. Raw payloads are stored in inert script elements. Code blocks use plain `pre > code` elements.

`mdhtml2html` converts this representation to HTML for display in a browser:

```python
from mdhtml import mdhtml2html, md2mdhtml

html = mdhtml2html(md2mdhtml(markdown), number_headings='legal')
```

`mdhtml2html` accepts a `Document`, an MDHTML string, or a fast5ever node. It never mutates its input. Pass `callbacks=` to transform nodes during export (after reference baking) without round-tripping through MDHTML. The result is a body fragment in a `str` subclass with a `warnings` list. Pass `dest=` to also write a file.

#### References

In `resolve` mode, cross-references become links with resolved text. `[@sec-pay]` becomes `<a href="#sec-pay">Section 1.</a>`. Groups use text such as "Sections 1. and 1.(a)". Figure and table references use text such as "Figure 1".

The built-in reference types are `sec` (Section/Sections), `fig` (Figure/Figures), `tbl` (Table/Tables), `eq` (Equation/Equations), and `exh` (Exhibit/Exhibits). Use `reftypes=dict(app=('Appendix', 'Appendices'))` to add prefix words for another type. Missing targets, unknown tokens, and unknown types that need a prefix raise errors. The Word-only `page` and `rel` variants display the full number. A `page` reference to a target without a number displays its text.

Two other modes support previews and drafts:

- `refs='ids'` displays each target id as a link, such as `<a href="#sec-pay" class="xref">sec-pay</a>`. Authored text remains as a prefix. Variants are ignored. This mode does not validate references. Headings are numbered when the argument or frontmatter supplies a scheme. It never numbers headings automatically. Captions remain as authored. Use it when targets can be outside the fragment being previewed, where numbering would otherwise restart for each fragment.
- `refs='lenient'` resolves and numbers references as in `resolve` mode. An unresolved reference falls back to its `ids` link and adds a warning instead of raising.

Use `id_prefix='md-'` to distinguish exported ids from those of the host page. Every element id receives the prefix. The original id remains in `data-id`, for uses such as CSS `attr()` markers. Reference hrefs and links to in-fragment ids receive the prefix too. Links to outside ids are unchanged.

`fn_salt` adds another prefix to footnote ids only (`fn-*` and `fnref-*`). Use it to distinguish footnote pairs across fragments sharing one `id_prefix`.

#### Numbering

Set `number_headings` to `'legal'`, `'decimal'`, or a `{lvlText: numFmt}` dictionary as in mdhtml2docx. When the argument is omitted, HTML, GFM, and Typst exporters use the document's frontmatter `number_headings` setting. If a reference needs a heading number and neither source supplies a scheme, numbering uses `'decimal'`.

For HTML, GFM, and Typst, `number_headings=False` explicitly disables heading numbering, overriding frontmatter and automatic numbering. Frontmatter accepts `number_headings: false`; `md2html` and `viewmd` accept `--number-headings false`. Numeric references to unnumbered headings raise an error; use `{ref=text}` to refer to their text instead. HTML's `refs='ids'` mode still displays target IDs without numbering.

For example, put `number_headings: legal` in frontmatter and run `md2html contract.md --frontmatter`. Headings use legal numbering without a separate numbering option. `viewmd contract.ipynb` also reads this setting from the notebook's frontmatter cell.

Heading numbers appear in `<span class="heading-number">` elements. Reference text includes the full context, such as "3.(c)(iii)", computed from the scheme using Word's rules.

Scheme level 0 is the h1 document title. Its empty `lvlText` suppresses its number. A new title restarts every lower counter. `%2` is the h2 counter. A file containing multiple documents, each starting with h1, therefore numbers each document from 1. Custom dictionaries use the same layout with the title entry first. Cite a title with `{ref=text}` because it has no number.

Figures, tables, and labelled display equations have independent counters whenever references resolve. A figure/table caption or id produces a label such as `<span class="caption-label">Figure 1</span>: ` in the `figcaption` or `caption`. An equation id requests a `\tag{N}` on its own TeX line. The shared Rust bake operation assigns the numbers for both HTML and GFM; Typst uses native equation numbering. Unlabelled equations remain unnumbered.

#### Code highlighting

The optional [fastpylight](https://github.com/AnswerDotAI/fastpylight) package highlights code blocks with a language. Install it with `pip install 'mdhtml[hl]'`. Choose a highlighting mode:

- `hl='spans'` is the default and emits spans with `hl-*` classes.
- `hl='api'` wraps the block in `<hl-code>` for the CSS Custom Highlight API.
- `hl=None` leaves code untouched.

`hl_lang(text, lang)` can correct the language before highlighting, such as `sql` for a block starting with `%%sql`. With highlighting enabled, mdhtml highlights `md` and `markdown` itself. For other labelled blocks, supply `highlight(text, lang)` to return HTML for the contents of `<code>`. Return `None` to use fastpylight instead. Without either highlighter the block stays plain and the exporter issues a warning.

Rust callers can supply `HtmlExportOptions.hl_fn`. This hook takes `(code, lang, mode)` and returns highlighted markup.

`code_wrap(html, lang, text)` can replace the finished block. For example, `mdhtml.md2html.code_wrap` adds a copy button or renders a Mermaid diagram in place.

#### Other export options

- `{=html}` raw data is decoded and inserted in place. Raw data for other formats is removed. Malformed payloads are omitted with a warning.
- `colwidths` becomes a `<colgroup>`. Values in `fr` units divide the width remaining after fixed lengths.
- A table's `width` attribute becomes an inline style. Bare numbers use pixels. Invalid values remain visible. This style is merged last and overrides the `width:100%` supplied by `colwidths`.
- `toc=True` prepends a `<nav class="toc">` containing the headings. Headings with class `unlisted` or inside an `.unlisted` ancestor are omitted.
- `auto_ids` generates Pandoc-style ids for listed headings without authored ids. It is on by default and deduplicates ids per export. Headings with class `unlisted` or inside an `.unlisted` ancestor receive no automatic id (authored ids are kept). Pass `auto_ids=False` for fragments sharing a page.
- A `div[data-panel]` becomes a fixed panel or `<details>` according to `data-disclosure`. Its title `header` becomes `summary` for disclosures and keeps its id. Titles are excluded from the TOC and numbering; real body headings are not. Callout kinds receive bundled styling. See [panels](docs/DIALECT.md#panels-callouts-and-disclosures).

#### Styles and scripts

`mdhtml2html` emits no styles or scripts. Pass the same `hl` mode to `mdhtml.md2html.page` for matching assets, or supply your own:

- Spans-mode code colors: `fastpylight.theme_css(theme, "pre code", "hl-")`.
- Highlight-API code colors: `fastpylight.theme_css(theme)` plus the `<hl-code>` component from `fastpylight.component_js()`.
- Math: KaTeX or a similar renderer, plus `mdhtml.math_js(fn=None, **opts)`. Math elements are plain `span.math` and `div.math` HTML elements. `math_js` emits a guarded per-node rendering function. Use `fn` to name it for dynamic pages that render after each swap. Calling `math_js()` without a name renders the document immediately. `opts` are merged into the `katex.render` options.

### GitHub Markdown export

`md2gfm` converts `md` source to GitHub Markdown (GFM). `mdhtml2gfm` accepts a `Document`, symbolic MDHTML string or DOM. Both resolve references and use the same Rust writer. GFM is the only Markdown output format. It preserves content, but the structure and delimiter choices can change. Use `rewrite` for edits that preserve the rest of the `md` source.

Panels become GitHub alerts (`> [!NOTE]`, etc.) for supported top-level callouts, labelled block quotes for nested/unknown callouts, and `<details>` for non-callout disclosures. Custom titles and complete bodies are preserved; callouts lose their folding behavior. Title/body roles come from MDHTML.

```python
from mdhtml import md2gfm

portable = md2gfm(markdown, number_headings='legal')
```

The GFM conversion applies these rules:

- Cross-references become plain text, such as "See Section 1.(a)". They use the same `reftypes`, `number_headings`, and automatic-numbering rules as `mdhtml2html`.
- Heading numbers become part of the heading text. Heading attribute lists are removed.
- Table captions become "Table 1: caption" paragraphs.
- With `implicit_figures=True`, a block image receives a "Figure 1: alt" caption paragraph.
- Attribute lists on spans, links, images, code, and math are removed. For example, `[x]{.note}` becomes `x`.
- Inline math uses `$...$`. Display math uses `$$` fences. To read these delimiters with mdhtml, set `math='dollars'`.
- Code blocks use ordinary language-labelled fences. Executable-script carriers are omitted from finished output and are never executed by the exporter.
- Attribute-list and fenced-div syntax is absent from exported Markdown. Attributes with a GitHub representation, such as image dimensions, are emitted as HTML where needed.
- `raw` selects formats to insert verbatim. The default is `('md', 'gfm')`. Add `'html'` to pass raw HTML through. Other formats appear as code: a block keeps its `{=format}` fence label and an inline payload uses `<code data-format="…">` with escaped text.

References use plain text because anchor links depend on each renderer's id and slug rules. The text remains usable across renderers.

Simple tables use pipe syntax, including those with template operations inside cells. Headerless tables, tables with whole-row operations and other complex tables use HTML. Blank lines separate each cell’s Markdown from its HTML tags. Cells can contain math and footnotes.

With `imgdir=`, base64 data-URI images are saved in that directory with content-hashed filenames. Their source paths become relative to the directory containing `dest`. You can commit these files for GitHub to serve.

With `link=`, a callback receives each authored link or image URL and returns its replacement, or `None` to leave it unchanged. URLs are rewritten on the prepared Document, including resolved reference-style links and images inside headings or captions. Operation operands remain inert. `imgdir` takes precedence for base64 images. Use `rewrite()` separately when editing authored source rather than exporting a document.

Set `templates=` to recognize template operations. The writer calls `tmpl(node)` once per operation with `syntax`, `action`, `name`, `args`, `content` and `form`. For example, `mustache_code` displays Mustache operations as code spans. Without `tmpl`, the writer shows the operation's MDHTML `<template>` element as code, including its arguments. Omit `templates` to leave placeholder syntax as ordinary text.

Nested headings, captions, panels, and references are exported from the document tree, including those inside lists and blockquotes. The complete attached YAML frontmatter is retained.

Custom exporters can call `document.bake()` for static reference text and assigned numbers, then render the prepared Document directly. Live native exporters instead use `document.index().plan(...)` without baking. `md2dom` returns a body-only mutable DOM; keep a native Document when metadata and semantic values must remain available across exports.

Use `fill_md` or `instantiate` to fill template tokens before exporting. They change only the filled content. Unresolved tokens remain valid for a later fill. See the template-token section for their differences and `examples/filldemo.py` for an end-to-end example.

Command-line usage (the `md2mdhtml` script is installed with the package):

```bash
md2mdhtml input.md > out.html
cat input.md | md2mdhtml --math=dollars
```

### Typst and PDF export

`mdhtml2typst` converts MDHTML to [Typst](https://typst.app/) markup. `mdhtml2pdf` compiles that markup to PDF using the `typst` CLI. The CLI must be on PATH:

```python
from mdhtml import mdhtml2pdf, mdhtml2typst

typ = mdhtml2typst(md2mdhtml(markdown), number_headings='legal')
mdhtml2pdf(md2mdhtml(markdown), 'out.pdf')
```

Typst resolves references at compile time. `[@sec-pay]` becomes `#ref(<sec-pay>, supplement: [Section])`. Reference numbers update when you edit and recompile the `.typ` file. This differs from exporters that resolve reference text during export.

Reference and numbering options have these effects:

- `reftypes` supplies Typst supplements.
- `number_headings` emits a `set heading` rule using the same `SCHEMES` and Word-style full-context numbers as other exporters. `None` inherits input metadata, falling back to automatic numbering when a reference needs it; `False` disables heading numbering.
- Figures and tables use Typst's native numbering.
- `{ref=page}` produces a page reference, such as `page 6`, and enables page numbering.
- `{ref=text}` links the target's text.
- The Word-only `leaf` and `rel` variants display the full number.

A missing target raises an error, as in mdhtml2docx.

Other document features convert as follows:

- A `div[data-panel]` becomes a bold title above its complete body. Print output has no folding, regardless of the authored disclosure state.
- Footnotes become inline `#footnote[...]` expressions. Repeated references reuse the first footnote's label.
- Code blocks use Typst's native raw highlighting.
- `colwidths` becomes a Typst track list, including Typst's `fr` units.
- LaTeX math uses [mitex](https://typst.app/universe/package/mitex). Math triggers the import automatically. The first compilation downloads mitex. Vendor it for offline builds.
- `{=typst}` raw payloads are inserted verbatim.
- Template tokens use the same `tmpl(node)` callback contract as mdhtml2docx. Return Typst markup to render a token or `None` to omit it.

Use `prelude=` to prepend set/show rules. These provide the defaults that a reference docx provides for Word. `table_styles=` maps a table's `custom-style` name or class to extra Typst table arguments. For example, `{'borderless table': 'stroke: none'}` removes borders from a signature block. The same attributes select reference styles in mdhtml2docx.

Typst cannot embed remote images. A non-local `src` produces alt text and a warning. Interactive PDF form fields have no Typst equivalent.


## Examples

The [examples/](examples/) folder contains a legal document written as a Solveit dialog, with cross-references and template tokens. A script extracts the `md` source and exports GFM, HTML with fillable inputs and DOCX. The docx examples include mail merge, interactive forms, and data-bound forms. The folder includes the generated outputs. See [examples/README.md](examples/README.md) for instructions.


## Parsing strategy

The parser follows the two phases in the [CommonMark parsing-strategy appendix](https://spec.commonmark.org/0.31.2/#appendix-a-parsing-strategy). First it builds the block tree and collects link reference definitions. Then it parses inline text using the completed reference table.

Each line has visual-column and byte-offset positions. An arena-backed open-container stack builds the blocks. Its typed nodes cover block quotes, lists, paragraphs/setext candidates, fenced and indented code, raw HTML, table candidates, and grid tables. They also cover math, footnote definitions, definition lists, fenced divs, and md-in-HTML containers.

Inline scanning produces atoms, bracket openers, and delimiter runs. Links, images, and spans resolve through the bracket stack. Emphasis, strong emphasis, and strikethrough resolve through the delimiter stack. Explicit limits apply to inline nesting, block/container nesting, link-label length, and link-parenthesis nesting.

The link parser limits label length and parenthesis nesting. Callbacks receive semantic URLs. The renderer percent-encodes link and image URLs in the final `href` and `src` attributes. Inputs with no possible inline constructs use a plain-text fast path. These limits keep parsing time predictable for deeply nested brackets, long blockquote runs, repeated `![[]()`, and unclosed comments.

The raw HTML subset is specified in [docs/DIALECT.md](docs/DIALECT.md). It contains elements `md` can emit, conventional phrasing tags such as `u` and `kbd`, and custom elements. Other tags render as literal text, including well-formed `script` and `style` tags. This prevents pasted markup from restyling or scripting the application and limits the vocabulary exporters must handle.

Container tags such as `div`, `section`, `table`, and custom elements remain open across blank lines until their matching closing tag. The parser counts nested uses of the same tag. Void and self-closing tags do not open `md` containers.

Use a fenced div (`:::`) or a `markdown="1"` attribute to write `md` inside a container. The attribute follows python-markdown's syntax. `<div markdown="1">` opens an `md` container that ends at a `</div>` line. Each `<td markdown="1">` enables `md` in that table cell. The attribute applies only to its own element and is consumed during parsing. Other raw HTML content stays raw.

In Rust, use `import::parse_md` with the `dom` feature to interpret embedded HTML. Python's `parse_md` uses this path too. HTML5 tree construction supplies implied elements and repairs nesting. The importer groups bare text into paragraphs and normalizes equivalent formatting tags. Custom elements at block boundaries remain blocks. Inside authored paragraphs they remain inline. `export_document` uses the document it receives. In particular, embedded HTML from Rust's direct `parse` remains opaque to callbacks and reference resolution. The final HTML parser processes callback replacements as part of the complete fragment.

## Tests

```bash
cargo develop && pytest -q
```

`tests/test_conformance.py` renders the fixtures under `tests/source/` and compares normalized HTML trees. Run `pytest tests/test_conformance.py -v` to see results by example id.
