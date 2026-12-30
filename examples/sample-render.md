---
title: mdhtml feature sample
author: The mdhtml project
date: 2026-07-25
formdata:
  client: Riverbank Ltd
  office:
    name: North
    city: Leeds
  items:
    - {name: Widget, qty: "12"}
    - {name: Sprocket, qty: "3"}
  rush: ""
  departments:
    - name: Research
      people:
        - {name: Ada, skills: [Rust, Python]}
        - {name: Lin, skills: [Typst]}
    - name: Operations
      people:
        - {name: Sam, skills: [SQL]}
---

# mdhtml feature sample

This page is the DRY source of the feature tour: each section gives the Markdown source
for one feature, fenced as `markdown`. `mdhtml.tools.sample_md()` expands every such fence
by copying its body in unfenced immediately below, so the tour shows each feature's source
and its rendering without either being written twice. The expanded document is checked in
as `examples/sample-render.md`, and rendered as `docs/sample.html`. The document opens
with a `key: value` frontmatter block, which `viewmd` strips from the content, shows as a
metadata table, and uses for the page title.

## Headings, paragraphs, and inline formatting

`````markdown
### Project notes {#project-notes .section-title}

This paragraph uses *emphasis*, **strong emphasis**, `inline code`,
~~deleted text~~, ==highlighted text==, E=mc^2^, and H~2~O.
`````

### Project notes {#project-notes .section-title}

This paragraph uses *emphasis*, **strong emphasis**, `inline code`,
~~deleted text~~, ==highlighted text==, E=mc^2^, and H~2~O.

All six heading levels are available; deeper levels suit finely nested material:

`````markdown
#### Milestones

##### Third quarter

###### Week one
`````

#### Milestones

##### Third quarter

###### Week one

## Links, images, and autolinks

`````markdown
[fast.ai](https://www.fast.ai/){.external rel="nofollow"} is a normal link
with attributes.

Bare links such as https://example.org/docs are linked automatically.
Angle links work too: <https://example.com/spec>.

![A small thumbnail](puppy.jpg){.thumbnail width="96" height="48"}
`````

