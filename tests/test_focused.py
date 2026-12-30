"Focused dialect/math/raw-HTML behavior (ported from tests/focused.rs)."
from pathlib import Path
from types import MappingProxyType
import pytest, re

from mdhtml import Document, blocks, inlines, md2mdhtml, mdhtml2html, mdhtml2typst, parse_md, rewrite
from helpers import assert_html

FIX = Path(__file__).parent / "fixtures"

def test_dialect_fixture():
    md = (FIX / "dialect.md").read_text()
    expected = (FIX / "dialect.html").read_text()
    assert_html(md2mdhtml(md, implicit_figures=True), expected)
    plain_links = md2mdhtml(md + '\nhttps://example.net <https://example.org>\n', bare_autolinks=False)
    assert '<a href="https://example.net"' not in plain_links and 'https://example.net' in plain_links
    assert '<a href="https://example.org">https://example.org</a>' in plain_links

def test_flanking_treats_unicode_punctuation_as_punctuation():
    html = md2mdhtml("(“***{{company_common_name}}***”)")
    assert "“<em><strong>{{company_common_name}}</strong></em>”" in html
    html = md2mdhtml("“__{{x}}__”")
    assert "“<strong>{{x}}</strong>”" in html


def test_math_document():
    source = 'Inline \\(y\\), $x$ costs $5 and $$z$$.\n\n\\[\na^2\n\\]\n'
    html = md2mdhtml(source)
    assert '<span class="math inline">y</span>' in html and '$x$' in html and '$5 and' in html
    assert '$$z$$' in html and '<div class="math display">a^2</div>' in html
    dollars = md2mdhtml(source, math='dollars')
    assert '<span class="math inline">x</span>' in dollars and '$5 and' in dollars and '$$z$$' in dollars
    for src,tex in (('$5 and $x^2$ and $y$', ['x^2','y']), ('$a$5$', ['5']), (r'$\$5$ and $a\$b$', [r'\$5',r'a\$b'])):
        assert re.findall('math inline">(.*?)<', md2mdhtml(src, math='dollars')) == tex
    assert 'class="math' not in md2mdhtml(source, math='off')
    untouched = md2mdhtml(source, math='on')
    assert 'class="math' not in untouched and '\\(y\\)' in untouched and '\\[' in untouched


def test_callback_markup_is_final():
    src = "Before `x` after."
    replacement = "<kbd id='x'>X</kbd>"
    callbacks = dict(code=lambda node, default: replacement)
    assert replacement in md2mdhtml(src, callbacks=callbacks)
    assert replacement in mdhtml2html(parse_md(src), callbacks=callbacks, id_prefix='msg-')
    note = '<p>Custom</p>\n'
    assert note in md2mdhtml('See [^n].\n\n[^n]: Note', callbacks={'plain': lambda n, h: note})


def test_long_nonascii_words_near_autolink_cap_do_not_error():
    for boundary in ("(", "a: ", "x '"):
        for count in (126, 127, 128, 129, 130, 200):
            inp = boundary + "é" * count + " _x_"
            html = md2mdhtml(inp)
            assert "é" * count in html
            assert "<em>x</em>" in html

def test_bare_autolinks_in_brackets():
    link = '<a href="http://x.org/a">http://x.org/a</a>'
    # A bare URL ends at a `]` it did not open
    assert f"See {link} " in md2mdhtml("Text^[See http://x.org/a]")
    assert md2mdhtml("http://x.org/a] http://x.org/a[1]") == f'<p>{link}] <a href="http://x.org/a%5B1%5D">http://x.org/a[1]</a></p>\n'
    # Bare URLs and emails stay text directly inside brackets that can become a link, image or span
    assert md2mdhtml("[http://x.org/a](http://x.org/a)") == f"<p>{link}</p>\n"
    assert md2mdhtml("[mail a@b.com or see www.x.org](/c)") == '<p><a href="/c">mail a@b.com or see www.x.org</a></p>\n'
    assert_html(md2mdhtml("![see http://x.org/a](i.png)"), '<p><img src="i.png" alt="see http://x.org/a"></p>\n')
    assert md2mdhtml("[see http://x.org/a]{.c} [a@b.com]") == '<p><span class="c">see http://x.org/a</span> [a@b.com]</p>\n'
    assert [n["type"] for n in inlines("[http://x.org/a](/c) http://x.org/a")] == ["link", "text", "text", "autolink"]
    html = md2mdhtml('[<a href="/x">go</a>]{.accent} [see [^n]]{.hint} [<https://x.org>](/outer)\n\n[^n]: note')
    assert '<span class="accent"><a href="/x">go</a></span>' in html and '<span class="hint">see <sup' in html
    assert '[<a href="https://x.org">https://x.org</a>](/outer)' in html

