r"""Parse, fill, and instantiate Mustache-style Markdown and notebook templates.

Template evaluation follows Mustache data dispatch spelled by `TemplateDelimiter` sigils (the value's type selects conditional, iteration, or scoping; declarative tokens never execute). A range is legal when its open and close markers are siblings in the parsed MDHTML DOM, and substituted values re-render recursively up to a depth cap.

```{python}
src = "Hello {{name}}:\n\n{{#items}}\n- {{.}}\n{{/items}}\n"
assert len(tokens(src)) == 4
assert fill_md(src, {"name": "Ada", "items": ["parse", "export"]}) == "Hello Ada:\n\n- parse\n- export\n"
```

`tokens` inventories every template token in document order; `fill_md` is a pure text-to-text renderer; `instantiate` loads frontmatter `formdata:` (preserving scalars as `str` except booleans) and executes `{python}` blocks in a shared `execnb` shell (`mdhtml[fill]`); `instantiate_nb` runs participating `#| eval: true` code cells of a notebook or dialog `.ipynb`. Scanning and previewing untrusted templates is safe, whereas `instantiate` and `instantiate_nb` execute participating code. Strict mode (`strict=True`) raises `ValueError` on missing/unused fields or ill-formed ranges; executing `{python}` blocks without `execnb` raises `ImportError`.
"""
# - order: 5
# - title: Templates and filling
import yaml, sys
from bisect import bisect_right
from dataclasses import astuple, is_dataclass
from pathlib import Path

from fastcore.pyparse import PySource
from fastcore.tools import replace_spans
from fastcore.script import call_parse
from fastcore.xtras import strloader
from fastcore.nbio import nb_frontmatter, cell_frontmatter, deep_merge
from aihist.hist import dlg2md
from aidialog.dialog import BaseDialog
from aidialog.ipynb import read_ipynb
from fast5ever import parse_fragment
from ._native import blocks as _blocks, inlines as _inlines, parse_md as _parse_md, split_frontmatter
from .md import Md
from .parse import _source_offsets
from ._cli import read_src

__all__ = ["tokens", "fill_md", "instantiate", "instantiate_nb", "frontmatter_data"]

_MAX_DEPTH = 10
_MISSING = object()


def _tmpl_args(templates):
    if templates is None:
        from .mustache import MUSTACHE
        templates = MUSTACHE
    return [astuple(t) if is_dataclass(t) else tuple(t) for t in templates]


def _normalize(src): return src.replace("\r\n", "\n").replace("\r", "\n")


def _extent(src, starts, t):
    "The token's span grown to its whole line (newline included) when it stands alone on it."
    a,b = t["start"], t["end"]
    if t["block"]: return a,b
    left,right = starts[bisect_right(starts, a)-1], starts[bisect_right(starts, b-1)]
    if src[left:a].strip() or src[b:right].strip(): return a,b
    return left,right


def _groups(norm, tmpls, n):
    "Parent ids for the document's token carrier elements, in document order, or None when the count disagrees."
    html = _parse_md(norm, templates=tmpls).mdhtml()
    els = []
    def walk(node, pid):
        for i, c in enumerate(node.children):
            if getattr(c, "name", "#text") == "#text": continue
            if c.name == "template" and "data-op" in c.attrs: els.append(pid)
            walk(c, (*pid, i))
    walk(parse_fragment(html), ())
    return els if len(els) == n else None


def tokens(
    src: str,  # Markdown source (spans index its newline-normalized text)
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
) -> list:
    "Every template token in `src`, in document order: one dict per token with `start`/`end` character span, `line` (1-based), `syntax`, `source`, `body`, `kind`, `name`, `inverted`, `block` form, `extent` (the span grown to the whole line for a standalone marker line), and `group` (an id shared by tokens whose carrier elements are DOM siblings, `None` when placement is unknown). The shared inventory behind fill, previews, and docx field binding: tokens map 1:1 in document order to the rendered fragment's carrier elements."
    return _tokens(_normalize(src), _tmpl_args(templates))


def _tokens(norm, tmpls):
    starts = PySource(norm).offsets
    blks = [dict(t, start=starts[t["start"]], end=starts[t["end"]], block=True)
        for t in _blocks(norm, templates=tmpls) if t["type"] == "template_token"]
    inlines = _source_offsets(norm, _inlines, templates=tmpls)
    inl = [dict(t, block=False) for t in inlines if t["type"] == "template_token"
           and not any(b["start"] <= t["start"] and t["end"] <= b["end"] for b in blks)]
    toks = sorted(blks + inl, key=lambda t: t["start"])
    groups = _groups(norm, tmpls, len(toks)) if toks else []
    for i,t in enumerate(toks):
        t.setdefault("source", norm[t["start"]:t["end"]])
        t["extent"] = _extent(norm, starts, t)
        t["line"] = bisect_right(starts, t["start"])
        t["group"] = None if groups is None else groups[i]
    return toks


