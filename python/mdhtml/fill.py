r"""Parse, fill, and instantiate Mustache-style Markdown and notebook templates.

A list repeats a section, a dictionary supplies its field values and a false value hides it. The markers must belong to the same Markdown source scope. A value can contain more template tokens. Recursive substitution stops at the depth limit.

```{python}
src = "Hello {{name}}:\n\n{{#items}}\n- {{.}}\n{{/items}}\n"
assert len(tokens(src)) == 4
assert fill_md(src, {"name": "Ada", "items": ["parse", "export"]}) == "Hello Ada:\n\n- parse\n- export\n"
```

`tokens`, `fill_md` and `preview_md` read Markdown without executing code. `instantiate` reads frontmatter `formdata:` and runs `{python}` blocks in a shared `execnb` shell. `instantiate_nb` runs the participating code cells of a notebook or dialog. Only instantiate templates you trust. Executing code requires `mdhtml[fill]`.

YAML scalars other than booleans stay strings. In `fill_md` and the two instantiation functions, missing or unused fields and malformed sections raise `ValueError`. With `strict=False`, the result lists these problems in `.warnings`.
"""
# - order: 5
# - title: Templates and filling
import yaml, sys
from copy import copy

from fastcore.pyparse import PySource
from fastcore.tools import replace_spans
from fastcore.script import call_parse
from fastcore.xtras import strloader
from fastcore.nbio import nb_frontmatter, cell_frontmatter, deep_merge
from aihist.hist import dlg2md
from aidialog.dialog import BaseDialog, Dialog
from aidialog.ipynb import read_ipynb
from .mustache import MUSTACHE
from ._native import blocks as _blocks, can_mark_inline, fill_md as _fill_md, template_tokens as _template_tokens, split_frontmatter
from .export import Html
from .md import Md
from .parse import MathMode
from ._cli import read_src

__all__ = ["tokens", "can_mark_inline", "fill_md", "preview_md", "instantiate", "instantiate_nb", "frontmatter_data"]


def _args(templates): return MUSTACHE if templates is None else list(templates)


def tokens(
    src: str,  # Markdown source (spans index its newline-normalized text)
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
    *, math: MathMode = "brackets",  # Use the same math delimiters as the renderer
) -> list:
    """Return one dict per template token in document order, with `syntax`, `source`, `body`, `kind`, `name`, `inverted` and `block`.

    `start` and `end` are character offsets into the newline-normalized source. `line` starts at 1. A standalone marker's `extent` covers the whole line, including its newline. For an embedded marker, `extent` is `(start, end)`. The `form` is `inline`, `block` or `row`.

    Section markers must have the same `group`, an identifier for their Markdown source scope within this call. Each raw HTML block is one scope.
    """
    return _template_tokens(src.replace("\r\n", "\n").replace("\r", "\n"), math=math, templates=_args(templates))


def _weave(norm, data, args, math):
    "Execute `{python}` blocks once each, in document order, in one shared `execnb` shell, and splice each block's rendered output: what a notebook's output area shows (`CaptureShell.run_text`). Blocks may read and mutate `__data__` (the live values dict); rebinding it is ignored."
    spans = [b for b in _blocks(norm, math=math, templates=args) if b["type"]=="code_block" and b.get("info")=="{python}"]
    if not spans: return norm
    starts = PySource(norm).offsets
    with _capture_shell() as shell:
        shell.user_ns["__data__"] = data
        def edit(b):
            val = shell.run_text(b["text"])
            if shell.exc is not None: raise shell.exc
            if val and not val.endswith("\n"): val += "\n"
            return (starts[b["start"]], starts[b["end"]]), val
        return replace_spans(norm, map(edit, spans))


def fill_md(
    src: str,  # Markdown template source
    data: dict,  # Field values; mappings and lists drive shape, scalars substitute
    strict: bool = True,  # Raise on missing/unused fields and ill-formed ranges (else defer and warn)?
    filled=None,  # Format each value: callback `(name, value) -> str`, default `str(value)`
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
    *, math: MathMode = "brackets",  # Use the same math delimiters as the renderer
) -> Md:
    "Fill fields without executing code or changing the line endings of the source or values."
    text, warnings, used = _fill_md(src, data, math, _args(templates), filled, preview=False)
    if unused := [k for k in data if k not in used]: warnings.append("values not in document: " + ", ".join(unused))
    if warnings and strict: raise ValueError("; ".join(warnings))
    return Md(text, warnings)


def preview_md(
    src: str,  # Markdown template source
    data: dict,  # Field values for this note
    filled=None,  # Format each value: callback `(name, value) -> str`, default `str(value)`
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
    *, math: MathMode = "brackets",  # Math delimiters for filling and rendering
) -> Html:
    """Render a template to MDHTML with field names on nearby `span[data-field]` elements.

    Unresolved fields stay as `template` elements. The result's `.warnings` includes template and Markdown diagnostics, not unused keys.
    """
    html, warnings, _ = _fill_md(src, data, math, _args(templates), filled, preview=True)
    return Html(html, warnings)


def _frontmatter(src):
    payload, body = split_frontmatter(src)
    if not payload: return {}, body
    return yaml.load(payload, Loader=strloader()) or {}, body.lstrip("\n")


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
    filled=None,  # Format each value: callback `(name, value) -> str`, default `str(value)`
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
    *, math: MathMode = "brackets",  # Use the same math delimiters as the renderer
) -> Md:
    "Instantiate a template: gather data, execute `{python}` blocks (the one execution point), weave their outputs, render, optionally write `dest`."
    meta, body = _frontmatter(src)
    merged = deep_merge(_formdata(meta), data or {})
    args = _args(templates)
    woven = _weave(body, merged, args, math)
    return fill_md(woven, merged, strict, filled, args, math=math)._write(dest)


def instantiate_nb(
    fname,  # Notebook/dialog `.ipynb` path or `Dialog`: its code cells are the template's executable blocks
    data: dict | None = None,  # Per-matter values, merged over frontmatter `formdata:`
    strict: bool = True,  # Raise on missing/unused fields and ill-formed ranges (else defer and warn)?
    dest=None,  # Optional path to also write the result to
    filled=None,  # Format each value: callback `(name, value) -> str`, default `str(value)`
    templates=None,  # `TemplateDelimiter`s, default `mdhtml.mustache.MUSTACHE`
    *, math: MathMode = "brackets",  # Use the same math delimiters as the renderer
) -> Md:
    "Run participating code cells (`eval` defaults to false) and fill the resulting Markdown without changing saved outputs in the source dialog."
    d = Dialog([copy(m) for m in fname], fname.name, fname.meta) if isinstance(fname, BaseDialog) else read_ipynb(fname)
    for m in d.messages:
        if m.cell_type == "code": m.output = []  # Includes saved prompt replies. Only new outputs enter the document.
    merged = deep_merge(_formdata(nb_frontmatter(d, strvals=True)), data or {})
    with _capture_shell() as shell:
        shell.user_ns["__data__"] = merged
        ran = d.execute(default_eval=False, shell=shell)
        if shell.exc is not None:
            shell.exc.add_note(f"in message {next(m.id for m in ran if m.has_error)}")
            raise shell.exc
    firsts = [next((m for m in d.messages if m.cell_type == ct), None) for ct in ("raw", "markdown")]
    fm_ids = {m.id for m in firsts if m is not None and cell_frontmatter(m.content)}
    body = [m for m in d.messages if m.id not in fm_ids]
    return fill_md(dlg2md(body, exportfilter=True, weave=True), merged, strict, filled, templates, math=math)._write(dest)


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
