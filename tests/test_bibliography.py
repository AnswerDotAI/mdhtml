import shutil, pytest
from mdhtml import parse_md, mdhtml2html, mdhtml2gfm, mdhtml2typst, mdhtml2pdf, Document

PAPER = r'''---
cite_style: numeric
---

# Paper

## Introduction {#sec-intro}

See [@ruder; @merity], [see @ruder, p. 3], [@ruder]{ref=text}, and [-@ruder].

See [Clause @sec-intro, second sentence] and [@sec-intro]{ref=page}.

::: bibliography
Howard and Ruder {#ruder year=2018a}
: Jeremy Howard and Sebastian Ruder. *Universal Language Model Fine-tuning*.
: Proceedings of ACL.

Merity et al. {#merity year=forthcoming}
: Stephen Merity et al. *Regularizing Language Models*.
:::
'''


def test_bibliography_export_story():
    document = parse_md(PAPER)
    entry = document.blocks[-1]['entries'][0]
    assert entry['year'] == '2018a' and entry['author'][0]['text'] == 'Howard and Ruder'
    symbolic = document.mdhtml()
    assert 'year="2018a"' in symbolic and 'data-suffix=", p. 3"' in symbolic
    numeric = mdhtml2html(document, hl=None)
    assert '[<a href="#ruder">1</a>, <a href="#merity">2</a>]' in numeric
    assert 'Howard and Ruder [1]' in numeric and 'second sentence' in numeric and 'Universal Language Model' in numeric
    assert 'id="ruder"' in numeric and 'id="merity"' in numeric
    author_year = mdhtml2html(document, cite_style='author-year', hl=None)
    assert 'Howard and Ruder, 2018a' in author_year and 'Merity et al., forthcoming' in author_year
    gfm = mdhtml2gfm(document)
    assert r'\[1, 2\]' in gfm and r'\[1\] ' in gfm and 'second sentence' in gfm and '[@' not in gfm
    typst = mdhtml2typst(document)
    assert r'#link(<ruder>)[1]' in typst and '#metadata(none) <ruder>' in typst
    assert '#ref(<sec-intro>, form: "page"' in typst and 'second sentence' in typst
    assert 'Howard and Ruder (2018a)' in mdhtml2typst(document, cite_style='author-year')
    prepared, index = document.prepare()
    assert all(n['type'] != 'bibliography' for n in prepared.blocks)
    assert mdhtml2html(prepared, hl=None) == numeric
    inlines = [c for b in index.blocks(prepared) for c in b.get('children', ())]
    assert any(n['type'] == 'reference_field' and n['target'] == 'sec-intro' and n['variant'] == 'page' for n in inlines)
    assert all(n['type'] != 'reference' for n in inlines)
    unnum, unnum_idx = parse_md('# Top {#sec-top}\n\n[@sec-top]').prepare()
    with pytest.raises(ValueError, match='sec-top'): unnum_idx.blocks(unnum)
    assert any(c['type'] == 'reference_field' for c in unnum_idx.blocks(unnum, external_numbering=True)[-1]['children'])
    assert document.blocks[-1]['entries'][0] == entry
    draft = parse_md(PAPER.replace('[@ruder; @merity]', '[@ruder; @missing, p. 4]'))
    assert 'missing, p. 4' in mdhtml2html(draft, refs='lenient')
    for bad in (parse_md('---\ncite_style: bad\n---\n\ntext'), parse_md('::: bibliography\nNot a list\n:::\n')):
        for export in (lambda d: d.index(), mdhtml2html, mdhtml2gfm, mdhtml2typst):
            with pytest.raises(ValueError): export(bad)
    assert Document.from_mdhtml(symbolic).blocks == document.blocks


@pytest.mark.skipif(shutil.which('typst') is None, reason='requires the Typst CLI')
def test_bibliography_pdf(tmp_path):
    dest = tmp_path/'paper.pdf'
    mdhtml2pdf(parse_md(PAPER), dest)
    assert dest.read_bytes().startswith(b'%PDF-')


def test_bibtex_import(tmp_path):
    from mdhtml.bibtex import bibtex2md
    bib = tmp_path/'sources.bib'
    bib.write_text(r'''@misc{paper_1, title={A study}, author={Ann Li and Joe Wu}, date={2023-07-05}}
@misc{book, title={The book}, author={A Smith and B Lee and C Garcia}, year={in press}}''')
    md = '''@Paper_1 report this (@Book). See [also @book, p. 2] and [aka @paper_1, with [video](https://example.org)].

`@book` [@book](https://example.org/@book) @other

```python
@book
```'''
    converted = bibtex2md(md, bib)
    assert converted.startswith('[@paper_1]{ref=text} report this [@book]. See [also @book, p. 2]')
    assert md[md.index('`@book`'):] in converted
    html = mdhtml2html(parse_md(converted))
    assert 'Li and Wu' in html and '2023' in html and 'Smith et al., in press' in html
    assert 'href="https://example.org">video</a>' in html and 'A study' in html
    bib.write_text(bib.read_text() + '@misc{book:2024, title={Another book}}')
    with pytest.raises(ValueError, match='book:2024'): bibtex2md('@book:2024', bib)