def test_attr_gate_requires_marker():
    # Pandoc-style marker-first bodies attach
    assert_html(md2mdhtml('# H {#h .c}\n'), '<h1 id="h" class="c">H</h1>')
    assert_html(md2mdhtml('![x](/i.png){width="50%"}\n', implicit_figures=True),
        '<figure><img src="/i.png" alt="x" width="50%"><figcaption>x</figcaption></figure>')
    # kramdown colon forms attach
    assert_html(md2mdhtml('Some text\n{: #id .cls}\n'), '<p id="id" class="cls">Some text</p>')
    # a colon-marked list with an unknown bare word is still an attr list (consumed, word ignored)
    assert_html(md2mdhtml('Some text\n{: nope}\n'), '<p>Some text</p>')
    # ALDs are gone: a definition-shaped line isolated by blanks is visible literal text
    assert_html(md2mdhtml('{:note: #id .cls}\n\nSome text\n'), '<p>{:note: #id .cls}</p><p>Some text</p>')
    # bare-word bodies stay literal
    assert_html(md2mdhtml('Some text\n{note}\n'), '<p>Some text\n{note}</p>')
    assert_html(md2mdhtml('Some text\n{great note}\n'), '<p>Some text\n{great note}</p>')
    assert_html(md2mdhtml('Some text\n{note .x}\n'), '<p>Some text\n{note .x}</p>')
    assert '[word]{note}' in md2mdhtml('A [word]{note} here\n')
    # key=value only counts when the first token is a pair
    assert_html(md2mdhtml('Text\n{foo k=1}\n'), '<p>Text\n{foo k=1}</p>')


def test_trailing_attrs_with_prose_quotes():
    # A lone quote in heading text must not hide the trailing attr block (#23)
    assert_html(md2mdhtml('# Alpha\'s beta {k="v"}\n'), '<h1 k="v">Alpha\'s beta</h1>')
    assert_html(md2mdhtml('# He said "run {k="v"}\n'), '<h1 k="v">He said "run</h1>')
    # ...nor shift it onto an earlier inline span's brace
    assert_html(md2mdhtml('# [Alpha]{.cls} the firm\'s charter {k="v"}\n'),
        '<h1 k="v"><span class="cls">Alpha</span> the firm\'s charter</h1>')
    # quoted braces inside values still shield the opener
    assert_html(md2mdhtml('# H {a="x{y"}\n'), '<h1 a="x{y">H</h1>')
    # a block that closes before end of line is not a trailing attr
    assert_html(md2mdhtml('# H {a="v"} tail}\n'), '<h1>H {a="v"} tail}</h1>')

def test_emphasis_strong_strike_trailing_attrs():
    assert_html(md2mdhtml('a **x**{.c} b\n'), '<p>a <strong class="c">x</strong> b</p>')
    assert_html(md2mdhtml('a *x*{: .c} b\n'), '<p>a <em class="c">x</em> b</p>')
    assert_html(md2mdhtml('a ~~x~~{#i .c} b\n'), '<p>a <del id="i" class="c">x</del> b</p>')
    assert_html(md2mdhtml('a ***x***{.c} b\n'), '<p>a <em class="c"><strong>x</strong></em> b</p>')
    assert_html(md2mdhtml('a **x**{: note} b\n'), '<p>a <strong>x</strong> b</p>')   # bare word consumed, ignored
    # bare words and non-adjacent braces stay literal
    assert_html(md2mdhtml('a **x**{note} b\n'), '<p>a <strong>x</strong>{note} b</p>')
    assert_html(md2mdhtml('a **x** {.c} b\n'), '<p>a <strong>x</strong> {.c} b</p>')

