r"""Export semantic `Document` trees and MDHTML fragments to native Typst markup and compile PDFs via the `typst` CLI.

Cross-references, numbering, figures, tables, footnotes, and code map to live Typst constructs; LaTeX math renders through `mitex`; `{=typst}` raw payloads splice verbatim; and template tokens render through an optional `tmpl` callable.

```{python}
from mdhtml import parse_md
typst_src = mdhtml2typst(parse_md("# Report\n\nSummary paragraph."))
assert "= Report" in typst_src and not typst_src.warnings
```

`mdhtml2typst` raises `ValueError` on invalid reference targets or numbering schemes; `mdhtml2pdf` raises `FileNotFoundError` or `subprocess.CalledProcessError` if `typst` is missing or compilation fails.
"""
# - order: 4
# - title: Typst and PDF export

from __future__ import annotations

import re, subprocess, tempfile
from pathlib import Path

from fastcore.meta import delegates

from .export import HeadingNums, import_mdhtml

__all__ = ["mdhtml2typst", "mdhtml2pdf", "Typst"]

MITEX = "@preview/mitex:0.2.7"

_INLINE = dict(emph="emph", strong="strong", strike="strike", highlight="highlight", superscript="super", subscript="sub")
_SYM = dict(decimal="1", lowerLetter="a", lowerRoman="i", upperLetter="A", upperRoman="I")

_esc_re = re.compile(r"[\\`#$*_@<>\[\]~/]")
_line_re = re.compile(r"(?m)^([ \t]*)([-+=])")


def _esc(s):
    "Escape Typst markup characters, plus list/term markers at line starts."
    s = _esc_re.sub(lambda m: "\\" + m[0], s)
    return _line_re.sub(r"\1\\\2", s)


def _str(s): return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def _rawarg(s):
    "A backtick raw-block argument holding `s` verbatim (fence longer than any internal run)."
    s = s.strip()
    f = "`" * max(1, max((len(r) for r in re.findall(r"`+", s)), default=0) + 1)
    pad = " " if s[:1] == "`" or s[-1:] == "`" else ""
    return f"{f}{pad}{s}{pad}{f}"


def _numbering_code(scheme):
    "A Typst numbering function computing Word-style full-context numbers for `scheme`."
    hn = HeadingNums(scheme)
    out = ["#let mdhtml-numbering(..ns) = {", "  let n = ns.pos()"]
    for i, (lvl, _) in enumerate(hn.scheme):
        full = lvl if "%2" in lvl else "".join(t for t, _ in hn.scheme[:i + 1])
        parts = re.split(r"%(\d)", full)
        expr = " + ".join(f'numbering("{_SYM[hn.scheme[int(p) - 1][1]]}", n.at({int(p) - 1}))' if j % 2 else f'"{p}"'
            for j, p in enumerate(parts) if j % 2 or p) or '""'   # the title level shows nothing
        out.append(f"  {'if' if i == 0 else 'else if'} n.len() == {i + 1} {{ {expr} }}")
    return "\n".join(out) + "\n}\n#set heading(numbering: mdhtml-numbering)"