[fast.ai](https://www.fast.ai/){.external rel="nofollow"} is a normal link
with attributes.

Bare links such as https://example.org/docs are linked automatically.
Angle links work too: <https://example.com/spec>.

![A small thumbnail](puppy.jpg){.thumbnail width="96" height="48"}

## Lists and tasks

`````markdown
- Write the outline
- Check the examples
  - Keep them short
  - Keep them readable

1. Parse the Markdown
2. Render MDHTML
3. Add a stylesheet

- [x] Tables
- [x] Footnotes
- [ ] Final polish
`````

- Write the outline
- Check the examples
  - Keep them short
  - Keep them readable

1. Parse the Markdown
2. Render MDHTML
3. Add a stylesheet

- [x] Tables
- [x] Footnotes
- [ ] Final polish

## Block quotes and rules

`````markdown
> A block quote can contain normal inline Markdown.
>
> - It can also contain lists.
> - This is useful for callouts and quoted notes.

`````

> A block quote can contain normal inline Markdown.
>
> - It can also contain lists.
> - This is useful for callouts and quoted notes.

## Tables

`````markdown
| Feature | Status | Notes |
|:------|:------:|------:|
| Tables | ready | aligned columns |
| Math | ready | brackets mode |
| HTML | ready | raw or markdown-enabled |
`````

| Feature | Status | Notes |
|:------|:------:|------:|
| Tables | ready | aligned columns |
| Math | ready | brackets mode |
| HTML | ready | raw or markdown-enabled |

In a pipe table, `||` extends the cell on its left, `|^|` extends the cell above, and `| |` is empty.

`````markdown
| Property || Earth |
|---|---|---:|
| Temperature 1961-1990 | min | -89.2 °C |
|^| mean | 14 °C |
{: colwidths="1.2in 1fr 2fr"}
`````

| Property || Earth |
|---|---|---:|
| Temperature 1961-1990 | min | -89.2 °C |
|^| mean | 14 °C |
{: colwidths="1.2in 1fr 2fr"}

For several blocks in a cell, use a list-table. Each outer bullet starts a row and each inner bullet starts a cell.

`````markdown
::: list-table {.sig-block custom-style="Borderless Table"}
* - {: colspan=2} **Accepted and agreed**
* - {: rowspan=2} **Company**

    Signatories:

    - Director
    - Witness
  - Signature: __________________
* - Date: __________________
:::
`````

::: list-table {.sig-block custom-style="Borderless Table"}
* - {: colspan=2} **Accepted and agreed**
* - {: rowspan=2} **Company**

    Signatories:

    - Director
    - Witness
  - Signature: __________________
* - Date: __________________
:::

## Code

`````markdown
Inline code uses backticks, as in `Options::default()`.

``` rust {#example-code .numberLines startFrom="10"}
fn main() {
    println!("hello from mdhtml");
}
```

    let indented_code = true;
`````

Inline code uses backticks, as in `Options::default()`.

``` rust {#example-code .numberLines startFrom="10"}
fn main() {
    println!("hello from mdhtml");
}
```

    let indented_code = true;

## Mermaid diagrams

A `mermaid` code fence is an ordinary code block to the dialect; `md2html` and `viewmd`
emit it as a `<pre class="mermaid">` carrier and load mermaid.js to draw it in place:

`````markdown
```mermaid
graph LR
  md[Markdown] --> mdhtml[MDHTML] --> html[HTML]
```
`````

```mermaid
graph LR
  md[Markdown] --> mdhtml[MDHTML] --> html[HTML]
```


## Math in brackets mode

`````markdown
Inline math uses TeX parentheses: \(a^2 + b^2 = c^2\).

Display math can use TeX brackets or double dollars:

\[
\int_0^1 x^2\,dx = \frac{1}{3}
\]

$$
E = mc^2
$${#eq-energy}

The labelled display block is numbered on export: see [@eq-energy].
`````

Inline math uses TeX parentheses: \(a^2 + b^2 = c^2\).

Display math can use TeX brackets or double dollars:

\[
\int_0^1 x^2\,dx = \frac{1}{3}
\]

$$
E = mc^2
$${#eq-energy}

The labelled display block is numbered on export: see [@eq-energy].

## Attributes and spans

`````markdown
This paragraph gets attributes from the following block IAL.
{: #important-note .lead data-kind="sample"}

Bracketed spans work too: [small but important]{.small .important}.
Code spans can have attributes: `render()`{.api-call}.
`````

This paragraph gets attributes from the following block IAL.
{: #important-note .lead data-kind="sample"}

Bracketed spans work too: [small but important]{.small .important}.
Code spans can have attributes: `render()`{.api-call}.

## Definition lists

`````markdown
mdhtml
: A Markdown parser that renders MDHTML fragments.

brackets math
: Math mode that recognizes `\(...\)`, `\[...\]`, and `$$...$$`.

on math
: Math mode that preserves TeX delimiters for client-side renderers.

fenced div
: A Pandoc-style block container opened with colons.
`````

mdhtml
: A Markdown parser that renders MDHTML fragments.

brackets math
: Math mode that recognizes `\(...\)`, `\[...\]`, and `$$...$$`.

on math
: Math mode that preserves TeX delimiters for client-side renderers.

fenced div
: A Pandoc-style block container opened with colons.

## Footnotes

`````markdown
A short note can point to a footnote.[^sample-note]

[^sample-note]: Footnotes can contain *inline Markdown* and links such as
    <https://example.org/>.
`````

A short note can point to a footnote.[^sample-note]

[^sample-note]: Footnotes can contain *inline Markdown* and links such as
    <https://example.org/>.

## Abbreviations

`````markdown
The <abbr title="HyperText Markup Language, version 5">HTML5</abbr> standard changed the web.
`````

The <abbr title="HyperText Markup Language, version 5">HTML5</abbr> standard changed the web.

## Fenced divs

`````markdown
::: {#card-box .card}
### A fenced div

Fenced divs are useful for notes, cards, columns, and other styled sections.
They can contain normal **md**. This is an ordinary div, not a callout.
:::
`````

::: {#card-box .card}
### A fenced div

Fenced divs are useful for notes, cards, columns, and other styled sections.
They can contain normal **md**. This is an ordinary div, not a callout.
:::

## Callouts and disclosure panels

The first heading labels the panel; it is not a document heading. Headings later
in the body retain their normal meaning. Print exports always include the body.

`````markdown
::: {.callout-tip #tip-box}
### A useful tip

Use **explicit callouts** for advice that should stand out in every output format.
:::

::: {.callout-warning collapse="true"}
### Check before proceeding

This warning starts closed in HTML. Print and GitHub alerts show the full content.
:::

::: {.callout-note collapse="false"}
### More context

This note can fold, but starts open.
:::

::: details
### Supporting detail

A disclosure panel does not have to be a callout.
:::
`````

::: {.callout-tip #tip-box}
### A useful tip

Use **explicit callouts** for advice that should stand out in every output format.
:::

::: {.callout-warning collapse="true"}
### Check before proceeding

This warning starts closed in HTML. Print and GitHub alerts show the full content.
:::

::: {.callout-note collapse="false"}
### More context

This note can fold, but starts open.
:::

::: details
### Supporting detail

A disclosure panel does not have to be a callout.
:::

## Raw HTML

`````markdown
<section class="raw-panel">
<h3>Raw HTML section</h3>

<p>Raw HTML can stay open across blank lines until its matching close tag.</p>
</section>
`````

<section class="raw-panel">
<h3>Raw HTML section</h3>

<p>Raw HTML can stay open across blank lines until its matching close tag.</p>
</section>

Put the opening and closing tags on their own lines to parse Markdown inside a container:

`````markdown
<section markdown="1" class="notes">
Press <kbd>**Ctrl**</kbd> to select more than one item.
</section>
`````

<section markdown="1" class="notes">
Press <kbd>**Ctrl**</kbd> to select more than one item.
</section>

## The HTML subset

Raw HTML is a defined subset: the elements Markdown itself can produce, the
conventional phrasing tags like `<u>` and `<kbd>`, and custom elements.
Anything else — scripts, styles, frames, and the rest — renders as visible
text instead of being parsed, so pasted markup can never restyle the page or
swallow the document:

`````markdown
Literal, not markup: <blink>old tags</blink> and <script>alert(1)</script>.

Accepted: <u>underline</u>, <kbd>Ctrl</kbd>, and
<custom-card kind="note">custom elements</custom-card>.
`````

Literal, not markup: <blink>old tags</blink> and <script>alert(1)</script>.

Accepted: <u>underline</u>, <kbd>Ctrl</kbd>, and
<custom-card kind="note">custom elements</custom-card>.

For full-fidelity HTML anywhere, use a raw block: a fenced code block whose
info string is `{=html}` passes its body through untouched (and inline,
`` `<wbr>`{=html} ``):

`````markdown
```{=html}
<details><summary>Raw HTML block</summary>Any markup at all.</details>
```
`````

```{=html}
<details><summary>Raw HTML block</summary>Any markup at all.</details>
```

## Captions and figures

A paragraph that is exactly one image becomes a figure when `implicit_figures=True`,
with the alt text as its caption. A `: caption` line glued directly under a table captions the table, and
its trailing attribute list applies to the table:

`````markdown
![A cute puppy](puppy.jpg){#fig-diagram width="180"}

| Stage | Days |
|:------|------:|
| Ship  | 3    |
| Clear | 5    |
: Delivery stages {#tbl-stages}
`````

![A cute puppy](puppy.jpg){#fig-diagram width="180"}

| Stage | Days |
|:------|------:|
| Ship  | 3    |
| Clear | 5    |
: Delivery stages {#tbl-stages}

## Cross-references

Bracketed `@` references point at ids and render per backend (the docx exporter
makes live REF fields). Sections here get ids automatically from their text:

`````markdown
### Payment terms {#sec-payment}

#### Late fees {#sec-late}

Interest accrues per [@sec-late], within [-@sec-payment], as set out in
[Clause @sec-late]. The terms in [@sec-payment; @sec-late] survive termination.
See also [@fig-diagram] and [-@tbl-stages], or the mixed pair
[@fig-diagram; @tbl-stages]. Variants: the [-@sec-late]{ref=text} clause, on
page [-@sec-late]{ref=page}, paragraph [-@sec-late]{ref=leaf} of
[-@sec-late]{ref=rel}.
`````

### Payment terms {#sec-payment}

#### Late fees {#sec-late}

Interest accrues per [@sec-late], within [-@sec-payment], as set out in
[Clause @sec-late]. The terms in [@sec-payment; @sec-late] survive termination.
See also [@fig-diagram] and [-@tbl-stages], or the mixed pair
[@fig-diagram; @tbl-stages]. Variants: the [-@sec-late]{ref=text} clause, on
page [-@sec-late]{ref=page}, paragraph [-@sec-late]{ref=leaf} of
[-@sec-late]{ref=rel}.

## Citations and bibliographies

Bibliography terms contain explicit citation-author text, keys and optional year text. Their definitions are formatted entries. Use `cite_style: numeric` in frontmatter for numbered citations in bibliography order.

`````markdown
The method builds on [@howard2018]. [@howard2018]{ref=text} report the results. See [see @merity2017, p. 3], or suppress the author with [-@howard2018].

::: bibliography
Howard and Ruder {#howard2018 year=2018}
: Jeremy Howard and Sebastian Ruder. 2018. *Universal Language Model Fine-tuning for Text Classification*. Proceedings of ACL.

Merity et al. {#merity2017 year=forthcoming}
: Stephen Merity et al. *Regularizing and Optimizing LSTM Language Models*.
:::
`````

The method builds on [@howard2018]. [@howard2018]{ref=text} report the results. See [see @merity2017, p. 3], or suppress the author with [-@howard2018].

::: bibliography
Howard and Ruder {#howard2018 year=2018}
: Jeremy Howard and Sebastian Ruder. 2018. *Universal Language Model Fine-tuning for Text Classification*. Proceedings of ACL.

Merity et al. {#merity2017 year=forthcoming}
: Stephen Merity et al. *Regularizing and Optimizing LSTM Language Models*.
:::

## Raw passthrough

A fenced block whose info string is `{=name}`, or inline code followed by
`{=name}`, passes through for the converter that understands that format;
everyone else drops it:

`````markdown
```{=docx}
<w:p><w:r><w:br w:type="page"/></w:r></w:p>
```

```{=gfm}
GitHub-specific Markdown is inserted only in GFM output.
```
`````

```{=docx}
<w:p><w:r><w:br w:type="page"/></w:r></w:p>
```

```{=gfm}
GitHub-specific Markdown is inserted only in GFM output.
```
## Inline footnotes

An inline footnote needs no separate definition:

`````markdown
A quick aside.^[Inline footnotes hold arbitrary *inline* Markdown.]
`````

A quick aside.^[Inline footnotes hold arbitrary *inline* Markdown.]

## Template tokens and filling

Mustache-spelled tokens are recognized when a `templates=` configuration is passed (`viewmd` and `md2html` pass one by default) and render as inert pills without filling. `fillmd` fills them from the document's `formdata:`. Sample generation fills the live examples below and leaves their source fences unchanged. A variable substitutes text in place; a range's behavior is decided by its value's type: falsy drops it, a dict keeps it once as a scope, a list repeats it per item, and `{{^` keeps only on falsy:

`````markdown
Prepared for {{client}}.

{{#office}}
The {{name}} office ({{city}}) handles this matter.
{{/office}}

| Item | Qty |
|------|------|
{{#items}}
| {{name}} | {{qty}} |
{{/items}}

{{^rush}}
Standard processing applies.
{{/rush}}
`````

Prepared for Riverbank Ltd.

The North office (Leeds) handles this matter.

| Item | Qty |
|------|------|
| Widget | 12 |
| Sprocket | 3 |

Standard processing applies.

Nested sections scope each person's name within their department. The skills are a list of strings, addressed with `{{.}}`:

`````markdown
{{#departments}}
### {{name}}

{{#people}}
**{{name}}**

{{#skills}}
- {{.}}
{{/skills}}

{{/people}}
{{/departments}}
`````

### Research

**Ada**

- Rust
- Python

**Lin**

- Typst

### Operations

**Sam**

- SQL