def test_table_ial_line_attaches():
    html = md2mdhtml('a|b\n-|-\n1|2\n{: .c}\nnext')
    assert html.startswith('<table class="c">') and '<p>next</p>' in html


def test_list_table():
    src = r'''::: list-table {.sig custom-style="Borderless Table"}
* - {: colspan=2} **Agreement**

* - {: rowspan=2} Company

    Signatories:

    - Director
    - Witness
  - Signature
* - Date
:::'''
    assert_html(md2mdhtml(src), r'''<table class="sig" custom-style="Borderless Table"><tbody>
<tr><td colspan="2"><strong>Agreement</strong></td></tr>
<tr><td rowspan="2">Company<p>Signatories:</p><ul><li>Director</li><li>Witness</li></ul></td><td>Signature</td></tr>
<tr><td>Date</td></tr></tbody></table>''')
    assert_html(md2mdhtml('::: list-table\n* - Keep\n* Not a row\n:::'),
        '<div class="list-table"><ul><li><ul><li>Keep</li></ul></li><li>Not a row</li></ul></div>')


def test_table_dash_widths():
    for sep, widths in (("|---|---------|", "3fr 9fr"), (" :--- | ---------: ", "3fr 9fr"), ("|:-:|---|", "1fr 3fr")):
        src = f"| A | B |\n{sep}\n| x | [link](https://example.com) |\n"
        html = md2mdhtml(src)
        assert f'colwidths="{widths}"' in html
        assert_html(html, md2mdhtml(src + f'{{: colwidths="{widths}"}}'))
    nested = "> - | A | B |\n>   |:---|---------:|\n>   | x | y |\n"
    assert 'colwidths="3fr 9fr"' in md2mdhtml(nested)


    for sep in ("|---|---|", "|:---|---:|", "|:---:| --- |", "|------|------|"):
        assert "colwidths" not in md2mdhtml(f"| A | B |\n{sep}\n| x | y |\n")
    assert "colwidths" not in md2mdhtml("| A |\n|:-----:|\n| x |\n")
    src = "| A | B |\n|---|---------|\n| x | y |\n"
    ial = '{: colwidths="1fr 1fr"}'
    for authored in (ial + "\n" + src, src + ial, src + ': Caption {colwidths="1fr 1fr"}'):
        html = md2mdhtml(authored)
        assert 'colwidths="1fr 1fr"' in html
        assert 'colwidths="3fr 9fr"' not in html

def test_raw_attribute_blocks_and_inlines():
    html = md2mdhtml('```{=docx}\n<w:br w:type="page"/>\n```\n')
    assert html == '<script type="application/vnd.mdhtml.raw" data-format="docx"><w:br w:type="page"/>\n</script>\n'
    html = md2mdhtml('a `<w:br/>`{=docx} b')
    assert html == '<p>a <script type="application/vnd.mdhtml.raw" data-format="docx"><w:br/></script> b</p>\n'
    html = md2mdhtml('```{=my-fmt_2}\nx\n```\n')  # names: alphanumeric plus - and _
    assert 'data-format="my-fmt_2"' in html
    html = md2mdhtml('```{=example}\nliteral </script> & text\n```\n')
    assert 'data-encoding="html"' in html and '&lt;/script&gt; &amp; text' in html
    # Not raw: empty name, extra info tokens, space before brace, bad name chars
    assert 'script' not in md2mdhtml('```{=}\nx\n```\n')
    assert 'script' not in md2mdhtml('```python {=docx}\nx\n```\n')
    assert 'script' not in md2mdhtml('a `x` {=docx} b')
    assert 'script' not in md2mdhtml('a `x`{=a b} c')

