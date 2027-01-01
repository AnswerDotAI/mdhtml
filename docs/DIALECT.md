---
title: md and MDHTML dialects
description: Authoring reference for the md Markdown dialect and specification of MDHTML
order: 1
---

MDHTML is the browser-readable HTML encoding of mdhtml's semantic Document. The Rust model is shared by md/wikitext importers, static HTML/GFM writers, and live-reference Typst/DOCX exporters. It preserves document concepts and attributes, not source spelling. A parsed MDHTML DOM is available for source-specific editing; exporters consume the typed model or its Python value projection.

This document is both the authoring reference for `md`, this project's Markdown dialect, and the specification of MDHTML: what `md` accepts, where it deviates from CommonMark and why, each construct's output element, and the obligations converters take on. Unless stated otherwise, `md` follows CommonMark and the GFM extensions, with Pandoc-compatible choices for other extensions. Here *Markdown* means the general family of formats, not a particular dialect. Examples use `md`; `markdown` code-fence labels and familiar names such as the `markdown="1"` attribute are unchanged.

`md` is Markdown as people actually write it today, minus the rules that fire by accident. Two consequences run through everything below:

- Anything unsupported becomes **visible literal text** — never silent loss, never silent reorganization of the document.
- A warning is attached only when a failure would be invisible or easily misattributed; when the rendering itself shows what happened, the rendering is the diagnostic.

## Differences from CommonMark

Dropped rules. Each was rarely intended, surprising when triggered, and its removal makes text render the way it reads:

- **No lazy continuation.** A line only continues a block quote or list item if it carries the container's prefix (`>`, or the item's indentation). `> foo` followed by `bar` is a quote, then a paragraph — an unprefixed line is never silently absorbed into the container above it.
- **No setext headings.** `text` underlined with `---` is a paragraph followed by a thematic break (so a stray `---` separator never converts the paragraph above it into a heading); an `===` underline is plain text. Headings are written with `#`.
- **No two-trailing-spaces hard break.** Invisible syntax that editors strip. A backslash at the end of a line is the hard break.
- **One thematic-break spelling.** A thematic break is exactly `---`. CommonMark's `***`, `___`, longer runs, spaced runs, and whitespace-padded variants are not alternate spellings for `hr`; ordinary surrounding `md` rules handle them instead.
- **No decorative numbers.** CommonMark ignores every ordered-list number after the first. Here numbers mean what they say: a numbered list opens only at 1, and each number repeats or increments the last. A stray `1998.` or `3.` at the start of a line stays text. An interrupted list can resume, rendering with `start`. The lists section gives the rules.

