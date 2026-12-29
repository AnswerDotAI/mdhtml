"""Command-line interface (`md2html`) and HTML5 page wrapper for rendering Markdown to standalone HTML pages.
"""
# - order: 8
# - title: HTML page CLI (md2html)
import sys, webbrowser
from html import escape
from pathlib import Path

from fastcore.basics import str_enum
from fastcore.meta import delegates
from fastcore.script import call_parse
from fastcore.xtras import to_data_url

from . import dialect_css, math_js, meta_table, mdhtml2dom, mdhtml2html, parse_md
from .export import _fastpylight, image_source
from .mustache import MUSTACHE, mustache_pill
from ._cli import parse_args, read_src

__all__ = ["ANSWERUI_CSS", "code_wrap", "page", "main"]

RefsMode = str_enum('RefsMode', 'ids', 'lenient', 'resolve')
HlMode = str_enum('HlMode', 'spans', 'api', 'off')
NumMode = str_enum('NumMode', 'legal', 'decimal', 'false')
KATEX = "https://cdn.jsdelivr.net/npm/katex@0.16.22/dist"
MERMAID = "https://cdn.jsdelivr.net/npm/mermaid@11/dist/mermaid.esm.min.mjs"
ANSWERUI_CSS = "https://cdn.jsdelivr.net/npm/@answerdotai/answerui@0/answerui/assets/styles.css"
CACHE = Path.home() / ".cache" / "md2html"

PAGE_CSS = (Path(__file__).parent/"page.css").read_text(encoding="utf-8")

def _browse(title, html):
    CACHE.mkdir(parents=True, exist_ok=True)
    dest = CACHE / Path(f"{title}.html").name
    dest.write_text(html, encoding="utf-8")
    webbrowser.open(dest.as_uri())


def _imgs(el):
    for c in el.element_children:
        if c.name == "img": yield c
        yield from _imgs(c)


@delegates(mdhtml2html)
def _render(file, src, hl, *, inline, stream=None, warnings=(), **kwargs):
    "Render the body with metadata. Embed local images when the page will open from the cache."
    html = mdhtml2html(src, hl=None if hl == HlMode.off else hl, **kwargs)
    for w in (*warnings, *html.warnings): print(w, file=stream)
    meta = src.meta
    title = meta.get("title") or (Path(file).stem if file else "mdhtml")
    if meta: html = meta_table(meta) + html
    if not inline: return title,html
    base = Path(file).resolve().parent if file else Path.cwd()
    frag = mdhtml2dom(html)
    for img in _imgs(frag):
        path,_ = image_source(img.attrs.get("src", ""))
        if not path or not (p := base/path).is_file(): continue
        try: img.attrs["src"] = to_data_url(p)
        except ValueError: img.attrs["src"] = to_data_url(p, "application/octet-stream")
    return title,frag.to_html()


def _code_wrap(html, lang, text):
    "`code_wrap` hook: emit mermaid fences as the bare carrier mermaid.js renders in place"
    if lang == "mermaid": return f'<pre class="mermaid">{escape(text)}</pre>'


def code_wrap(
    html:str,  # Highlighted block
    lang:str,  # Language, or None for a bare fence
    text:str,  # Source, unescaped
):
    "Wrap a code block with a copy button or render Mermaid in place."
    if diagram := _code_wrap(html, lang, text): return diagram
    attr = f' data-lang="{escape(lang)}"' if lang else ""
    return f'<div class="vm-code"{attr}>{html}<button class="vm-copy" type="button">Copy</button></div>'


def _theme_css(theme, hl, scope):
    if hl in (None, HlMode.off) or not (fp:=_fastpylight()): return ""
    css = fp.theme_css(theme, 'pre code')
    if hl == HlMode.api: css += fp.theme_css(theme)
    return f"{scope} {{\n{css}}}\n"


