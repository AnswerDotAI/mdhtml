"""Syntax-aware Markdown paragraph wrapping CLI (`mdhtml-wrap`).
"""
# - order: 11
# - title: Paragraph wrapping CLI (mdhtml-wrap)
import shutil, sys
from pathlib import Path

from fastcore.script import call_parse
from fastcore.xtras import atomic_save

from . import wrap_md

__all__ = ["main"]


def _replace(path, text, backup):
    "Atomically replace `path`, optionally copying it first with `backup` appended."
    source = Path(path)
    path = source.resolve() if source.is_symlink() else source
    if backup is not None: shutil.copy2(source, f"{source}{backup}")
    with atomic_save(path, mode="w", encoding="utf-8", newline="", perms=path.stat().st_mode) as f: f.write(text)


@call_parse(pos=["file"])
def main(
    file: str = None,  # Markdown file to replace (default: stdin to stdout; `-` also means stdin)
    Width: int = None,  # Wrap width; omitted unwraps paragraphs
    Inplace: str = None,  # Backup suffix for a named file, e.g. `-i.bak`
):
    "Reflow Markdown paragraphs without changing non-prose blocks"
    stdin = file is None or file == "-"
    if stdin and Inplace is not None: raise SystemExit("-i/--inplace requires a named file")
    if stdin: src = sys.stdin.read()
    else:
        with open(file, encoding="utf-8", newline="") as f: src = f.read()
    result = wrap_md(src, Width)
    if stdin: sys.stdout.write(result)
    elif result != src: _replace(file, result, Inplace)