def test_ref_syntax():
    html = md2mdhtml('see [@sec-pay] here')
    assert '<a href="#sec-pay" data-ref=""></a>' in html
    html = md2mdhtml('in [-@sec-pay], the')
    assert '<a href="#sec-pay" data-ref="bare"></a>' in html
    html = md2mdhtml('per [Clause @sec-pay].')
    assert '<a href="#sec-pay" data-ref="">Clause</a>' in html
    html = md2mdhtml('the terms in [@sec-a; @sec-b; @sec-c] survive')
    assert_html(html, '<p>the terms in <span data-refs=""><a href="#sec-a" data-ref=""></a>'
        '<a href="#sec-b" data-ref=""></a>'
        '<a href="#sec-c" data-ref=""></a></span> survive</p>')
    html = md2mdhtml('see [-@sec-pay]{ref=page}')
    assert '<a href="#sec-pay" data-ref="bare page"></a>' in html
    for src in ('see [@sec-pay] here', 'per [Clause @sec-pay].', 'as [see @sec-pay, p. 3] shows'):
        assert md2mdhtml(src, bare_autolinks=False) == md2mdhtml(src)

def test_ref_non_matches():
    assert 'data-ref' not in md2mdhtml('mail [user@host] today')     # no space before @
    assert 'data-suffix=" x"' in md2mdhtml('odd [@sec x] here')
    assert '<a href="#sec-b" data-ref="">Two</a>' in md2mdhtml('a [@sec-a; Two @sec-b] b')
    assert '<a href="/u">@sec-x</a>' in md2mdhtml('[@sec-x](/u)')    # links win
    assert '[@]' in md2mdhtml('empty [@] ref')

def test_para_attrs_ial_only():
    assert md2mdhtml('text {.x}') == '<p>text {.x}</p>\n'            # same-line para attrs are gone
    assert_html(md2mdhtml('text\n{: .x}\nnext'), '<p class="x">text</p><p>next</p>')
    assert 'Hello world' in md2mdhtml('text\n{: .lead} Hello world {.x}')
    assert md2mdhtml('{: .x}\ntext') == '<p class="x">text</p>\n'    # glued IAL above binds
    html = md2mdhtml('text\n\n{: .x}')                               # isolated IAL is literal
    assert '<p>{: .x}</p>' in html and 'class' not in html
    assert md2mdhtml('# H\n\n[a]: /u\n{: .x}\ntext') == '<h1>H</h1>\n<p class="x">text</p>\n'
    html = md2mdhtml('one\n\n{: .x}\n\ntwo')
    assert '<p>{: .x}</p>' in html and 'class' not in html
    src = '> {: .x}\n> {: .y}\n\ntext\n{: .x}'
    assert rewrite(src, {'text':lambda n:n['source'].upper()}) == '> {: .X}\n> {: .Y}\n\nTEXT\n{: .x}'
    assert md2mdhtml('# H {.x}') == '<h1 class=\"x\">H</h1>\n'                # headings keep same-line attrs

def test_table_captions():
    html = md2mdhtml('| a |\n|---|\n| 1 |\n: My caption {#tbl-x}')
    assert '<table id="tbl-x">' in html and '<caption>My caption</caption>' in html
    html = md2mdhtml('| a |\n|---|\n| 1 |\n: Cap *em* {.wide}')
    assert 'class="wide"' in html and '<caption>Cap <em>em</em></caption>' in html
    assert '<caption>' not in md2mdhtml('| a |\n|---|\n\n: Not a caption')   # blank line: no attach
    assert '<caption>' not in md2mdhtml('| a |\n|---|\n::: x\n:::')          # fenced div, not caption

def test_inline_notes():
    html = md2mdhtml('Fact.^[With a *note*.]')
    assert 'class="footnote-ref"' in html and '<em>note</em>' in html and 'class="footnotes"' in html
    html = md2mdhtml('A.^[one] B.[^x]\n\n[^x]: two')
    assert html.count('<li id=') == 2
    html = md2mdhtml('[See [^x]](/one) [Read ^[note]](/two)\n\n[^x]: text')
    assert html.count('class="footnote-ref"') == 2 and '](/one)' in html and '](/two)' in html
    assert 'id=' not in md2mdhtml('# Hello')

def test_implicit_figures_are_opt_in():
    src = '![A cap](i.png){#fig-x .wide}'
    assert_html(md2mdhtml(src), '<p><img src="i.png" alt="A cap" id="fig-x" class="wide"></p>')
    html = md2mdhtml(src, implicit_figures=True)
    assert_html(html, '<figure id="fig-x" class="wide"><img src="i.png" alt="A cap"><figcaption>A cap</figcaption></figure>')
    assert '<p>text <img' in md2mdhtml('text ![A cap](i.png)')   # not alone: no figure
    assert blocks(src)[0]["type"] == "paragraph"


