"""Browser Markdown and notebook viewer CLI (`viewmd`) adding a theme picker, sticky table of contents, copy buttons, and collapsible sections.
"""
# - order: 9
# - title: Browser viewer CLI (viewmd)
import json, os
from html import escape
from pathlib import Path
from typing import Annotated

from fastcore.meta import delegates
from fastcore.script import call_parse

from aihist.hist import dlg2md
from aidialog.ipynb import read_ipynb
from fastcore.nbio import nb_frontmatter

from . import dashes, parse_md
from .mustache import MUSTACHE, mustache_pill
from .fill import instantiate, instantiate_nb
from ._cli import parse_args, read_src
from .md2html import ANSWERUI_CSS, _browse, _render, HlMode, NumMode, RefsMode, _theme_css, code_wrap, page

__all__ = ["main"]

THEMES = [("VS Code", "vscode_light", "vscode_dark"), ("Xcode", "xcode_light", "xcode_dark"), ("One", "onelight", "onedark"), ("Rose Pine", "rosepine_dawn", "rosepine_moon")]

_ASSETS = Path(__file__).parent
VIEW_CSS = (_ASSETS/"view.css").read_text()
VIEW_JS = (_ASSETS/"view.js").read_text()
CONTROLS = (_ASSETS/"controls.html").read_text()


def _assets(hl):
    "The viewer's stylesheet, controls, and script, as one blob appended to the page body"
    css = "".join(_theme_css(t, hl, f'[data-hl="{t}"]') for _, lt, dk in THEMES for t in (lt, dk))
    opts = "".join(f'<option value="{lbl}">{lbl}</option>' for lbl, _, _ in THEMES)
    return (f"<style>{VIEW_CSS}{css}</style>{CONTROLS.replace('__OPTS__', opts)}"
        f"<script>{VIEW_JS.replace('__THEMES__', json.dumps(THEMES))}</script>")


def _head_section(path):
    "A file's contents as a head section: .css in `<style>`, .js in `<script>`, anything else verbatim HTML"
    p, t = Path(path), Path(path).read_text()
    if p.suffix == ".css": return f"<style>{t}</style>"
    if p.suffix == ".js": return f"<script>{t}</script>"
    return t


def _cite_text(args, label, path):
    text = label or (Path(path).name if path else "file")
    if start := args.get("line_range_start") or args.get("line"):
        end = args.get("line_range_end", "")
        text += f":{start}-{end}" if end and end != start else f":{start}"
    elif lines := args.get("lines"): text += f":{lines}"
    sheet, rng, pg = args.get("sheet", ""), args.get("range", ""), args.get("page", "")
    loc = [x for x in (f"{sheet}!{rng}" if sheet and rng else sheet or rng, f"p. {pg}" if pg else "") if x]
    return f"{text} ({', '.join(loc)})" if loc else text


def _codex_directive(node, base):
    if node["syntax"] != "directive" or node["name"] not in ("codex-file-citation", "codex-followup"): return None
    args = {a["name"]: a["text"] for a in node["args"] if a["name"]}
    label = node["args"][node["content"]]["text"] if node["content"] is not None else ""
    in_link = node.get("in_link", False)
    if node["name"] == "codex-file-citation":
        path = args.get("path", "").strip()
        text = _cite_text(args, label, path)
        resolved = Path(os.path.abspath(base / Path(path).expanduser())) if path else None
        meta = ", ".join(args[k] for k in ("artifact_kind", "purpose") if args.get(k))
        tip = f"{resolved} ({meta})" if resolved and meta else str(resolved or meta)
        tattr = f' title="{escape(tip, quote=True)}"' if tip else ""
        if resolved and not in_link:
            href, copy = escape(resolved.as_uri(), quote=True), escape(str(resolved), quote=True)
            btn = f'<button class="vm-cite-copy" type="button" data-copy="{copy}" title="Copy path" aria-label="Copy path">&#x29c9;</button>'
            out = f'<span class="vm-cite"><a href="{href}" target="_blank"{tattr}>{escape(text)}</a>{btn}</span>'
        else: out = f'<span class="vm-cite"{tattr}>{escape(text)}</span>'
    else:
        prompt = args.get("prompt", "")
        text = label or prompt or "Follow up"
        if prompt and not in_link:
            p = escape(prompt, quote=True)
            out = f'<button class="vm-followup" type="button" data-copy="{p}" title="{p}">{escape(text)}</button>'
        else: out = f'<span class="vm-followup">{escape(text)}</span>'
    return f"<p>{out}</p>\n" if node["form"] == "block" else out


@call_parse(pos=['file'])
@delegates(parse_args)
def main(
    file: str = None,  # Markdown file (or .ipynb notebook) to view (default: stdin)
    refs: RefsMode = RefsMode.lenient,  # References: target ids ('ids'), numbered ('resolve'), or numbered with ids as fallback ('lenient')
    number_headings: NumMode = None,  # Heading numbering scheme (default: the frontmatter's `number_headings:`, else automatic)
    cite_style: str = None,  # Citation style: author-year or numeric; None uses metadata
    hl: HlMode = HlMode.spans,  # Code highlighting: classed spans, the Highlight API, or off
    auto_ids: bool = True,  # Derive ids for headings
    implicit_figures: bool = True,  # Promote image-only paragraphs to figures
    frontmatter: bool = True,  # Strip leading `key: value` frontmatter into the page title and a metadata table
    fill: bool = False,  # Instantiate the template from formdata, executing its participating code
    head: Annotated[str, "File inlined into the page head: .css as <style>, .js as <script>, else raw HTML; repeatable", dict(action="append")] = None,
    **kwargs):
    "Render Markdown (or a Jupyter notebook) to a page with the viewer UI, and open it in a browser"
    math = kwargs.get('math', 'brackets')
    if file and file.endswith(".ipynb"):
        nb = read_ipynb(file)
        text = instantiate_nb(nb, strict=False, math=math) if fill else dlg2md(nb)
        meta = nb_frontmatter(nb, strvals=True)
        if number_headings is None: number_headings = meta.get("number_headings")
        if cite_style is None: cite_style = meta.get("cite_style")
    else:
        text = read_src(file)
        if fill: text = instantiate(text, strict=False, math=math)
    base = Path(os.path.abspath(file)).parent if file and file != "-" else Path.cwd()
    doc = parse_md(text, implicit_figures=implicit_figures, frontmatter=frontmatter, templates=MUSTACHE, **kwargs).map_text(dashes)
    title,html = _render(file, doc, hl, inline=True, warnings=getattr(text, 'warnings', ()), code_wrap=code_wrap,
        callbacks={'operation': lambda n, h: mustache_pill(n, h) or _codex_directive(n, base)},
        auto_ids=auto_ids, refs=refs, number_headings=number_headings, toc=True, cite_style=cite_style)
    res = page(html + _assets(hl), hl=hl, title=title, preview=refs != RefsMode.resolve,
        head=[f'<link rel="stylesheet" href="{ANSWERUI_CSS}">', *(_head_section(f) for f in head or ())])
    _browse(title, res)
