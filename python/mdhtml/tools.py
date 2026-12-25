"Repo tooling: generating the documentation artifacts checked in to the mdhtml repo."
from pathlib import Path

from . import rewrite, md2mdhtml, fill_md, frontmatter_data

ROOT = Path(__file__).resolve().parents[2]
SAMPLE_MD = ROOT / "examples" / "sample.md"
SAMPLE_RENDER = ROOT / "examples" / "sample-render.md"
SAMPLE_CLEAN = ROOT / "examples" / "sample-clean.md"
SAMPLE_HTML = ROOT / "docs" / "sample.html"


def _expand(src, keep_fence):
    "Expand Markdown example fences, keeping their source when requested, and fill live templates from frontmatter"
    def expand(block):
        if block["depth"] or block.get("lang") != "markdown": return
        return (block["source"] + "\n" if keep_fence else "") + block["text"]
    return fill_md(rewrite(src, {"code_block":expand}), frontmatter_data(src))


def _sample_src():
    if not SAMPLE_MD.is_file(): raise FileNotFoundError(f"{SAMPLE_MD} is missing: the feature sample ships in the mdhtml source tree, not the wheel")
    return SAMPLE_MD.read_text(encoding="utf-8")


def sample_md():
    "The feature sample as a tour: each Markdown source fence followed by its filled body"
    return _expand(_sample_src(), keep_fence=True)


def sample_clean():
    "The feature sample as a plain demo document: each Markdown source fence replaced by its filled body"
    return _expand(_sample_src(), keep_fence=False)


def gen_docs(check: bool = False):  # Verify the checked-in files instead of writing them?
    "Generate `examples/sample-render.md`, `examples/sample-clean.md`, and `docs/sample.html`, plus its image, from `examples/sample.md`"
    md = sample_md()
    html = md2mdhtml(md, implicit_figures=True)
    files = {SAMPLE_RENDER: md.encode(), SAMPLE_CLEAN: sample_clean().encode(), SAMPLE_HTML: html.encode(),
        SAMPLE_HTML.with_name("puppy.jpg"): SAMPLE_MD.with_name("puppy.jpg").read_bytes()}
    for path, content in files.items():
        if not check: path.write_bytes(content)
        elif not path.is_file() or path.read_bytes() != content: raise ValueError(f"{path.relative_to(ROOT)} is out of date; run gen_docs()")
    if not check: return len(html)