def test_lone_images_and_formulas_are_blocks():
    def image(node, default_html): return f'<a href="{node["url"]}">{node["alt"]}</a>' if node['url'].endswith('.pdf') else None
    def image_block(node, default_html):
        child, = node['children']
        assert_html(default_html, f'<p><a href="{child["url"]}">{child["alt"]}</a></p>')      # `image` has already run
        return f'<details>{child["alt"]}</details>'
    src = 'Text\n![a](a.pdf)\nMore ![b](b.png) ![d](d.pdf)\n\\[x\\]\nand $$y$$\n\n- item\n  ![c](c.pdf)\n- end\n'
    html = md2mdhtml(src, callbacks={'image': image, 'image_block': image_block})
    assert_html(html, '<p>Text</p><details>a</details><p>More <img src="b.png" alt="b"> <a href="d.pdf">d</a></p><div class="math display">x</div>'
        '<p>and $$y$$</p><ul><li>item<details>c</details></li><li>end</li></ul>')
    assert_html(md2mdhtml('![a](a.png)'), '<p><img src="a.png" alt="a"></p>')

    table = '<table><tr><td><img src="a.pdf" alt="a"></td><td><p><img src="b.pdf" alt="b"></p></td></tr></table><!-- note -->'
    html = mdhtml2html(parse_md(table), callbacks={'image': image, 'image_block': image_block})
    assert '<td><a href="a.pdf">a</a></td>' in html and '<td><details>b</details></td>' in html

    # Beside a list marker or footnote label, they are the item's text
    src = '- ![a](a.pdf)\n  more\n- $$x$$\n\n<div>q</div>\n\n1. ![b](b.pdf)\n\n2. t[^n]\n\n[^n]: ![c](c.pdf)\n'
    html = mdhtml2html(parse_md(src), callbacks={'image': image, 'image_block': lambda node, html: '<details></details>'})
    assert '<li><a href="a.pdf">a</a>\nmore</li>' in html and '<li>$$x$$</li>' in html and '<details>' not in html

    source = '1. $$x$$\n2. $$\n   y\n   $$\n\n$$a$$ and $$b$$\n\n$$c$$'
    assert_html(md2mdhtml(source, math='dollars'), '<ol><li>$$x$$</li><li><div class="math display">y</div></li></ol>'
        '<p>$$a$$ and $$b$$</p><div class="math display">c</div>')
    assert not any(node['type'] == 'math_inline' for node in inlines(source, math='dollars'))


def test_div_closers_respect_open_leaves_and_close_innermost_first():
    assert_html(md2mdhtml('::: note Some title'), '<p>::: note Some title</p>')
    h = md2mdhtml('::: note\n\n```\n:::\n```\n\nafter\n\n:::\n')                # colon line inside an open fence is code text
    assert_html(h, '<div class="note"><pre><code>:::\n</code></pre><p>after</p></div>')
    h = md2mdhtml('::: outer\n::: inner\ntext\n:::\nmore\n:::\n')               # equal fences: innermost div closes first
    assert_html(h, '<div class="outer"><div class="inner"><p>text</p></div><p>more</p></div>')
    h = md2mdhtml('::::note\nhi\n\n:::\n\nbye\n::::\n')                         # closers match their opener's length exactly,
    assert_html(h, '<div class="note"><p>hi</p><p>:::</p><p>bye</p></div>')     # so a longer fence can hold a literal colon line
    h = md2mdhtml('::: note\n\n- item\n\n:::\n\nafter\n')                       # the closer reaches past an open list
    assert_html(h, '<div class="note"><ul><li>item</li></ul></div><p>after</p>')