def _pair(toks, ctx):
    "Pair markers by name (innermost-first); orphans and tree-crossing pairs become inert, with a note each."
    stack, pairs = [], {}
    for i, t in enumerate(toks):
        if t["kind"] == "open":
            stack.append(i)
            continue
        if t["kind"] != "close": continue
        j = next((k for k in range(len(stack) - 1, -1, -1) if toks[stack[k]]["name"] == t["name"]), None)
        if j is None:
            ctx.note(f"unpaired close marker {t['source'].strip()!r} at line {t['line']}")
            continue
        for k in stack[j + 1:]:
            ctx.note(f"unclosed section {toks[k]['name']!r} at line {toks[k]['line']}")
        oi = stack[j]
        del stack[j:]
        if toks[oi]["group"] is not None and t["group"] is not None and toks[oi]["group"] != t["group"]:
            ctx.note(f"tree-crossing range {toks[oi]['name']!r} at line {toks[oi]['line']}: markers are not siblings")
        else: pairs[oi] = i
    for k in stack:
        ctx.note(f"unclosed section {toks[k]['name']!r} at line {toks[k]['line']}")
    return pairs


def _consume_blanks(norm, start, end):
    "After dropping a span that begins at a paragraph boundary, blank lines that followed it go too."
    if start == 0 or norm[max(0, start - 2):start] == "\n\n":
        while norm[end:end + 1] == "\n": end += 1
    return end


class _Fill:
    def __init__(self, data, strict, filled, templates):
        self.data, self.strict, self.filled = data, strict, filled
        self.tmpls = _tmpl_args(templates)
        self.opens = tuple(t[1] for t in self.tmpls)
        self.notes,self.missing,self.used = {}, {}, set()

    def resolve(self, path, frames):
        if path == ".": return frames[-1] if frames else _MISSING
        first,*rest = path.split(".")
        for frame in (*reversed(frames), self.data):
            if not isinstance(frame, dict) or first not in frame: continue
            if frame is self.data: self.used.add(first)
            value = frame[first]
            for name in rest:
                if not isinstance(value, dict) or name not in value: return _MISSING
                value = value[name]
            return _MISSING if value is None else value
        return _MISSING

    def note(self, msg): self.notes[msg] = None

    def subst(self, name, value, frames, depth):
        text = self.filled(name, value) if self.filled else str(value)
        if not any(o in text for o in self.opens): return text
        if depth + 1 >= _MAX_DEPTH: raise ValueError(f"substitution depth cap hit at field {name!r}: possible loop in values")
        return self.render(text, frames, depth+1)

    def render(self, norm, frames=(), depth=0):
        toks = _tokens(norm, self.tmpls)
        if not toks: return norm
        pairs = _pair(toks, self)

        def section(i, stop, frames):
            cur = toks[i-1]["extent"][1] if i else 0
            end = toks[stop]["extent"][0] if stop<len(toks) else len(norm)
            out = []
            while i < stop:
                t = toks[i]
                kind, name = t["kind"], t["name"]
                close = pairs.get(i)
                i += 1
                if kind == "unknown": self.note(f"unknown template token {t['source'].strip()!r} at line {t['line']}")
                if kind != "var" and close is None: continue
                value = self.resolve(name, frames)
                if value is _MISSING:
                    if name=="." and kind=="var": self.note("{{.}} outside any section names no frame")
                    else: self.missing[name] = None
                    continue
                if kind == "var":
                    out.append(norm[cur:t["start"]])
                    out.append(self.subst(name, value, frames, depth))
                    if t["block"]: out.append("\n")
                    cur = t["end"]
                    continue

                start = t["extent"][0]
                out.append(norm[cur:start])
                cur = toks[close]["extent"][1]
                if bool(value) == t["inverted"]: cur = _consume_blanks(norm, start, cur)
                elif t["inverted"]: out.append(section(i, close, frames))
                else:
                    for item in value if isinstance(value, list) else [value]:
                        out.append(section(i, close, (*frames, item)))
                i = close+1
            out.append(norm[cur:end])
            return "".join(out)

        return section(0, len(toks), frames)

    def weave(self, norm):
        "Execute `{python}` blocks once each, in document order, in one shared `execnb` shell, and splice each block's rendered output: what a notebook's output area shows (`CaptureShell.run_text`). Blocks may read and mutate `__data__` (the live values dict); rebinding it is ignored."
        spans = [b for b in _blocks(norm, templates=self.tmpls) if b["type"]=="code_block" and b.get("info")=="{python}"]
        if not spans: return norm
        starts = PySource(norm).offsets
        with _capture_shell() as shell:
            shell.user_ns["__data__"] = self.data
            def edit(b):
                val = shell.run_text(b["text"])
                if shell.exc is not None: raise shell.exc
                s,e = starts[b["start"]],starts[b["end"]]
                if not val: return (s,_consume_blanks(norm, s, e)), ""
                return (s,e), val if val.endswith("\n") else val + "\n"
            return replace_spans(norm, map(edit, spans))

    def fill(self, src, dest=None):
        text = self.render(_normalize(src))
        warnings = list(self.notes)
        if self.missing: warnings.append("fields not in values: " + ", ".join(self.missing))
        if unused := [k for k in self.data if k not in self.used]: warnings.append("values not in document: " + ", ".join(unused))
        if warnings and self.strict: raise ValueError("; ".join(warnings))
        return Md(text, warnings)._write(dest)


