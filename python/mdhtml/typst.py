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

from .export import BlockRenderer, _Export, import_mdhtml, image_source, parse_colwidths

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


def _fence(text, minimum): return '`' * max(minimum, 1 + max(map(len, re.findall(r'`+', text)), default=0))

def _rawarg(s):
    "A backtick raw-block argument holding `s` verbatim (fence longer than any internal run)."
    s = s.strip()
    f = _fence(s, 1)
    pad = " " if s.startswith("`") or s.endswith("`") else ""
    return f"{f}{pad}{s}{pad}{f}"


def _numbering_code(levels):
    "A Typst numbering function computing full or leaf numbers for resolved `(lvlText, numFmt)` `levels`."
    out = ["#let mdhtml-numbering(leaf: false, ..ns) = {", "  let n = ns.pos()"]
    ancestors = []
    for i, (lvl, _) in enumerate(levels):
        parts = re.split(r"%(\d)", lvl)
        expr = " + ".join(f'numbering("{_SYM[levels[int(p) - 1][1]]}", n.at({int(p) - 1}))' if j % 2 else _str(p)
            for j, p in enumerate(parts) if j % 2 or p) or '""'   # the title level shows nothing
        prefix = f'(if leaf {{ "" }} else {{ {" + ".join(ancestors)} }}) + ' if ancestors and "%2" not in lvl else ''
        if lvl: ancestors.append(expr)
        out.append(f"  {'if' if i == 0 else 'else if'} n.len() == {i + 1} {{ {prefix}{expr} }}")
    out.append(r'''}
#set heading(numbering: mdhtml-numbering)
#let mdhtml-heading-ref(target, prefix, leaf: false) = context {
  let number = mdhtml-numbering(leaf: leaf, ..counter(heading).at(target))
  link(target, prefix + number.trim(".", at: end, repeat: false))
}''')
    return "\n".join(out)