def test_strict_numbered_lists():
    assert_html(md2mdhtml("3. a\n4. b\n"), "<p>3. a\n4. b</p>")                     # a numbered list opens only at 1
    assert_html(md2mdhtml("5. # a\n"), "<p>5. # a</p>")                             # any other numbered line is text, whole
    assert [n["start"] for n in inlines("1984. a\n")] == [0]
    assert_html(md2mdhtml("1. a\n2. b\n5. c\n"), "<ol><li>a</li><li>b</li></ol><p>5. c</p>")  # breaking the sequence breaks out of the list
    assert_html(md2mdhtml("1. a\n1. b\n2. c\n"), "<ol><li>a</li></ol><ol><li>b</li><li>c</li></ol>")   # numbers may repeat or increment
    from mdhtml.mustache import MUSTACHE
    for block in ('![x](p)', '$$x$$', 'term\n: definition', '{{x}}'):
        last = parse_md(f'1. one\n{block}\n2. two', templates=MUSTACHE).blocks[-1]
        assert last['type'] == 'list' and last['start'] == 2
    h = md2mdhtml("1. a\n2. b\n\npara\n\n3. c\n")                                   # a same-level block interrupts; the sequence resumes
    assert_html(h, '<ol><li>a</li><li>b</li></ol><p>para</p><ol start="3"><li>c</li></ol>')
    h = md2mdhtml("1. a\n\npara\n\n2. b\n")                                         # a list of one item resumes too
    assert_html(h, '<ol><li>a</li></ol><p>para</p><ol start="2"><li>b</li></ol>')
    h = md2mdhtml("1. a\n2. b\n\n## H\n\n3. c\n")                                   # a heading at or above the open section ends resumability
    assert_html(h, "<ol><li>a</li><li>b</li></ol><h2>H</h2><p>3. c</p>")
    h = md2mdhtml("## S\n\n1. a\n2. b\n\n### sub\n\npara\n\n3. c\n")                # a deeper heading keeps the list resumable
    assert_html(h, '<h2>S</h2><ol><li>a</li><li>b</li></ol><h3>sub</h3><p>para</p><ol start="3"><li>c</li></ol>')
    h = md2mdhtml("1. a\n2. b\n\n- x\n- y\n\n3. c\n")                               # a new list at the same level becomes the resume target
    assert_html(h, "<ol><li>a</li><li>b</li></ol><ul><li>x</li><li>y</li></ul><p>3. c</p>")
    assert_html(md2mdhtml("- a\n  1. x\n"), "<ul><li>a<ol><li>x</li></ol></li></ul>")     # the rules apply at every nesting level
    assert_html(md2mdhtml("1) a\n2) b\n"), "<p>1) a\n2) b</p>")                     # only the dot marker makes a numbered list

def test_empty_inlines_and_escaped_subscript():
    doc = parse_md('# \n\n| A | B |\n|---|---|\n| 1 | |\n')
    assert doc.blocks[0]['children'] == []
    assert doc.blocks[1]['rows'][0]['cells'][1]['content'][0]['children'] == []
    assert_html(md2mdhtml(r'~a\~~ ~\~~ ~a~~b~'), '<p><sub>a~</sub> <sub>~</sub> <sub>a~~b</sub></p>')

def test_inlines_metadata_matches_scanner():
    url_nodes = [n for n in inlines('See https://example.com>foo') if n['type'] == 'autolink']
    assert len(url_nodes) == 1 and url_nodes[0]['url'] == 'https://example.com>foo'
    mail_nodes = [n for n in inlines('Email ab@c.com>foo') if n['type'] == 'autolink']
    assert len(mail_nodes) == 1 and mail_nodes[0]['url'] == 'mailto:ab@c.com'
    xrefs = [n for n in inlines('[@sec-a]{.cls}{ref=page}') if n['type'] == 'xref']
    assert len(xrefs) == 1 and xrefs[0]['tokens'] == 'page'


def test_document_meta_and_table_spans():
    doc = parse_md('---\nz: 1\na: 2\nm: 3\n---\n\nhi\n')
    assert list(doc.meta) == ['z', 'a', 'm'] and isinstance(doc.meta, MappingProxyType)
    with pytest.raises(TypeError): doc.meta['x'] = '1'
    assert Document.from_mdhtml('<p>x</p>', frontmatter='---\rtitle: CR\r---\r').meta == {'title': 'CR'}
    tbl = parse_md('<table><tr><td colspan="1000000000">x</td><td colspan="abc">y</td></tr></table>')
    assert tbl.blocks[0]['columns'] == 1_000_000_001
    assert 'columns: 1000000001' in mdhtml2typst(tbl)