class _TypstExporter:
    def __init__(self, document, index, tmpl, table_styles=None):
        self.index = index
        self.targets, self.number_headings = self.index.targets, self.index.number_headings
        self.tmpl, self.fnotes, self.fnotes_done = tmpl, document.footnotes, set()
        self.table_styles = {k.lower(): v for k, v in (table_styles or {}).items()}
        self.warnings = list(document.warnings)
        self.has_math = self.need_page_nums = False
        self.need_eq_nums = any(t['kind'] == 'equation' for t in self.targets.values())
        self.unnumbered = self.unlisted = False

    def _blocks(self, blocks): return "\n\n".join(text for b in blocks if (text := self._block(b)))
    def _inline(self, items): return "".join(self._inline_el(item) for item in items)
    def _label(self, node): return f" <{i}>" if (i := node['attrs'].get('id')) else ""

    def _block(self, node):
        cls = (node.get('attrs') or {}).get('class', '').split()
        prev = (self.unnumbered, self.unlisted)
        self.unnumbered |= 'unnumbered' in cls
        self.unlisted |= 'unlisted' in cls
        try: return self._block_body(node)
        finally: self.unnumbered, self.unlisted = prev

    def _block_body(self, node):
        kind = node['type']
        if kind == 'heading':
            body, lbl = self._inline(node['children']), self._label(node)
            if not (self.unnumbered or self.unlisted): return '=' * node['level'] + ' ' + body + lbl
            opts = [f"level: {node['level']}"] + (['numbering: none'] if self.unnumbered else []) + (['outlined: false'] if self.unlisted else [])
            return f"#heading({', '.join(opts)})[{body}]{lbl}"
        if kind in ('paragraph', 'plain'): return self._inline(node['children']) + self._label(node)
        if kind == 'panel':
            title = node['title']
            text = self._inline(title['children']) if title is not None else _esc(node['label'])
            head = f'#strong[{text}]' + (self._label(title) if title is not None else '') if text else ''
            return '\n\n'.join(s for s in (head + self._label(node), self._blocks(node['body'])) if s)
        if kind == 'block_quote': return f"#quote(block: true)[{self._blocks(node['children'])}]"
        if kind == 'thematic_break': return '#line(length: 100%)'
        if kind == 'list':
            items = [('☒ ' if item['checked'] else '☐ ') if item['checked'] is not None else '' for item in node['items']]
            items = [f"[{marker}{self._blocks(item['blocks'])}]" for marker, item in zip(items, node['items'])]
            start = f"start: {node['start']}, " if node['ordered'] and node['start'] != 1 else ''
            return f"#{'enum' if node['ordered'] else 'list'}({start}{', '.join(items)})"
        if kind == 'code_block':
            text = node['text']
            fence = '`' * max(3, max((len(r) for r in re.findall(r'`+', text)), default=0) + 1)
            return f"{fence}{node['lang'] or ''}\n{text.rstrip(chr(10))}\n{fence}"
        if kind == 'definition_list':
            out = []
            for item in node['items']:
                terms = [('#metadata(none)' + self._label(t) if t['attrs'].get('id') else '') + self._inline(t['children']) for t in item['terms']]
                out.extend(f"/ {', '.join(terms)}: {self._blocks(body)}" for body in item['definitions'])
            return '\n'.join(out)
        if kind == 'table': return self._table(node)
        if kind == 'figure': return self._figure(node)
        if kind == 'math_block': return self._math(node, True)
        if kind == 'raw_block': return node['text'] if node['format'] == 'typst' else None
        if kind == 'operation': return self._template(node)
        if kind in ('div', 'element'): return self._blocks(node['children'])
        return None

    def _template(self, node): return self.tmpl(node) if self.tmpl is not None else None

    def _table(self, node):
        rows = [(section, row) for section in ('head', 'rows', 'foot') for row in node[section]]
        cells = [row['cells'] for _, row in rows if row['type'] == 'row']
        ncols = node['columns']
        attrs = node['attrs']
        widths = attrs.get('colwidths')
        args = [f"columns: ({', '.join(widths.split())})" if widths else f'columns: {ncols}']
        aligns = next(([c['align'] or 'left' for c in row] for row in cells if any(c['align'] for c in row)), None)
        if aligns: args.append(f"align: ({', '.join(aligns)})")
        names = [attrs.get('custom-style', ''), *attrs.get('class', '').split()]
        if style := next((self.table_styles[n.lower()] for n in names if n.lower() in self.table_styles), None): args.append(style)
        lines = [f'  {arg},' for arg in args]
        for section, row in rows:
            if row['type'] == 'operation':
                if text := self._template(row): lines.append(f'  table.cell(colspan: {ncols})[{text}],')
                continue
            body = ', '.join(self._cell(cell) for cell in row['cells'])
            if section == 'head': body = f'table.header({body})'
            elif section == 'foot': body = f'table.footer({body})'
            lines.append(f'  {body},')
        body = 'table(\n' + '\n'.join(lines) + '\n)'
        if not node['caption'] and not attrs.get('id'): return '#' + body
        caption = f", caption: [{self._inline(node['caption'])}]" if node['caption'] else ''
        supplement = self.index.reftypes['tbl'][0]
        return f'#figure({body}{caption}, kind: table, supplement: [{_esc(supplement)}])' + self._label(node)

    def _cell(self, cell):
        spans = [f"{key}: {cell['attrs'][key]}" for key in ('colspan', 'rowspan') if int(cell['attrs'].get(key, '1')) > 1]
        body = self._blocks(cell['content'])
        return f"table.cell({', '.join(spans)})[{body}]" if spans else f'[{body}]'

    def _figure(self, node):
        caption = f", caption: [{self._inline(node['caption'])}]" if node['caption'] else ''
        supplement = self.index.reftypes['fig'][0]
        return f"#figure([{self._blocks(node['body'])}]{caption}, supplement: [{_esc(supplement)}])" + self._label(node)

    def _image(self, node):
        src, attrs = node['url'], node['attrs']
        if ':' in src.split('/')[0]:
            self.warnings.append(f"image {src.split('?')[0]!r} is not a local file; alt text used")
            return None
        args = [_str(src)]
        args += [f'{key}: {float(value) * 0.75:g}pt' for key in ('width', 'height') if (value := attrs.get(key, '')).isdigit()]
        return f"image({', '.join(args)})"

    def _inline_el(self, node):
        kind = node['type']
        if kind == 'text': return _esc(node['text'])
        if kind == 'link': return self._link(node)
        if kind == 'reference': return self._reference(node)
        if kind == 'reference_field': return self._reference_field(node)
        if kind == 'math_inline': return self._math(node, False)
        if kind == 'code': return f"#raw({_str(node['text'])})"
        if kind == 'soft_break': return '\n'
        if kind == 'hard_break': return '\\ '
        if kind == 'footnote_ref': return self._footnote(node['label'])
        if kind == 'image': return f'#box({image})' if (image := self._image(node)) else _esc(node['alt'])
        if kind == 'operation': return self._template(node) or ''
        if kind == 'raw_inline': return node['text'] if node['format'] == 'typst' else ''
        if kind == 'element_inline' and node['tag'] == 'input':
            return ('☒' if 'checked' in node['attrs'] else '☐') if node['attrs'].get('type') == 'checkbox' else ''
        if kind == 'element_inline' and node['tag'] == 'br': return '\\ '
        if kind in _INLINE: return f"#{_INLINE[kind]}[{self._inline(node['children'])}]"
        if kind == 'span': return ('#metadata(none)' + self._label(node) if node['attrs'].get('id') else '') + self._inline(node['children'])
        if kind == 'element_inline': return self._inline(node['children'])
        return ''

    def _math(self, node, block):
        self.has_math = True
        tex = node['tex']
        if not block and node['display']: tex = r'\displaystyle ' + tex
        math = f"#{'mitex' if block else 'mi'}({_rawarg(tex)})"
        if not block or not self.need_eq_nums: return math
        return math + self._label(node) if node['attrs'].get('id') else '#[\n#set math.equation(numbering: none)\n' + math + '\n]'

    def _footnote(self, label):
        if label in self.fnotes_done: return f'#footnote(<fn-{label}>)'
        if label not in self.fnotes: return ''
        self.fnotes_done.add(label)
        return f'#footnote[{self._blocks(self.fnotes[label])}] <fn-{label}>'

    def _link(self, node):
        href, body = node['url'], self._inline(node['children'])
        if not href.startswith('#'): return f'#link({_str(href)})[{body}]'
        if href[1:] in self.targets: return f'#link(<{href[1:]}>)[{body}]'
        self.warnings.append(f'link to unknown anchor {href} left as text')
        return body

    def _reference(self, node): return self._inline(self.index.plan(node['items']))

    def _reference_field(self, part):
        target, variant, prefix = part['target'], part['variant'], part['prefix']
        if variant != 'page' and (variant == 'text' or part['kind'] in ('text', 'paragraph')):
            return _esc(prefix) + f"#link(<{target}>)[{_esc(part['text'])}]"
        args = [f'supplement: [{_esc(prefix.strip())}]' if prefix else 'supplement: none']
        if variant == 'page':
            args.insert(0, 'form: "page"')
            self.need_page_nums = True
        return f"#ref(<{target}>, {', '.join(args)})"