class _TypstExporter(BlockRenderer):
    def __init__(self, document, index, tmpl, table_styles=None):
        self.index = index
        self.targets, self.number_headings = self.index.targets, self.index.number_headings
        self.tmpl, self.fnotes, self.fnotes_done = tmpl, document.footnotes, set()
        self.table_styles = {k.lower(): v for k, v in (table_styles or {}).items()}
        self.warnings = list(document.warnings)
        self.has_math = self.need_page_nums = False
        self.need_eq_nums = any(t['kind'] == 'equation' for t in self.targets.values())

    def _blocks(self, blocks): return "\n\n".join(text for b in blocks if (text := self.block(b)))
    def _inline(self, items): return "".join(self._inline_el(item) for item in items)
    def _label(self, node): return f" <{i}>" if (i := node['attrs'].get('id')) else ""

    def _heading(self, level, text):
        "Use Typst's `=` shorthand unless the heading needs to suppress its number or outline entry."
        opts = ''
        if self.unnumbered: opts += ', numbering: none'
        if self.unlisted: opts += ', outlined: false'
        return f'#heading(level: {level}{opts})[{text}]' if opts else '=' * level + ' ' + text

    def _panel(self, node):
        "A panel and its title can be separate link targets. Without a title, show the escaped label."
        title = node['title']
        if title: text, anchor = self._inline(title['children']), self._label(title)
        else: text, anchor = _esc(node['label']), ''
        head = f'#strong[{text}]{anchor}' if text else ''
        return '\n\n'.join(s for s in (head + self._label(node), self._blocks(node['body'])) if s)

    def _block(self, node):
        kind = node['type']
        if kind in ('paragraph', 'image_block', 'plain', 'heading'):
            text = self._inline(node['children'])
            if kind == 'heading': text = self._heading(node['level'], text)
            return text + self._label(node)
        if kind == 'panel': return self._panel(node)
        if kind == 'block_quote': return f"#quote(block: true)[{self._blocks(node['children'])}]"
        if kind == 'thematic_break': return '#line(length: 100%)'
        if kind == 'list': return self._list(node)
        if kind == 'code_block':
            text = node['text']
            fence = _fence(text, 3)
            return f"{fence}{node['lang'] or ''}\n{text.rstrip(chr(10))}\n{fence}"
        if kind == 'definition_list': return '\n'.join(self._definition(item) for item in node['items'])
        if kind == 'table': return self._table(node)
        if kind == 'figure': return self._figure(node)
        if kind == 'math_block': return self._math(node, True)
        if kind == 'raw_block': return node['text'] if node['format'] == 'typst' else None
        if kind == 'operation': return self._template(node)
        if kind in ('div', 'element'): return self._blocks(node['children'])
        return None

    def _template(self, node): return self.tmpl(node) if self.tmpl is not None else None

    def _span(self, node):
        anchor = '#metadata(none)' + self._label(node) if node['attrs'].get('id') else ''
        return anchor + self._inline(node['children'])

    def _definition(self, item):
        terms = ', '.join(map(self._span, item['terms']))
        return '\n'.join(f"/ {terms}: {self._blocks(body)}" for body in item['definitions'])

    def _list(self, node):
        marker = {True:'☒ ', False:'☐ ', None:''}
        def render(item): return f"[{marker[item['checked']]}{self._blocks(item['blocks'])}]"
        items = (self.with_classes(item, render) for item in node['items'])
        start = f"start: {node['start']}, " if node['ordered'] and node['start'] != 1 else ''
        return f"#{'enum' if node['ordered'] else 'list'}({start}{', '.join(items)})"

    def _table(self, node):
        ncols, attrs = node['columns'], node['attrs']
        widths = attrs.get('colwidths')
        args = [f"columns: ({', '.join(text for text, _ in parse_colwidths(widths, ncols))})" if widths is not None else f'columns: {ncols}']
        names = [attrs.get('custom-style', ''), *attrs.get('class', '').split()]
        if style := next((self.table_styles[n.lower()] for n in names if n.lower() in self.table_styles), None): args.append(style)
        y = 0
        for section, wrapper in (('head', 'header'), ('rows', None), ('foot', 'footer')):
            cells = []
            for row in node[section]:
                if row['type'] == 'operation':
                    if not (text := self._template(row)): continue
                    cells.append(f'table.cell(x: 0, y: {y}, colspan: {ncols})[{text}]')
                else: cells.extend(self._cell(cell, y) for cell in row['cells'])
                y += 1
            if wrapper and cells: args.append(f"table.{wrapper}({', '.join(cells)})")
            else: args.extend(cells)
        body = 'table(\n' + ''.join(f'  {arg},\n' for arg in args) + ')'
        if not node['caption'] and not attrs.get('id'): return '#' + body
        return self._figure(node, body)

    def _cell(self, cell, y):
        args = [f"x: {cell['column']}", f"y: {y}"]
        args.extend(f"{key}: {cell[key]}" for key in ('colspan', 'rowspan') if cell[key] > 1)
        if cell['align']: args.append(f"align: {cell['align']}")
        body = self._blocks(cell['content'])
        if cell['header']: body = f'#strong[{body}]'
        return f"table.cell({', '.join(args)})[{body}]"

    def _figure(self, node, table=None):
        caption = f", caption: [{self._inline(node['caption'])}]" if node['caption'] else ''
        if table is None: key,kind,body = 'fig','',f"[{self._blocks(node['body'])}]"
        else: key,kind,body = 'tbl',', kind: table',table
        supplement = self.index.reftypes[key][0]
        return f"#figure({body}{caption}{kind}, supplement: [{_esc(supplement)}])" + self._label(node)

    def _image(self, node):
        src, attrs = node['url'], node['attrs']
        path,_ = image_source(src)
        if not path:
            self.warnings.append(f"image {src.split('?')[0]!r} is not a local file; alt text used")
            return _esc(node['alt'])
        args = [_str(path)]
        args += [f'{key}: {float(value) * 0.75:g}pt' for key in ('width', 'height') if (value := attrs.get(key, '')).isdigit()]
        return f"#box(image({', '.join(args)}))"

    def _inline_el(self, node):
        kind = node['type']
        if kind == 'text': return _esc(node['text'])
        if kind == 'link': return self._link(node)
        if kind == 'reference': return self._inline(self._reference_parts(node))
        if kind == 'reference_field': return self._reference_field(node)
        if kind == 'math_inline': return self._math(node, False)
        if kind == 'code': return f"#raw({_str(node['text'])})"
        if kind == 'soft_break': return '\n'
        if kind == 'hard_break': return '\\ '
        if kind == 'footnote_ref': return self._footnote(node['label'])
        if kind == 'image': return self._image(node)
        if kind == 'operation': return self._template(node) or ''
        if kind == 'raw_inline': return node['text'] if node['format'] == 'typst' else ''
        if kind in _INLINE: return f"#{_INLINE[kind]}[{self._inline(node['children'])}]"
        if kind == 'span': return self._span(node)
        if kind == 'element_inline':
            if node['tag'] == 'br': return '\\ '
            if node['tag'] != 'input': return self._inline(node['children'])
            if node['attrs'].get('type') == 'checkbox': return '☒' if 'checked' in node['attrs'] else '☐'
        return ''

    def _math(self, node, block):
        self.has_math = True
        tex = node['tex']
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

    def _reference_field(self, part):
        target, variant, prefix = part['target'], part['variant'], part['prefix']
        if variant != 'page' and (variant == 'text' or part['kind'] in ('text', 'paragraph')):
            return _esc(prefix) + f"#link(<{target}>)[{_esc(part['text'])}]"
        if variant != 'page' and part['kind'] == 'heading':
            leaf = ', leaf: true' if variant == 'leaf' else ''
            return f'#mdhtml-heading-ref(<{target}>, {_str(prefix)}{leaf})'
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
    return Typst("\n".join(parts) + ("\n\n" if parts else "") + body + "\n", ex.warnings)._write(dest)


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


class Typst(_Export):
    "Exported Typst markup (`str` subclass) carrying the export's `.warnings` list."