def page(
    body: str,                        # Exported HTML body fragment (e.g. from `mdhtml2html`)
    title: str = "mdhtml",            # HTML `<title>` text
    theme: str = "vscode_light",      # Light-mode `fastpylight` theme name
    dark_theme: str = "vscode_dark",  # Dark-mode `fastpylight` theme name
    preview: bool = False,            # Include preview dialect CSS rules?
    math: bool = True,                # Load KaTeX CSS/JS and `math_js()` for math rendering?
    head: tuple[str, ...] = (),       # Extra verbatim `<style>`, `<script>`, or `<link>` strings for `<head>`
    hl: HlMode = HlMode.spans,        # Same highlighting mode as the body, or off to omit theme assets
) -> str:                             # Complete standalone HTML5 document
    "Wrap an exported HTML `body` fragment in a standalone HTML5 page with dialect CSS, syntax theme CSS, and optional KaTeX and Mermaid scripts."
    css = dialect_css(preview=preview) + "".join(_theme_css(t, hl, f"@media (prefers-color-scheme: {m})")
        for m,t in (("light", theme), ("dark", dark_theme)))
    component = f'<script type="module">{fp.component_js()}</script>' if hl == HlMode.api and (fp:=_fastpylight()) else ""
    katex = (f'<link rel="stylesheet" href="{KATEX}/katex.min.css">\n'
        f'<script type="module">import katex from "{KATEX}/katex.mjs";\n{math_js()}</script>') if math else ""
    mermaid = (f'<script type="module">import mermaid from "{MERMAID}";\n'
        "mermaid.initialize({startOnLoad: true, theme: matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'default'});"
        "</script>") if 'class="mermaid"' in body else ""
    return f"""<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{escape(title)}</title>
<style>
{css}</style>
{component}{katex}{mermaid}{''.join(head)}
</head>
<body>
{body}
</body>
</html>
"""


@call_parse(pos=['file'])
@delegates(parse_args)
def main(
    file: str = None,  # Markdown file to read (default: stdin)
    out: str = None,  # Where to write: a path, `-` for stdout; omitted opens a browser, or writes to stdout when piped
    fragment: bool = False,  # Emit the body fragment alone, with no page shell
    refs: RefsMode = RefsMode.ids,  # Bake references as target ids, with numbering ('resolve'), or numbering that degrades to ids ('lenient')
    number_headings: NumMode = None,  # Heading numbering scheme (default: the frontmatter's `number_headings:`, else automatic)
    cite_style: str = None,  # Citation style: author-year or numeric; None uses metadata
    toc: bool = False,  # Prepend a table of contents
    hl: HlMode = HlMode.spans,  # Code highlighting: classed spans, the Highlight API, or off
    theme: str = "vscode_light",  # Code colors in light mode: any name from `fastpylight.themes()`
    dark_theme: str = "vscode_dark",  # Code colors in dark mode
    templates: bool = True,  # Show mustache `{{tokens}}` as styled pills
    auto_ids: bool = True,  # Derive ids for headings
    gh_ids: bool = False,  # Derive heading ids by GitHub's rules, matching anchors on a GitHub-rendered page
    implicit_figures: bool = True,  # Promote image-only paragraphs to figures
    frontmatter: bool = False,  # Recognize leading `key: value` frontmatter: strip it, title the page, prepend a metadata table
    **kwargs
):
    "Read Markdown and write a finished HTML page"
    doc = parse_md(read_src(file), implicit_figures=implicit_figures, frontmatter=frontmatter,
        templates=MUSTACHE if templates else None, **kwargs)
    browse = out is None and sys.stdout.isatty()
    title,html = _render(file, doc, hl, inline=browse and not fragment, stream=sys.stderr, code_wrap=_code_wrap,
        callbacks={'operation': mustache_pill} if templates else None,
        auto_ids=auto_ids, gh_ids=gh_ids, refs=refs, number_headings=number_headings, toc=toc, cite_style=cite_style)
    res = html if fragment else page(html, hl=hl, title=title, theme=theme, dark_theme=dark_theme, preview=refs != RefsMode.resolve,
        head=(f"<style>{PAGE_CSS}</style>",))
    if not browse:
        if out in (None, "-"): sys.stdout.write(res)
        else: Path(out).write_text(res, encoding="utf-8")
        return
    _browse(title, res)