def mdhtml2typst(
    src,                                            # `Document`, symbolic MDHTML string, or `fast5ever` DOM (never mutated)
    dest: str | Path | None = None,                 # Optional `.typ` output file path
    reftypes: dict | None = None,                   # Override reference-type prefixes
    number_headings: str | dict | bool | None = None,# Scheme name, `{lvlText: numFmt}` dict, `False` to disable, or `None`
    tmpl=None,                                      # Optional `(node) -> str | None` renderer for semantic operations
    table_styles: dict | None = None,               # Case-insensitive mapping of `custom-style` or CSS class name to Typst `table(...)` args
    prelude: str = "",                              # Typst preamble inserted before generated imports and setup
    cite_style: str | None = None,                  # Citation style (`'author-year'`, `'numeric'`, or `None` to inherit metadata)
) -> Typst:                                         # Exported Typst markup (`str` subclass) carrying `.warnings`
    r"""Export a `Document` or symbolic MDHTML as native Typst markup without modifying the input.

    References, numbering, figures, tables, and footnotes remain live Typst constructs; citations are prepared as linked text. LaTeX math uses `mitex`, `{=typst}` raw payloads pass through verbatim, and `custom-style` takes priority over CSS classes in `table_styles`.
    """
    document, index = import_mdhtml(src).prepare(reftypes=reftypes, number_headings=number_headings, cite_style=cite_style)
    ex = _TypstExporter(document, index, tmpl, table_styles)
    body = ex._blocks(document.blocks)
    parts = [prelude.rstrip()] if prelude else []
    if ex.has_math: parts.append(f'#import "{MITEX}": mi, mitex')
    if ex.need_eq_nums: parts.append('#set math.equation(numbering: "(1)")')
    if ex.number_headings is False: parts.append('#set heading(numbering: none)')
    elif ex.number_headings is not None: parts.append(_numbering_code(ex.number_headings))
    if ex.need_page_nums: parts.append('#set page(numbering: "1")')
    res = Typst("\n".join(parts) + ("\n\n" if parts else "") + body + "\n", ex.warnings)
    if dest is not None: Path(dest).write_text(res, encoding="utf-8")
    return res


@delegates(mdhtml2typst)
def mdhtml2pdf(
    src,               # `Document`, symbolic MDHTML string, or `fast5ever` DOM
    dest: str | Path,  # Output PDF path (relative image paths resolve against `dest.parent`)
    **kwargs,          # Forwarded to `mdhtml2typst`
) -> Typst:            # Intermediate `Typst` markup carrying `.warnings`
    "Compile `src` to a PDF at `dest` by rendering `mdhtml2typst` and running the `typst` CLI on `PATH`."
    dest = Path(dest)
    t = mdhtml2typst(src, **kwargs)
    with tempfile.NamedTemporaryFile("w", dir=dest.parent, suffix=".typ", delete=False) as f:
        f.write(t)
        tmp = Path(f.name)
    try: subprocess.run(["typst", "compile", str(tmp), str(dest)], check=True)
    finally: tmp.unlink(missing_ok=True)
    return t


class Typst(str):
    "Exported Typst markup (`str` subclass) carrying the export's `.warnings` list."

    def __new__(cls, s: str, warnings: list):
        self = super().__new__(cls, s)
        self.warnings = warnings
        return self

    def __getnewargs__(self): return (str(self), self.warnings)