def fill_md(
    src: str,  # Markdown template source
    data: dict,  # Field values; mappings and lists drive shape, scalars substitute
    strict: bool = True,  # Raise on missing/unused fields and ill-formed ranges (else defer and warn)?
    filled=None,  # Decoration callback `(name, value) -> str`, default `str(value)`
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
) -> Md:
    "Render template tokens in `src` from `data`: the pure engine, no execution, no gathering, no files."
    return _Fill(data, strict, filled, templates).fill(src)


def _frontmatter(src):
    payload, body = split_frontmatter(src)
    return (yaml.load(payload, Loader=strloader()) or {}) if payload else {}, body


def frontmatter_data(src: str) -> dict:
    "Extract the `formdata:` mapping from a leading YAML frontmatter block (scalars kept as `str` except `bool`; returns `{}` when absent)."
    return _formdata(_frontmatter(src)[0])


def _formdata(meta):
    fd = meta.get("formdata")
    return fd if isinstance(fd, dict) else {}


def _capture_shell():
    "A `CaptureShell`, imported lazily: a bare install carries no execnb or IPython (the `fill` extra provides them)."
    try: from execnb.shell import CaptureShell
    except ImportError as e: raise ImportError("executing code needs execnb: pip install 'mdhtml[fill]'") from e
    return CaptureShell()


def instantiate(
    src: str,  # Markdown template source, frontmatter and `{python}` blocks included
    data: dict | None = None,  # Per-matter values, merged over frontmatter `formdata:`
    strict: bool = True,  # Raise on missing/unused fields and ill-formed ranges (else defer and warn)?
    dest=None,  # Optional path to also write the result to
    filled=None,  # Decoration callback `(name, value) -> str`, default `str(value)`
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
) -> Md:
    "Instantiate a template: gather data, execute `{python}` blocks (the one execution point), weave their outputs, render, optionally write `dest`."
    meta, body = _frontmatter(src)
    merged = deep_merge(_formdata(meta), data or {})
    ctx = _Fill(merged, strict, filled, templates)
    return ctx.fill(ctx.weave(body.lstrip("\n")), dest)


def instantiate_nb(
    fname,  # Notebook/dialog `.ipynb` path or `Dialog`: its code cells are the template's executable blocks
    data: dict | None = None,  # Per-matter values, merged over frontmatter `formdata:`
    strict: bool = True,  # Raise on missing/unused fields and ill-formed ranges (else defer and warn)?
    dest=None,  # Optional path to also write the result to
    filled=None,  # Decoration callback `(name, value) -> str`, default `str(value)`
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
) -> Md:
    "Instantiate a dialog: run its participating code cells (the `eval` cascade, opt-in by default), weave their outputs, fill tokens"
    d = fname if isinstance(fname, BaseDialog) else read_ipynb(fname)
    merged = deep_merge(_formdata(nb_frontmatter(d, strvals=True)), data or {})
    with _capture_shell() as shell:
        shell.user_ns["__data__"] = merged
        ran = d.execute(default_eval=False, shell=shell)
        if shell.exc is not None:
            shell.exc.add_note(f"in message {next(m.id for m in ran if m.has_error)}")
            raise shell.exc
    ranids = {m.id for m in ran}
    for m in d.messages:  # a cell that didn't participate contributes nothing: not even stored outputs
        if m.cell_type == "code" and m.id not in ranids: m.output = []
    firsts = [next((m for m in d.messages if m.cell_type == ct), None) for ct in ("raw", "markdown")]
    fm_ids = {m.id for m in firsts if m is not None and cell_frontmatter(m.content)}
    body = [m for m in d.messages if m.id not in fm_ids]
    return _Fill(merged, strict, filled, templates).fill(dlg2md(body, exportfilter=True, weave=True), dest)


@call_parse(pos=["file"])
def main(
    file: str = None,  # Markdown template, or dialog/notebook `.ipynb`, to read (default: stdin)
    data: str = None,  # YAML file of per-matter values (scalars stay strings, bools excepted)
    out: str = None,  # Write the filled document here (default: stdout)
    lenient: bool = False,  # Defer unresolved tokens and warn, instead of raising
):
    "Instantiate a Markdown template (or dialog notebook): execute its `{python}` blocks (or code cells) and fill its tokens"
    values = yaml.load(open(data, encoding="utf-8"), Loader=strloader()) if data else {}
    if file and file.endswith(".ipynb"): res = instantiate_nb(file, values, strict=not lenient, dest=out)
    else: res = instantiate(read_src(file), values, strict=not lenient, dest=out)
    for w in res.warnings: print(w, file=sys.stderr)
    if out is None: sys.stdout.write(res)
