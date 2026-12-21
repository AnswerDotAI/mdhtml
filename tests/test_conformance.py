"Spec conformance: render fixtures and compare normalized HTML trees (ported from tests/conformance.rs)."
import re
from itertools import takewhile
from pathlib import Path

import pytest

from mdhtml import md2mdhtml
from helpers import normalize_html

SOURCE = Path(__file__).parent / "source"
FENCE = "`" * 32
PHP_EXTRA_ACTIVE = ("Headers with attributes|Tables|Link & Image Attributes|Definition Lists|Backtick Fenced Code Blocks|"
    "Tilde Fenced Code Blocks|Backtick Fenced Code Blocks Special Cases|Tilde Fenced Code Blocks Special Cases|"
    "Abbr|Emphasis|Footnotes").split("|")


def parse_cmark_examples(name, src):
    "Parse a cmark-gfm style spec file into (name, example, section, markdown, html) cases."
    section, example = "", 0
    marker = f"{FENCE} example"
    def until(stop):
        return "".join(takewhile(lambda s: s.rstrip("\r\n") != stop, src)).replace("→", "\t")
    for line in src:
        if h := re.match(r"#+ (.*)", line): section = h[1].strip()
        if not line.startswith(marker): continue
        example += 1
        md,html = until("."),until(FENCE)
        if "disabled" not in line[len(marker):].split(): yield name, example, section, md, html


def parse_mdtest_examples():
    name = "php-markdown-extra.mdtest"
    d = SOURCE / name
    for i,stem in enumerate(PHP_EXTRA_ACTIVE, 1):
        exp = d/f"{stem}.xhtml"
        if not exp.exists(): exp = d/f"{stem}.html"
        yield name, i, f"PHP Markdown Extra: {stem}", (d/f"{stem}.text").read_text(), exp.read_text()


def all_cases():
    files = "cmark-gfm/spec.txt", "cmark-gfm/extensions.txt", "mf.txt", "kramdown.txt", "pandoc-grid-tables.txt"
    for file in files:
        with (SOURCE/file).open() as f: yield from parse_cmark_examples(Path(file).name, f)
    yield from parse_mdtest_examples()


_CASES = list(all_cases())

@pytest.mark.parametrize("name,example,section,md,html", _CASES,
    ids=[f"{c[0]}:{c[1]}:{c[2]}" for c in _CASES])
def test_conformance(name, example, section, md, html):
    actual = md2mdhtml(md, math="off")
    assert normalize_html(html) == normalize_html(actual)