Additions, each specified in its section below: [pipe tables with spans and list-tables](#tables), footnotes, definition lists, fenced divs (`:::`) and bracketed spans, attribute lists, task lists, math, template delimiters, frontmatter, captions and cross-references, and raw passthrough blocks.

Deliberately kept from CommonMark: indented code blocks, lists interrupting paragraphs, `*`/`**` emphasis exactly as specified, and entity references (which require the terminating `;`).

An image or displayed formula alone on a line is a block of its own, with or without blank lines around it. CommonMark would make it part of the paragraph. The images and math sections below give the details.

Two further deviations tighten raw HTML handling, specified in the raw HTML section: balanced-tag raw HTML blocks span blank lines (no CommonMark blank-line rule), and raw HTML is a defined subset rather than arbitrary markup.

## HTML processing model

`md` and MDHTML both parse into a typed `Document`. The Markdown writer produces GitHub Markdown (GFM). `md2gfm` parses `md` and calls `mdhtml2gfm`, which also accepts a `Document` or symbolic MDHTML. GFM preserves the content, not the spelling or exact structure. The complete YAML frontmatter stays outside the HTML body and appears at the start of the GFM output.

MDHTML is the subset of HTML that `md` can produce, represented as an HTML `body` fragment. The dialect's structure and vocabulary are distinct from an importer's error recovery: accepting and repairing malformed input does not make that input valid `md` or MDHTML.

Rust’s `parse` interprets inline HTML and [Markdown-enabled containers](#markdown-inside-an-html-container) without an HTML parser. It leaves raw HTML blocks opaque. Python’s `parse_md` uses Rust’s `import::parse_md`, which additionally imports raw HTML blocks and inline `template` elements as separate HTML5 fragments. Both paths preserve URL values, frontmatter and source diagnostics. Call `import_mdhtml` in Python or `import::from_mdhtml` in Rust to import a complete MDHTML fragment.

Rust's `render` and Python's `Document.mdhtml()` write MDHTML directly. The finished HTML exporter also renders the semantic document without parsing its output. To edit a DOM, use `md2dom` for Markdown or `mdhtml2dom` for MDHTML.

HTML import and DOM construction use fast5ever's [html5ever](https://github.com/servo/html5ever) parser for entities, implied elements, misnested markup, void elements, SVG/MathML and name normalization. It repairs errors according to the [WHATWG HTML parsing rules](https://html.spec.whatwg.org/multipage/parsing.html) without reporting them separately. Other consumers can use any conforming HTML parser in `body` fragment context.

The `md` parser limits embedded HTML to the subset specified below. It escapes unsupported tags, incomplete opening tags, CDATA, declarations and bogus comment openers (`</` before a non-letter, `<?` or `<!` other than `<!--`). Otherwise HTML error recovery could silently consume author text. The parser closes an unterminated comment with `-->` at the end of its block and reports the opening line.

Exporters use the semantic `Document`. Equivalent spellings, alias formatting tags and original attribute whitespace need not survive parsing.

HTML import groups consecutive phrasing content into implicit paragraphs in the document body, block quotes, panels and figures. In list items, footnotes, table cells, definition descriptions and containers such as `div` and `section`, bare phrasing stays `Plain` and renders without a `p`. Explicit `p` elements remain paragraphs, including empty ones created by HTML repair. Markdown paragraphs in fenced `:::` divs also keep their wrappers.

Whitespace-only body text is inert. Custom elements and phrasing containers with block descendants remain blocks at block boundaries. Inside an authored paragraph, custom elements remain inline. Runs of raw data or template instructions alone become blocks except in table cells, where bare instructions are inline. Whole-row instructions retain their position among the rows.

For example, `mdhtml2dom` parses the fragment

```html
<p>Before <div>replacement</div> after.</p>
```

as

```html
<p>Before </p><div>replacement</div> after.<p></p>
```

and

```html
<table><tr><td>A</td></tr></table>
```

as

```html
<table><tbody><tr><td>A</td></tr></tbody></table>
```

On explicit HTML import, `<x-note/>after` becomes `<x-note>after</x-note>` because custom HTML elements do not self-close. MDHTML is not sanitized HTML: raw scripts, event attributes, and unsafe URLs remain unsafe unless the caller filters or sanitizes them.

## Blocks and inline formatting

`md`:

```markdown
### Project notes {#project-notes .section-title}

This paragraph uses *emphasis*, **strong emphasis**, `inline code`,
~~deleted text~~, ==highlighted text==, E=mc^2^, and H~2~O.

> A quotation.

---
```

MDHTML:

```html
<h3 id="project-notes" class="section-title">Project notes</h3><p>This paragraph uses <em>emphasis</em>, <strong>strong emphasis</strong>, <code>inline code</code>,
<del>deleted text</del>, <mark>highlighted text</mark>, E=mc<sup>2</sup>, and H<sub>2</sub>O.</p><blockquote><p>A quotation.</p></blockquote><hr>
```

Headings use `h1` through `h6`; paragraphs, thematic breaks, and block quotes use `p`, `hr`, and `blockquote`. The only thematic-break spelling is the exact line `---`. Inline formatting uses the corresponding HTML elements `em`, `strong`, `code`, `del`, `mark`, `sup`, and `sub`. A hard line break uses `br`; a soft break remains a newline text character.

## Identifiers and rendering options

Automatic heading ids are an export concern, not part of the parse: `md2mdhtml` emits only authored ids, so identical fragments render identically wherever they later appear. `mdhtml2html`'s `auto_ids` option (on by default there) derives an id for each heading without one, and any converter that derives section ids must use the same rules (`gh_ids` below is the one exception): text is lowercased; whitespace becomes `-`; characters other than letters, numbers, `_`, `-`, and `.` are removed; leading nonletters are removed; and an empty result becomes `section`. Duplicate ids receive `-1`, `-2`, and so on, deduplicated within one export. Explicit ids win and participate in duplicate detection. So `## Hello, world!` exports as `<h2 id="hello-world">Hello, world!</h2>`. Headings with class `unlisted` or inside an `.unlisted` ancestor are omitted from both generated TOCs and automatic ids while preserving any authored id. Headings with class `unnumbered` or inside an `.unnumbered` ancestor skip heading numbering without advancing section counters; explicit ids on them remain cross-referenceable by text. Embedders rendering several fragments into one page pass `auto_ids=False`, since per-fragment derivation cannot see a sibling fragment's ids.

`mdhtml2html`'s `gh_ids=True` derives those ids by GitHub's rules instead (as `github-slugger` implements them): text is lowercased; letters, numbers, marks, `_`, `-`, and spaces are kept, everything else dropped; each remaining space becomes `-`. It exists because an anchor on a GitHub-rendered page is a published address which the default rules break. Unlike the default rules, the text is read verbatim (untrimmed, uncollapsed, only U+0020 becoming `-`) and there is no `section` fallback: a heading with nothing left gets no id (GitHub's own anchor for it is unaddressable) but holds its dedupe slot, so its repeats take `-1`, `-2` in step with GitHub.

Parse options which infer document structure are off by default. Explicit `md` syntax remains enabled: for example, an explicit heading id is emitted without any option, and bracket math is recognized because its delimiters state the author's intent. `implicit_figures` enables an inferred transformation.

With `frontmatter=True` (the default), a document opening with a `---` line and closing with `---` or `...` is recognized as metadata when its first nonblank, noncomment payload line is a mapping entry. The remaining YAML is retained opaquely rather than validated. `Document.frontmatter` and Python's `frontmatter` attribute retain the complete fenced block. `Document::meta()` and Python's read-only `meta` mapping derive simple unindented string pairs; nested content remains in the authoritative YAML. A leading fence followed by prose instead of a mapping remains ordinary content. Frontmatter stays outside the HTML body and is retained by GFM export. Display consumers can use the flat metadata for a page title or metadata table; form filling parses the shared extracted payload with its string-preserving loader.

## Links, images, and figures

`md`:

```markdown
[fast.ai](https://www.fast.ai/){.external rel="nofollow"}

![A labeled diagram](diagram.png){#fig-diagram .wide width="96"}
```

MDHTML:

```html
<p><a href="https://www.fast.ai/" class="external" rel="nofollow">fast.ai</a></p><p><img src="diagram.png" alt="A labeled diagram" id="fig-diagram" class="wide" width="96"></p>
```

An image alone on a line is a block. It ends the paragraph above it, and text on the next line starts a new paragraph. MDHTML writes the block as a `p` that contains only the `img`. A reference-style image such as `![alt][id]` is a block only when it is a whole paragraph.

An image is inline if anything else is on its line. A list marker, footnote label or definition colon counts, so in `- ![alt](url)` the image is the item's text. To make it a block, put it on the next line, indented as part of the item. The `\` of a hard break counts too, but the `>` of a block quote does not. An image inside a link or a pipe table cell is always inline. In a list item, definition or footnote imported from HTML, a bare `img` is inline. A `p` containing only an `img` is a block image.

With `implicit_figures=True`, a block image becomes a `figure`; the image's id and classes move to the figure, and its alt inlines are copied into the Figure caption:

```html
<figure id="fig-diagram" class="wide"><img src="diagram.png" alt="A labeled diagram" width="96"><figcaption>A labeled diagram</figcaption></figure>
```

The caption and plain image alt are both retained by MDHTML encoding. They are independent semantic values; converters choose the accessible description appropriate to their output format.

Angle autolinks such as `<https://example.com>` and `<user@example.com>` are explicit CommonMark syntax and are always recognized. GFM bare URLs and email addresses are recognized by default; `bare_autolinks=False` leaves them as text without affecting angle autolinks. Autolinks render as ordinary `a` elements.

Bare URLs and email addresses stay text directly inside square brackets, as bare URLs do in cmark-gfm: `[https://example.com](https://example.com)` is one link, and `[see https://example.com]` has none. An inline note is the exception, so `^[See https://example.com]` links. A bare URL ends at a `]` whose `[` comes before the URL.

## Lists and tasks

`md`:

```markdown
- Write the outline
- Check the examples
  - Keep them short

1. First step
2. Second step

- [x] Tables
- [ ] Final polish
```

MDHTML:

```html
<ul><li>Write the outline</li><li>Check the examples
<ul><li>Keep them short</li></ul></li></ul><ol><li>First step</li><li>Second step</li></ol><ul class="task-list"><li><input type="checkbox" disabled="disabled" checked="checked"> Tables</li><li><input type="checkbox" disabled="disabled"> Final polish</li></ul>
```

A blank line between items ends the list. An indented block after a blank line still belongs to the item above. Text beside the marker renders directly inside `li`. A paragraph or block image on its own line keeps its `p` wrapper. Task markers become disabled checkboxes, and their list gets the class `task-list`.

A numbered list starts at `1.`. Use a dot, not a parenthesis: `1)` is text. Each later number must repeat the previous number or increase it by one. Repeating a number starts a new `ol` at that number. Three consecutive `1.` markers display 1, 1, 1. A line with an invalid number is paragraph text, including whatever follows the number: `5. # Title` at the start of a document contains no heading.

A paragraph, code block or other block between items ends the `ol`, but the list can resume. A numbered line at the same level that repeats or follows the last number opens a new `ol`, with `start` if its number isn't 1. A list can't resume after a heading at or above the level of its section (after any heading, for a list before the first heading), or after another list at the same level. It can't resume outside the container it's in.

`md`:

```markdown
1. Prepare the input
2. Run the converter

Plain text between steps stays at the outer level.

3. Check the output
```

MDHTML:

```html
<ol><li>Prepare the input</li><li>Run the converter</li></ol><p>Plain text between steps stays at the outer level.</p><ol start="3"><li>Check the output</li></ol>
```

## Code

`md`:

````markdown
Inline code uses `Options::default()`.

``` rust {#example-code .numberLines startFrom="10"}
fn main() {}
```
````

MDHTML:

```html
<p>Inline code uses <code>Options::default()</code>.</p><pre id="example-code" class="rust numberLines" startfrom="10"><code class="language-rust">fn main() {}
</code></pre>
```

Fenced and indented code use `pre > code`. A language becomes a `language-*` class on `code`; other attributes remain on `pre`. HTML parsing lowercases the `startFrom` attribute name in the DOM.

## Tables

Use a [pipe table](#pipe-tables) for inline Markdown, a [list-table](#list-tables) for whole blocks or a table without a header, and an [HTML table](#html-tables) for a footer. All three support row and column spans.

### Pipe tables

Write a header row, a separator row and one line per data row. Each cell can contain inline Markdown such as emphasis, links and code. A leading `|` marks the table edge regardless of indentation. Use `\|` for a literal pipe in a cell.

The separator sets the column count. The header must cover the same number of columns, counting spans. Put a colon at the left, both ends or the right of the dashes to align a column left, center or right:

```markdown
| Feature | Status | Notes |
|:------|:------:|------:|
| Tables  | ready  | yes   |
```

MDHTML:

```html
<table><thead><tr><th align="left">Feature</th><th align="center">Status</th><th align="right">Notes</th></tr></thead><tbody><tr><td align="left">Tables</td><td align="center">ready</td><td align="right">yes</td></tr></tbody></table>
```

### Row and column spans

To span columns, leave out the space between consecutive pipes. To span rows, put a caret between the pipes directly below the cell.

```markdown
| Company | Name | Role |
|---|---|---|
| Acme | Ada | CEO |
|^| Ben | CTO |
| **Total** || 2 |
```

`Acme` spans two rows. `Total` spans two columns. Spaces **inside the markers** matter:

- `||` extends the cell on its left by one column. `| **Total** |||` spans three. Write `| |` with a space for an ordinary empty cell.
- `| {: colspan=2} **Total** | 2 |` means the same as `| **Total** || 2 |`. Put the attribute before the cell text and omit the columns it covers. A span that would displace another cell or run past the edge stays literal text.
- `|^|` extends the cell above by one row. `| ^ |` with spaces displays a caret. To continue a two-column cell, put `|^|^|` below it. The continuation must cover the whole width of the cell. A partial continuation or a caret with no body cell above it displays as text.

Column spans work in the header and the body. Row spans stay in the body. A span takes its alignment from the first column it covers.

### List-tables

Use a `::: list-table` div for a headerless table or for cells containing paragraphs, lists or other blocks. Each outer bullet starts a row. Each inner bullet starts a cell. Put cell attributes after its bullet and omit positions covered by a span.

```markdown
::: list-table {.sig-block custom-style="Borderless Table"}
* - {: colspan=2} **Agreement**
* - {: rowspan=2} Company

    Signatories:

    - Director
    - Witness
  - Signature
* - Date
:::
```

Use an empty inner bullet for an empty cell. A column span must fit in consecutive free columns. If a row span occupies the second column, put an empty cell in the first before spanning the third and fourth.

The div's other attributes apply to the table. Row attributes go on the outer bullet. A list inside a cell stays a list. Blank lines may separate rows or cells. You can put [section markers](#filling-sections) on separate lines around one or more rows. Apart from these markers, the two outer levels must be ordinary bullet lists or the div stays a div.

### HTML tables

Use an HTML table to add a footer or mix header and data cells in a row. Write HTML inside the cells. For example, use `<strong>Total</strong>` for bold text. Markdown such as `**Total**` displays with its asterisks. Template fields between tags work when enabled.

This table puts the two-column total in a footer:

```html
<table>
<thead><tr><th>Company</th><th>Name</th><th>Role</th></tr></thead>
<tbody>
<tr><td rowspan="2">Acme</td><td>Ada</td><td>CEO</td></tr>
<tr><td>Ben</td><td>CTO</td></tr>
</tbody>
<tfoot><tr><td colspan="2"><strong>Total</strong></td><td>2</td></tr></tfoot>
</table>
```

A header cell (`th`) can appear in any row. Use `thead` for rows that should repeat on later pages. A row span stops before a whole-row template operation or at the end of its `thead`, `tbody` or `tfoot`, whichever comes first. Set `rowspan="0"` to extend to that boundary.

GFM export uses HTML for spanned and headerless tables and for headers mixed with data cells. It puts blank lines between the cell tags and their Markdown content.

### Column widths

Give `colwidths` one width per column, counting all the columns a merged cell spans. Put the attribute in a table caption or attribute list, or on an HTML `table`. HTML, Typst and DOCX report a conversion error for too few or too many widths.

For example, `colwidths="1.2in 1fr 2fr"` fixes the first column at 1.2 inches. The other two share the remaining width in the ratio 1:2. Use nonnegative `fr` weights with a positive, finite sum. Fixed widths alone need no weights. HTML uses a `colgroup` and Typst uses the tracks directly.

For tables that go to HTML, PDF and Word, use `fr` weights and lengths in `in`, `cm`, `mm`, `pt` or `em`. Typst does not accept `px` or `rem`. Word does not accept `%` in `colwidths`.

Unequal dash counts in a pipe table's separator row are shorthand for proportional `colwidths`: `-|---` sets `colwidths="1fr 3fr"`. Only dashes count; alignment colons and surrounding whitespace do not affect widths. Equal dash counts leave sizing automatic. Use an explicit attribute such as `{: colwidths="1fr 1fr"}` to request equal widths. Explicit `colwidths` overrides inferred widths. Inference applies regardless of source line length or cell content.

A `width` attribute on the table lowers to an inline style width: a CSS length verbatim, a bare number as px, an invalid value left as a visible attribute. It merges after `colwidths`' lowering, so an explicit width beats its `width:100%`. The Typst exporter ignores the table's `width` attribute.

## Definition lists and fenced divs

`md`:

```markdown
MDHTML {#def-mdhtml}
: HTML for Markdown-oriented documents.

::: {#card-box .card data-kind="sample"}
### A fenced div

Normal **Markdown** lives here.
:::
```

MDHTML:

```html
<dl><dt id="def-mdhtml">MDHTML</dt><dd>HTML for Markdown-oriented documents.</dd></dl><div id="card-box" class="card" data-kind="sample"><h3>A fenced div</h3><p>Normal <strong>Markdown</strong> lives here.</p></div>
```

Definition lists use `dl`, `dt` and `dd`. Write one or more term lines immediately followed by single-line `: definition` entries. Only `:` marks a definition. A blank line ends the run, though adjacent definition lists merge into one `dl`. A trailing attribute list on the term applies to its `dt`. For definitions that need block content, use an HTML `dl` or a fenced div.

A fenced div opens with at least three colons followed by attributes, a single class word or both. For example, `::: details {#x open=''}` and `::: {.details #x open=''}` open the same div. `::: note Some title` is plain text. To close a div, write a line with exactly as many colons as the opening fence. A longer outer fence can contain a shorter colon-only line as text.

A fenced div is ordinarily a `div` in MDHTML. The panel modifiers below and `bibliography` containers are interpreted by the `md` importer; `math` remains a reserved class for the display-math carrier. Other class words are author styling, not implicit converter instructions.

### Panels: callouts and disclosures

A panel is a `div` marked with `data-panel`. Its optional first element child `header` is the title (inline content, with any authored id and attributes); all other children are the body. The title is **not a document heading** and receives neither heading numbering nor a TOC entry. Actual headings in the body keep their ordinary meaning, including numbering and TOC participation.

Two independent properties describe the panel:

- `data-callout="note"`, `"tip"`, `"important"`, `"warning"`, or `"caution"` supplies a callout kind. Other nonempty kinds are allowed and degrade to a labelled callout. Omit it for a panel with no callout meaning.
- `data-disclosure="fixed"`, `"open"`, or `"closed"` means non-collapsible, initially expanded, or initially collapsed. The default is `fixed`.

Author panels using fenced divs:

```markdown
::: {.callout-tip #tip-box collapse="true"}
### A useful *tip*

The body is always present, including in print output.
:::
```

```html
<div id="tip-box" data-panel="" data-callout="tip" data-disclosure="closed">
<header>A useful <em>tip</em></header>
<p>The body is always present, including in print output.</p>
</div>
```

`::: callout-note` and `::: {.callout-note}` are equivalent. `collapse="true"` selects `closed`; `collapse="false"` selects `open`; omitting it leaves a callout `fixed`. `::: details` creates a non-callout disclosure, closed unless the `open` attribute is present. Explicit `data-panel`, `data-callout`, and `data-disclosure` attributes can also author the canonical form; an explicit disclosure state takes precedence over the source aliases. Invalid disclosure states become `fixed`; unrecognized `collapse` values use the default state. A `collapse` attribute alone on an ordinary div does not make it a panel.

The importer consumes the `details`/`callout-*` class modifiers and `collapse`/`open` aliases, preserving unrelated classes and attributes. An initial heading of any level becomes the panel title; later headings remain headings. A missing title stays absent in MDHTML; exporters may supply the callout kind as its label, or “Details” for an untitled disclosure. `title=` is an ordinary HTML attribute, not an alternate panel-title syntax.

Converters consume this explicit contract, not the original class syntax:

- **HTML:** fixed panels remain `div[data-panel]`; folding panels become `details[data-panel]`, with `summary` in place of `header` and `open` only for the expanded state. The bundled CSS styles panels and callout kinds.
- **DOCX and Typst:** render the title as a bold label, followed by the complete body, regardless of disclosure state.
- **GitHub/GFM:** `mdhtml2gfm` renders the semantic panel/title structure. Supported top-level kinds become GitHub alerts (`> [!NOTE]`, etc.), retaining custom titles as content; collapse is discarded for callouts. Nested or unknown-kind callouts become labelled block quotes, because [GitHub alerts cannot be nested](https://docs.github.com/en/get-started/writing-on-github/getting-started-with-writing-and-formatting-on-github/basic-writing-and-formatting-syntax#alerts). Non-callout disclosures use `details`/`summary`; fixed non-callout panels become block quotes.

## Attributes and spans

Pandoc/kramdown attribute syntax supports `#id`, `.class`, `key="value"`, block inline attribute lists, and span attributes. A braced group is an attribute list only when its first item starts with `:`, `#`, `.`, or is a `key=value` pair. Other braced prose stays literal.

`md`:

```markdown
This paragraph has attributes.
{: #important-note .lead data-kind="sample"}

Bracketed [text]{.small .important} and `code`{.api-call} can have attributes.
```

MDHTML:

```html
<p id="important-note" class="lead" data-kind="sample">This paragraph has attributes.</p><p>Bracketed <span class="small important">text</span> and <code class="api-call">code</code> can have attributes.</p>
```

A standalone attribute line such as `{: .lead}` immediately after a paragraph applies to that paragraph and ends it. Text on the next line starts a new paragraph. Classes accumulate and later key/value pairs replace earlier ones. Attribute names acquire normal HTML case handling during the final parse.

Some attributes carry portable converter metadata. `custom-style="Name"` requests that named style in output formats which support document styles. A class may select a same-named reference style when the converter supports it; otherwise it remains an ordinary class. A fenced code language is carried as `class="language-name"` on `code`. Table `colwidths`, cell `align`, and the cross-reference attributes below have their section-specific meanings. Other attributes remain ordinary HTML attributes, and each converter decides whether they affect its output.

## Math

Use `\(...\)` for inline math in the default `brackets` mode. The `dollars` mode also recognizes `$...$` using Pandoc's rules. The opening `$` must touch the first character of the formula. The next unescaped `$` must follow a non-space and must not precede a digit. `on` preserves bracket delimiters for client-side renderers. `off` disables math parsing.

In both `brackets` and `dollars` modes, `\[` and `$$` open block fences. Put the TeX on the following lines and close with `\]` or `$$` on its own line. A fence can start beside a list marker, as in `1. $$` below. An unclosed fence runs to the end of its container and produces a warning.

```markdown
1. $$
   a + b
   $$
```

A single formula occupying a whole line, such as `$$x$$` or `\[x\]`, is also a block. No blank lines are required around it. Elsewhere these delimiters do not start math: `$$x`, `$$a$$ and $$b$$`, and `1. $$x$$` are ordinary text.

`md`:

```markdown
Inline math: \(a^2+b^2=c^2\).

\[
E=mc^2
\]
```

MDHTML:

```html
<p>Inline math: <span class="math inline">a^2+b^2=c^2</span>.</p><div class="math display">E=mc^2</div>
```

The text is the source math notation, not MathML. A callback may instead return MathML, which browsers parse under HTML's foreign-content rules.

The carriers are the whole contract: each converter decides how to render the notation. The HTML exporter leaves them in place for client-side rendering, and `math_js(fn=None, **opts)` returns the matching renderer as a string - a guarded per-node KaTeX pass over the carriers (`fn=` names the function instead of invoking it immediately; keyword options merge into the `katex.render` call).

To number an equation, put an id on the closing delimiter (`\]{#eq-energy}` or `$${#eq-energy}`) or use an attached block attribute list. Inline formulas and unlabelled blocks are never numbered. `[@eq-energy]` renders as "Equation 1" and `[-@eq-energy]` as "1".

The parser records the id without a number. Rust baking assigns an `AssignedNumber` from an independent equation counter and leaves the TeX unchanged. HTML and GFM append `\tag{N}` on its own TeX line. Do not write a `\tag` in an automatically numbered equation. Typst uses native labelled equations. DOCX uses a live Equation N caption.

## Footnotes

`md`:

```markdown
The HTML standard has a note.[^n]

[^n]: Footnote *body*.
```

MDHTML:

```html
<p>The HTML standard has a note.<sup id="fnref-n"><a href="#fn-n" class="footnote-ref" role="doc-noteref">1</a></sup></p><section class="footnotes" role="doc-endnotes"><ol><li id="fn-n">Footnote <em>body</em>. <a href="#fnref-n" class="footnote-backref" role="doc-backlink">↩</a></li></ol></section>
```

Text beside `[^n]:` has no `p` wrapper. A list or quote can also start there, as in `[^n]: - first` or `[^n]: > quote`. Indent continuation blocks four spaces under the note, even after a blank line. A paragraph that begins on its own line keeps its `p`.

Inline footnotes use the same structure and numbering. Each reference gets its own `fnref-*` id. Backlinks follow the whole note body, outside any closing paragraph. There is no abbreviation-definition syntax. Write abbreviations as raw `<abbr title="...">`.

## Captions and cross-references

A caption line glued directly below a table becomes `caption`; its trailing attributes apply to `table`.

```markdown
| Stage | Days |
|:------|------:|
| Ship  | 3    |
: Delivery stages {#tbl-stages}
```

```html
<table id="tbl-stages"><caption>Delivery stages</caption><thead><tr><th align="left">Stage</th><th align="right">Days</th></tr></thead><tbody><tr><td align="left">Ship</td><td align="right">3</td></tr></tbody></table>
```

Cross-references remain symbolic so each converter can render native fields or links:

```markdown
See [@sec-payment], [-@tbl-stages], [Clause @sec-late], and
[@sec-payment; @sec-late]. Page [-@sec-late]{ref=page}.
```

```html
<p>See <a href="#sec-payment" data-ref=""></a>, <a href="#tbl-stages" data-ref="bare"></a>, <a href="#sec-late" data-ref="">Clause</a>, and
<span data-refs=""><a href="#sec-payment" data-ref=""></a><a href="#sec-late" data-ref=""></a></span>. Page <a href="#sec-late" data-ref="bare page"></a>.</p>
```

References are recognized only inside bracket groups. An id starts with an ASCII letter or digit and continues with ASCII letters, digits, `-`, or `_`. Each semicolon-separated item may carry prefix text before `@`, separated by whitespace, and suffix text after its id. A cross-reference prefix overrides its automatic prefix word. The suffix follows the resolved reference verbatim and is encoded as `data-suffix` on the anchor. Explicit link syntax wins. A group that fails this grammar remains literal text. Thus `[@sec-x](url)` is a link and `[user@host]` is ordinary text.

The presence of `data-ref` marks a reference. No token selects the default full rendering. `bare` independently suppresses the prefix word, and at most one of `page`, `text`, `leaf`, or `rel` selects another rendering. Token order is insignificant. Bare `data-ref` and `data-ref=""` are the same DOM value; html5ever serializes it as `data-ref=""`. Unknown or conflicting tokens are MDHTML errors and converters report them as conversion errors. A group uses `data-refs` on its containing `span`.

The `md` `{ref=...}` key is consumed when lowering a reference. On any other element it passes through as an ordinary attribute. Pandoc's established `task-list`, `math inline`, `footnote-ref`, and `footnotes` annotations remain classes; MDHTML-specific annotations use `data-*` attributes.

The parser does not resolve numbers or require targets to exist. Converters report an unresolved target as a conversion error when their output format supports live references.

Reference targets are id-bearing headings, paragraphs, figures, tables, display-equation blocks, spans and definition terms. Headings resolve to a heading number; figures, tables and equations use independent sequence numbers. Paragraphs support `ref=text` and layout-dependent `ref=page`. Spans and definition terms default to their own text without a prefix; variants requiring numbers are errors. Formats with links link cited text to its definition; GFM emits reference text alone. Page references remain live in Word/Typst; static formats cannot compute a page layout, so they show the target's number, or its text if it has none.

The shipped exporters use Rust's shared reference vocabulary through `mdhtml.export`. `mdhtml2docx` emits REF fields Word keeps live, Typst emits native references, and HTML/GFM consume shared Rust reference baking as links or plain text. Prefix words come from `REFTYPES` (`sec`, `fig`, `tbl`, `eq`; extended per call with `reftypes=`) and heading numbering from `SCHEMES` (`'legal'`, `'decimal'`, or a `{lvlText: numFmt}` dict). Automatic numbering numbers headings exactly when some reference needs a heading number. For HTML, GFM, and Typst, `number_headings=None` inherits the input's metadata setting, falling back to automatic numbering; `False` disables heading numbering, and numeric references to unnumbered headings are errors. Scheme level 0 is the h1 document title, with an empty lvlText: it shows no number, and bumping it restarts every level below, so `%2` is the h2 counter and each document in a file that opens with its own h1 numbers from 1; a title is cited with `{ref=text}`, never by number.

`mdhtml2html` also offers `refs='ids'` for live-preview contexts where targets may sit outside the fragment: each reference bakes as a working link showing its target id (class `xref`), with no registry, numbering, or failure modes - and captions render as authored, since per-fragment numbers would lie. `id_prefix` namespaces the fragment's ids against a host page (the authored id kept in `data-id`), and `fn_salt` adds a further prefix to the `fn-*`/`fnref-*` footnote namespace only, keeping footnote pairs distinct across fragments that share one `id_prefix`.

## Citations and bibliographies

A fenced `bibliography` div contains one definition list, with one term per entry:

```markdown
::: bibliography
Howard and Ruder {#howard2018 year=2018}
: Jeremy Howard and Sebastian Ruder. 2018. *Universal Language Model Fine-tuning for Text Classification*.
:::
```

The term supplies citation-author text, its id supplies the key, and `year` supplies optional citation-date text. The date is an uninterpreted nonempty string. The definition supplies the complete formatted entry using the ordinary definition-list syntax. Author abbreviation, date disambiguation, publication formatting, and bibliography generation belong to the producer. mdhtml never recovers bibliographic fields from prose. Missing ids, empty author text, malformed bibliography structure and duplicate target ids are conversion errors.

Symbolic MDHTML uses `<div class="bibliography"><dl><dt id="howard2018" year="2018">Howard and Ruder</dt><dd>...</dd></dl></div>`. The semantic `Bibliography` block retains entries with attributes, inline author text, optional year, and block body. The class `bibliography` is reserved for this structure. Finished output uses ordinary blocks with the styling class `bibliography-entries`.

A reference to a bibliography entry is a citation. It shares the reference parser, target index, validation and link machinery with other references. The default style is `author-year`. Frontmatter `cite_style: numeric` or an exporter's `cite_style` argument selects numeric style. An explicit argument overrides frontmatter. Unknown styles are errors in all exporters.

| Source | Author-year | Numeric |
|:--|:--|:--|
| `[@howard2018]` | (Howard and Ruder, 2018) | [1] |
| `[@howard2018]{ref=text}` | Howard and Ruder (2018) | Howard and Ruder [1] |
| `[-@howard2018]` | (2018) | [1] |
| `[-@howard2018]{ref=text}` | 2018 | [1] |
| `[see @howard2018, p. 3]` | (see Howard and Ruder, 2018, p. 3) | see [1, p. 3] |

With no year, author-year citations use the author text alone; `bare` does not remove it. Parenthetical groups share one pair of delimiters and preserve authored item order. Author-year groups use `; `. Numeric groups use `, ` when every suffix is empty, otherwise `; `. In numeric style the first item's prefix precedes the brackets; other prefixes precede their items. A suffix retains its authored punctuation. `text` requires one citation and no prefix. `page`, `leaf`, and `rel` are invalid for citations. A group cannot mix citations and other reference kinds. An unknown key alongside a known citation retains citation grouping in lenient mode and produces a warning.

All bibliography entries appear in authored order, including uncited entries. Numeric style numbers them in that order across all bibliographies in the document. Author-year output renders each formatted body without its citation-author term. Numeric output prefixes each body with its number. Formats supporting internal links link citations to their entries; GFM and terminal output use plain citation text.

Rust preparation assigns numbers, lowers bibliography layout to ordinary blocks, and resolves citations to ordinary inline content. It returns the prepared document and reference index. Remaining cross-references stay symbolic; the shared reference plan contains ordinary inline content and native-field instructions. Typst and DOCX emit native fields for these remaining references. Static baking resolves them as well. Preparation does not mutate the original document. Reformat the original document when changing citation style.

## Raw HTML and md in HTML

Raw HTML blocks contain HTML, not Markdown. With `parse_md` each block is an independent HTML fragment. An opening tag in one block cannot affect a later block.

```markdown
<section class="raw-panel">
<p>Raw HTML.</p>
</section>
```

```html
<section class="raw-panel"><p>Raw HTML.</p></section>
```

Inline HTML becomes ordinary nodes in the surrounding MDHTML hierarchy:

```markdown
Before <span data-kind="note">some <em>HTML</em></span> after.
```

```html
<p>Before <span data-kind="note">some <em>HTML</em></span> after.</p>
```

Inline HTML can contain Markdown. For example, `Press <kbd>**Ctrl**</kbd>` puts `strong` inside `kbd`. The contents of `<code>` and math elements are literal to Markdown: `<code>__init__</code>` keeps the underscores and `<span class="math">x^2+y^2</span>` keeps both carets. The parser closes any remaining open tags at the end of the paragraph, heading or cell. A closing tag that doesn't match the innermost open tag appears as literal text. A self-closing inline tag has no children: `<x-note/>after` leaves `after` outside the element. Explicit HTML import follows HTML5 instead.

An inline `<template>` holds inert HTML. Markdown inside it does not introduce prose, references or footnotes. `parse_md` imports the element in isolation and recognizes an MDHTML operation when its contents and `data-op` are valid.

Use `import_mdhtml` to read symbolic MDHTML. When writing `md`, use this subset for embedded HTML:

- **Emitted elements:** `a`, `blockquote`, `br`, `caption`, `code`, `dd`, `del`, `div`, `dl`, `dt`, `em`, `figcaption`, `figure`, `h1` through `h6`, `hr`, `img`, `input`, `li`, `mark`, `ol`, `p`, `pre`, `section`, `span`, `strong`, `sub`, `sup`, `table`, `tbody`, `td`, `template`, `tfoot`, `th`, `thead`, `tr`, `ul`.
- **Other phrasing tags:** `u`, `kbd`, `b`, `i`, `ins`, `s` and `abbr`. A line containing only `<b>hi</b>` is a paragraph.
- **Custom elements:** tag names containing a hyphen.
- **Balanced containers:** an opening tag such as `div`, `section`, `table` or a custom element at the start of a line opens a raw HTML block. The block spans blank lines until all nested uses of that tag close. An unclosed container gets a closing tag and a warning.
- **Block links:** to link a raw heading or another HTML block, start the line with the opening `a` tag. Put the block’s opening tag immediately after it or on the next line. The whole link through `</a>` is one HTML block. A link around inline Markdown stays inline.
- **Comments:** readers ignore `<!-- ... -->` but keep the surrounding line breaks. HTML and GFM retain the comment. Block markers must be in their usual positions. For example, `<!-- draft --> # Title` displays `# Title` as text. Put the comment on a separate line above the heading.

Tags outside the subset, including `style`, `script`, `textarea`, `title`, `xmp`, forms, media and frames, appear as literal text. The parser does not sanitize attributes or URLs.

Use a fenced div (`:::`) or a [Markdown-enabled container](#markdown-inside-an-html-container) for block Markdown.

An explicit `{=html}` fence bypasses the HTML parser. The HTML exporter inserts its contents verbatim. Close your tags where you want their effect to end. An unclosed `<div>` can enclose the rest of the page, including later messages.

```markdown
Literal: <video src="x.mp4"></video>. Accepted: <u>underline</u> and
<custom-card kind="note">custom elements</custom-card>.
```

```html
<p>Literal: &lt;video src="x.mp4"&gt;&lt;/video&gt;. Accepted: <u>underline</u> and
<custom-card kind="note">custom elements</custom-card>.</p>
```

The closed vocabulary is the export contract. An exporter faces only the subset: custom elements without a native rendering are transparent wrappers (render children, drop the tag), the task-list checkbox `input` maps to a checked or empty box, and other `input`s degrade the same wrapper way. Because rejected markup became text at parse time, no exporter can silently drop author content, and a new phrasing or container element can be admitted to the subset without changes to any exporter's error handling. Each converter documents its treatment of elements it does not render natively.

### Markdown inside an HTML container

To parse blocks of Markdown inside a `div`, `section`, `blockquote` or custom container, put its opening tag with `markdown="1"` on a line of its own. Put the closing tag on its own line too. The parser consumes the attribute and keeps the container and its children together. The value can also be single-quoted or unquoted. Other values do not enable Markdown.

```markdown
<section markdown="1" class="notes">
**Review** the figures.

- Check totals
- Attach receipts
</section>
```

Indentation works as in a fenced div. Four spaces can start a code block. An unclosed container produces a warning.

Inside a raw HTML block, `markdown="1"` has no effect. For Markdown in table cells, use a [pipe table](#pipe-tables) or a [list-table](#list-tables).

## Template tokens

Template-language recognition is opt-in. A `TemplateDelimiter(syntax, open, close)` configuration preserves matching Jinja, Mustache, or similar tokens without executing them. For example:

```python
templates = [
    TemplateDelimiter("mustachebare", "{{{", "}}}"),
    TemplateDelimiter("mustache", "{{", "}}"),
]
md2mdhtml("Hello {{ name }} and {{{ bio }}}", templates=templates)
```

produces:

```html
<p>Hello <template data-op="mustache:value" data-name="name"></template> and <template data-op="mustachebare:value" data-name="bio"></template></p>
```

The authored construct is a template token; its semantic value is an Operation. MDHTML uses `data-op="syntax:action"` and `data-name` for its normalized name. Optional inert operand containers use `data-arg`, an optional `data-name`, and `data-content` on the selected operand. Source delimiters and sigils disappear. Formatting and HTML inside a scanned token's name remain literal data.

Opening delimiters must be unique. Syntax names may repeat, allowing several delimiters to map to the same downstream syntax. When openers overlap, the longest matching opener is tried first regardless of configuration order. Without `balance`, the first closing delimiter ends the token. An unmatched opener remains literal text.

`balance=(open_char, close_char)` enables nested scanning. While looking for the configured closing delimiter, the scanner counts the balance characters and accepts the close only at depth zero. Balance characters inside ordinary single- or double-quoted strings are ignored; a backslash escapes the next character. Both balance values must be distinct single characters. For example:

```python
expressions = [TemplateDelimiter("expression", "${", "}", balance=("{", "}"))]
```

preserves `${make({"x": "}"})}` with body `make({"x": "}"})`.

The default `form="auto"` makes a token a body-level carrier when it is the only non-whitespace content on its source line; otherwise it is inline. `form="inline"` always produces an inline carrier, including on a line by itself. `form="block"` recognizes only whole-line tokens, leaving an embedded opener literal. No form attribute is serialized: a carrier in body position is block, while one inside phrasing content is inline, subject to the body-run rule above.

A delimiter may register sigil spellings, `sigils=(open, inverted, close)`. Mustache registers `("#", "^", "/")`. A bare name or `.` becomes `syntax:value`; the markers become `syntax:section`, `syntax:inverted`, and `syntax:end`; anything else becomes `syntax:unknown`. `data-name` holds the normalized operand without its sigil. Without sigils every body is a value name.

A section marker on its own line between rows of a pipe table or list-table is a row instruction. MDHTML puts its `template` element between the rows with the column count in `data-columns`. An `operation` callback receives the semantic values and the placement (`inline`, `block` or `row`). Document table projections and HTML row callbacks include the table's `columns` count for full-width preview rows. Markdown callbacks omit that HTML layout information. Use `tokens()` for the original spelling and source positions.

A configured opener takes precedence over other inline syntax in Markdown prose. Code spans, fenced and indented code blocks, math and raw converter payloads stay literal. That includes `<code>` and `<span class="math">` in a Markdown paragraph.

In a raw HTML block, fields can occur in the text between tags, even inside a `pre` or `code` element. Comments and the insides of recognized tags stay literal. In `<div title="a > {{x}}">{{y}}</div>`, only `y` is a field. Unsupported tags are ordinary text. Template languages cannot change their delimiters within the source.

HTML uses the `operation` encoder callback. GFM, Typst/PDF and DOCX use `tmpl(node)`. The fields are `syntax`, `action`, `name`, `args`, `content` and `form`. Each argument holds blocks, and Python projections also include its plain `text`. `content` selects one argument by index. GFM calls the renderer once per operation. Without a renderer, it shows the operation's MDHTML `template` element as code. It does not reconstruct the source delimiters. Ambiguous marked and unmarked template content remains opaque HTML.

### Filling sections

Python's `fill_md` and JavaScript's `fillMd` expand the Markdown source before rendering. For example, put the markers around a whole list item to repeat it:

```markdown
{{#grants}}
- {{client.name}}: {{amount}} shares
{{/grants}}
{{^grants}}
No grants.
{{/grants}}
```

A nonempty list repeats the section once per item. A nonempty dictionary or other true value includes it once. Use `{{.}}` for the current item or value. Look up field names from the innermost section outwards. In `{{client.name}}`, once the filler finds `client`, it looks up `name` there. A false value, zero, an empty string or an empty collection selects the inverted section instead.

Open and close a section by name in the same Markdown source scope. An inline section can contain emphasis, links or inline HTML, but it cannot start inside one of them and end outside it. The same rule applies to paragraphs, list items and table cells. Standalone markers can surround whole blocks in the same container or whole rows in a pipe table or list-table. Each raw HTML block counts as one scope. Tags inside it do not constrain pairing, so keep the HTML balanced when repeating or omitting a section.

A variable replaces the token itself. For example, `> {{name}}` retains the quote prefix. A standalone section marker occupies its whole line, including the newline. Omitting a section or a `{python}` block with no output preserves blank lines on either side.

Missing or null fields leave their markers in place for later filling. Known fields inside an unresolved section can still expand. The filler interprets tokens inside a substituted value in the current scope. A section cannot start in one value and end in another.

### Previewing filled fields

Python's `preview_md` and JavaScript's `previewMd` parse the same Markdown that `fill_md` and `fillMd` produce. The MDHTML preview labels nearby text with `span[data-field]`. A label marks the start of a value, not its extent. It can move or be absent when a field supplies syntax, such as the number in `{{n}}. Payment`.

In the [grants example](#filling-sections), `#grants` labels the start of the list once. Each item can have its own `client.name` and `amount` labels. For an empty list, `^grants` labels “No grants.” Omitted sections have no label. If `grants` is missing, the unresolved markers remain `template` elements like any other unfilled token.

### MediaWiki instructions

The wikitext importer uses the same carrier for semantic MediaWiki calls. The operation vocabulary is `mediawiki:parameter`, `mediawiki:transclude`, `mediawiki:function`, `mediawiki:magic`, and `mediawiki:invoke`. `data-name` holds the parameter, template, function, magic-word, or module name. Arguments remain in source order as inert child elements; a named argument also has `data-name`:

```html
<template data-op="mediawiki:transclude" data-name="Example">
  <div data-arg>positional</div>
  <div data-arg data-name="label">value</div>
</template>
```

Argument content is recursively parsed, so nested links and calls retain MDHTML meaning. No expansion occurs. A call whose result supplies partial wikitext syntax cannot be represented as an instruction in place; the importer preserves the whole affected construct as raw `wikitext` data instead. File and image links become image nodes carrying their original MediaWiki source for downstream URL and media policy.

`wiki2mdhtml` parses headings, paragraphs, emphasis, lists, links, math, references, simple rectangular tables and common literal HTML into `Document` nodes. Comments, category links, behavior switches and media remain identifiable for downstream cleanup. If a complete table cannot become a structured table, the importer keeps its text and parses links and templates inside it. Extension blocks and unsupported block HTML remain raw `wikitext`. Rust's `wiki2gfm` writes the resulting document as GitHub Markdown.

### Generic directives

Inline text directives (`:name{attrs}` and `:name[label]{attrs}`) produce semantic operations using the same `<template data-op>` carrier with `data-op="directive:text"`. A directive name starts with an ASCII letter followed by ASCII letters, digits, `-`, or `_`. A colon immediately preceded by another colon is ignored, so `::name{...}` and `:::` fenced divs stay unchanged.

Directives require a trailing attribute block (`{}` or a valid `#id`, `.class`, or `key=value` list) so prose colons such as `:hover` or `:8080` stay literal text. An optional `[label]` is parsed as inline Markdown and stored at `args[0]` with `data-content` (`content = 0`). `#id`, space-joined `.class`, and `key=value` pairs become named `data-arg` children:

```html
<template data-op="directive:text" data-name="codex-file-citation"><div data-arg data-name="path">/tmp/report.xlsx</div><div data-arg data-name="sheet">Sheet1</div></template>
```

Render directives in HTML with `callbacks={'operation': ...}` and in GitHub Markdown, Typst, or Word with `tmpl(node)`. Unhandled directives remain inert template elements in HTML. `inlines` and `rewrite` report directives as `directive` with `name`, and `wrap_md` keeps directives unbroken across lines.

## HTML template elements

An HTML `template` contains parsed but inert HTML. fast5ever keeps those nodes in a `Document` node exposed as `template.content`; they do not appear in the template element's ordinary `children`. Each content node's `parent` is that fragment.

fast5ever does not model the browser DOM's separate template-contents owner document or adoption step. Within one tree its mutation methods move nodes directly between template contents and the main tree, and inserting a `Document` node with `append_child`, `insert_before`, or `replace_child` splices its children into the target and empties it.

An HTML template element without `data-op` has no MDHTML-specific meaning. Exporters preserve it when their target permits it and do not render its contents as ordinary flow content. An element with `data-op` is the semantic instruction carrier defined above.

`ops(doc, syntax=None, inner_first=False)` is the DOM-level inventory of those semantic operations. It returns their live fast5ever elements in document order, traversing `template.content` as well as ordinary children; `syntax` filters the namespace before `:`, and `inner_first=True` returns nested operations before their containers. Callers mutate the returned nodes directly: `detach()` removes an operation and `replace(...)` substitutes another node or document fragment.

## Converter-specific raw data

A Pandoc raw attribute carries an opaque payload for one converter. A format name contains one or more ASCII letters, digits, `-`, or `_`; its spelling and case are preserved in `data-format`. A fenced block whose entire info string is `{=name}`, or an inline code span followed immediately by `{=name}`, becomes an inert HTML `script` data block. A fenced payload is block content and an inline payload is phrasing content, as determined by the script element's position; no extra block/inline attribute is added.

````markdown
```{=docx}
<w:p><w:r><w:br w:type="page"/></w:r></w:p>
```
````

```html
<script type="application/vnd.mdhtml.raw" data-format="docx"><w:p><w:r><w:br w:type="page"/></w:r></w:p>
</script>
```

With no `data-encoding`, `textContent` is the exact payload, including leading and trailing whitespace, and consumers do not entity-decode it. If the payload contains an ASCII-case-insensitive `<script` or `</script`, or contains `<!--`, the producer escapes `&`, `<`, and `>` throughout the payload as HTML character references and marks it:

```html
<script type="application/vnd.mdhtml.raw" data-format="example" data-encoding="html">literal &lt;/script&gt; text</script>
```

Consumers perform exactly one HTML character-reference decoding pass when `data-encoding="html"`. They also accept explicit `data-encoding="base64"`, ignoring ASCII whitespace during base64 decoding and interpreting the decoded bytes as UTF-8. An unknown encoding, malformed base64, or invalid UTF-8 is dropped with a warning. Scripts with another `type` are not MDHTML raw data.

GFM export inserts raw `md` and `gfm` payloads verbatim by default. Use `{=gfm}` for GitHub-specific content. Set `raw` to choose which formats to pass through, including `html` for deliberate HTML passthrough. The writer shows other formats as code. A block keeps its `{=name}` fence label. An inline payload becomes escaped text in `<code data-format="name">`. Other finished-document exporters omit raw data for formats they do not handle.


## Active-code carriers

A fenced code block whose entire (trimmed) info string is one braced ASCII-alphanumeric word, Quarto-style, is an active-code block: `` ```{python} `` carries code the fill layer executes, where `` ```python `` merely displays it and a `{.python}` class stays inert styling data (running code never hides in a class). The carrier is `<script type="text/<lang>-block">` with the code as raw text, using the same `data-encoding` hazard rule as raw data above. The type alone is the activation marker: a bare `<script>` or `<script type="text/python">` in raw HTML remains inert passthrough, exactly as raw HTML is today. The center format executes nothing and displays nothing by itself; `mdhtml.fill.instantiate` is the one execution point for `{python}` blocks, and each converter decides per type what a carrier becomes in its output (the default: dropped from final documents, echoable as code in audit registers).

## Callbacks

A callback receives the semantic node and its default markup. Return `None` to keep the default or a string to replace it. Both `md2mdhtml` and `mdhtml2html` insert replacements verbatim. The exporter does not repair nesting, prefix ids, highlight code or add headings to the table of contents inside a replacement. To keep the node's prepared attributes and formatting, wrap the default markup.

Child callbacks finish before their enclosing node callback. Operation operands remain inert. Callbacks do not traverse plain image-alt or attribute text. An `image` callback receives textual `alt`, `url` and `title`, and replaces only the image. A block image is an `image_block`: its `attrs` are those of its `p`, and its one child is the image. The `image_block` callback runs after the image's own callback and replaces the `p` too. The `paragraph` callback does not run for a block image. Callback data uses the same semantic projection as Document inspection; source spelling and offsets belong to the separate source APIs.

With `implicit_figures=True`, an implicit Figure owns a structured caption and block body independently of its image. The Figure callback receives those semantic values and the rendered Figure as its default HTML. Image callbacks receive the original textual alt and can replace the image without deleting the caption. No image-source snapshot, `caption_html`, or `content_html` fields are added to the Figure. MDHTML encoding retains the image alt.

Return markup that fits the enclosing element. For example, an `image` callback can replace an inline PDF thumbnail with a link. To display a PDF viewer in a `details` element, replace the whole paragraph with `image_block`. Putting `details` inside the paragraph would split it when a browser reads the result.

## Converter obligations

These rules apply to `mdhtml2html`, `mdhtml2gfm`, `mdhtml2typst` and external converters such as `mdhtml2docx`. They define how to interpret the markup. Each converter documents how it represents a feature when the output format has no direct equivalent.

- **Cross-references.** An `a` with `data-ref` (or a `span` with `data-refs` grouping several) is a symbolic reference to be resolved and rendered per the captions and cross-references section; a converter never emits the empty carrier unresolved.
- **Raw data.** Decode and insert raw payloads for the destination format. GFM displays unselected formats as code. Other finished-document exporters omit payloads for unrelated formats.
- **Custom elements** without a native rendering are transparent wrappers: render the children, drop the tag.
- **Panels.** `div[data-panel]` carries the title/body structure and independent callout/disclosure properties defined above. Titles are labels, not headings. Formats without folding always render the complete body.
- **Table widths.** HTML, Typst and DOCX require one `colwidths` entry per [column](#column-widths). The HTML exporter also applies the table’s `width` attribute as an inline style.
- **Range markers.** Template `section`/`inverted` and `end` operations are paired siblings around the content they control. Converters render unfilled range instructions visibly when appropriate; the content between markers remains normal flow content.
- **Active-code carriers.** A `text/<lang>-block` script is template code, not content: dropped from final documents by default, echoable as code where an audit register wants it, and never executed by any converter (`instantiate` alone executes).

The class words with assigned converter behavior — `math` for math carriers, `footnotes` on the footnote `section`, and `bibliography` on a bibliography container — are reserved by this section. `details` and `callout-*` are authoring aliases normalized to panels by the `md` importer, not class-based export rules. Other class words are inert data for styling.

## Warnings

`md2mdhtml(...).warnings` gives the 1-based source line for an unclosed code fence, math block, fenced div, raw HTML container, `markdown="1"` container or comment. A pipe table discards cells beyond its declared width and warns on each row that loses nonempty content.

If two footnotes have the same label, mdhtml keeps the first definition and warns about the duplicate. Markdown definitions take precedence over definitions imported from raw HTML.

Visible mistakes such as a rejected tag shown as text or an unmatched `***` produce no warning. Exporters report their own `warnings`, for example for an unresolvable reference in lenient mode or a malformed raw payload.


## Portable core

The elements and annotations above form the portable MDHTML core: the vocabulary every `mdhtml2*` converter must understand. The core is a converter support guarantee, not an input whitelist. Other HTML elements remain ordinary nodes in the MDHTML DOM, and the HTML5 parser handles them normally. MDHTML deliberately does not define how every converter lowers those elements, nor does it define CSS interpretation, browser layout, sanitization, or byte-exact serialization.

## Possible extensions

This section is non-normative. The syntax below is not reserved, and documents and exporters must not rely on it until it moves into the dialect definition.

Templates could hold conditional per-format content or non-flow page regions such as headers, footers, and covers. A future form might use attributes such as `data-when-format="docx"` or `data-region="header"`; the inert template content would remain ordinary parsed MDHTML for a matching exporter to convert. Raw payload fallbacks could pair a raw-data script with visible portable content in a containing element. Templates referenced as reusable fragments are also possible, but would require macro expansion rules for cycles, ids, and cloning.
