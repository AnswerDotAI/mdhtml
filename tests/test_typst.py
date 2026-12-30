import shutil

import pytest

from mdhtml import parse_md, mdhtml2pdf, mdhtml2typst
from mdhtml.mustache import MUSTACHE


def test_printable_document():
    source = r'''## Notes {#sec-notes}

Some *em* and **strong** with `code`, ~~del~~, and x^2^.

> Quoted.

---

Escape #let, $5, a_b, [x], @user, 3/4 and http://x.co here.
A soft
= break line.

- One
  - Sub

1. First
2. Second

para

3. Third
4. Fourth

- [x] Done
- [ ] Todo

```rust
fn main() {}
```

Inline \(a^2\) and:

$$
E=mc^2
$$

Pay {{amt}} now.
Before <template>hidden [@missing]</template><template data-op="x:y">hidden words</template> after.

See [Notes](#sec-notes).

![Remote plot](https://example.com/plot.png)

![CDN plot](//cdn.example/plot.png) and ![local](plot.png?version=2#plot)

| Signature |
|---|
| Sam |
{: .sig custom-style="Borderless Table"}

| Initials |
|---|
| SH |
{: .sig}

```{=typst}
#pagebreak()
```

```{=docx}
<w:p/>
```
'''
    doc = parse_md(source, math='dollars', implicit_figures=True, templates=MUSTACHE)
    out = mdhtml2typst(doc, tmpl=lambda n: f'#field("{n["name"]}")', table_styles={'borderless table': 'stroke: none', 'sig': 'inset: 10pt'})
    assert '#emph[em]' in out and '#strong[strong]' in out and '#raw("code")' in out
    assert '#strike[del]' in out and '#super[2]' in out and '#quote(block: true)[Quoted.]' in out and '#line(length: 100%)' in out
    assert r'Escape \#let, \$5, a\_b, \[x\], \@user, 3\/4 and' in out
    assert '#link("http://x.co")' in out and 'break line.' in out and '\n= break' not in out
    assert '#list([One\n\n#list([Sub])])' in out and '#enum([First], [Second])' in out
    assert '#enum(start: 3, [Third], [Fourth])' in out and '[☒ Done]' in out and '[☐ Todo]' in out
    assert '```rust\nfn main() {}\n```' in out and '#mi(`a^2`)' in out and '#mitex(`E=mc^2`)' in out
    assert 'Pay #field("amt") now.' in out and '#pagebreak()' in out
    assert '#link(<sec-notes>)[Notes]' in out and 'w:p' not in out
    assert 'caption: [Remote plot]' in out and any('https://example.com/plot.png' in w for w in out.warnings)
    assert 'CDN plot' in out and '//cdn' not in out and 'image("plot.png")' in out
    assert out.count('stroke: none') == out.count('inset: 10pt') == 1
    plain = mdhtml2typst(doc, number_headings={'':'decimal', r'Section "A"\%2':'decimal'})
    assert r'"Section \"A\"\\"' in plain
    assert 'amt' not in plain and 'stroke: none' not in plain and 'inset: 10pt' not in plain
    assert 'hidden' not in plain and '#field("hidden words")' in out


def test_table_cell_alignment():
    out = mdhtml2typst('<table><thead><tr><td align="right">A</td></tr></thead>'
        '<tbody><tr><th align="center">B</th></tr><tr><td>C</td></tr></tbody></table>')
    assert 'align: right)[A]' in out and 'align: center)[#strong[B]]' in out

@pytest.mark.skipif(shutil.which('typst') is None, reason='typst CLI not installed')
def test_mdhtml2pdf(tmp_path):
    out = tmp_path/'doc.pdf'
    source = r'''## Pay {#sec-pay}

The [Term]{#d-t} rules.

A {#d-a}
: definition

\[
x = 1
\]{#eq-value}

\[
y = 2
\]

## Fees {#sec-fees}

<a href="#sec-pay">
<h3 id="sec-late">Late fees</h3>
</a>

See [@sec-pay; @sec-fees], [@sec-late]{ref=leaf}, [@d-t], [@d-a], and [@eq-value].[^1]

[^1]: A note.

| Party | Agreed |
|---|---:|
| Accepted ||
|^|^|
| Sam | Yes |

::: list-table
* - A
  - B
  - {: rowspan=2} C
* - D
* - {: align=right colspan=abc} E
  - F
  - G
:::

<table><thead><tr><th rowspan="2">Party</th><th>Payment</th></tr><tr><th>Due</th></tr></thead>
<tbody><tr><td>Sam</td><td>July</td></tr></tbody>
<tfoot><tr><td rowspan="2">Signed</td><td>Sam</td></tr><tr><td>Alex</td></tr></tfoot></table>
'''
    result = mdhtml2pdf(parse_md(source), out, number_headings='legal')
    assert '#mdhtml-heading-ref(<sec-late>, "Section ", leaf: true)' in result
    assert '#link(<sec-pay>)[Late fees]' in result
    assert 'colspan: 2, rowspan: 2)[Accepted]' in result
    assert 'table.cell(x: 0, y: 2, align: right)[E]' in result
    assert '#set math.equation(numbering: "(1)")' in result and '<eq-value>' in result
    assert '#set math.equation(numbering: none)' in result
    assert out.read_bytes().startswith(b'%PDF-') and not result.warnings and not list(tmp_path.glob('*.typ'))
