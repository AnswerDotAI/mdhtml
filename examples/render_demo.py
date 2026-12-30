"Build legal_demo.ipynb's siblings: source md, plus rendered md, html, docx, typst, and pdf."
from pathlib import Path
from fastcore.nbio import read_nb
from letter import letter_pdf
from mdhtml import mdhtml2gfm, mdhtml2html, parse_md
from mdhtml.mustache import MUSTACHE, mustache_code, mustache_pill, mustache_text
from mdhtml2docx import mdhtml2docx
from mdhtml2docx.mdhtml2docx import mustache_fields

d = Path(__file__).parent
src = '\n\n'.join(c.source for c in read_nb(d/'legal_demo.ipynb').cells if c.cell_type in ('raw', 'markdown')) + '\n'
(d/'legal_demo.md').write_text(src)
doc = parse_md(src, templates=MUSTACHE)
mdhtml2gfm(doc, dest=d/'legal_demo-render.md', number_headings='legal', tmpl=mustache_code)

def _tok(n, h):
    if n['form'] == 'row': return mustache_pill(n, h)
    if n['action'] != 'value':
        marker = f'<code>{mustache_text(n)}</code>'
        return f'<div>{marker}</div>' if n['form'] == 'block' else marker
    return f'<input name="{n["name"]}" placeholder="{n["name"]}">'

mdhtml2html(doc, dest=d/'legal_demo.html', number_headings='legal', callbacks={'operation': _tok})
mdhtml2docx(doc, d/'legal_demo.docx', tmpl=mustache_fields, number_headings='legal')


def _control(node):
    "Interactive form register: variables become click-and-type content controls (markers stay literal automatically)"
    return 'control', node['name']

mdhtml2docx(doc, d/'legal_demo-form.docx', tmpl=_control, number_headings='legal')


def _bound(node):
    "Synced form register: every control for a variable is a live view of one shared XML node"
    return 'bound', node['name']

mdhtml2docx(doc, d/'legal_demo-bound.docx', tmpl=_bound, number_headings='legal')


typ = letter_pdf(doc, d/'legal_demo.pdf')
(d/'legal_demo.typ').write_text(typ)
