r"""Structure-aware Markdown chunking and boundary-quality scoring.

Use `md_chunks_structural` (or `md_chunks_structural_batch` for a corpus with one GIL release) to split Markdown hierarchically at parsed top-level block boundaries. `md_chunks_greedy` uses a local boundary-and-length score, `md_chunks` implements the original heading/paragraph splitter, and `score_chunks` evaluates chunk boundary quality against a target word count.

```{python}
chunks = md_chunks_structural("# A\n\nFirst section.\n\n## B\n\nSecond section.", target_words=5)
assert len(chunks) == 2 and chunks[0]["start"] == "h1" and chunks[1]["start"] == "h2"
assert score_chunks(chunks, target_words=5)["start_score"] == 0.0
```

All functions raise `ValueError` on non-positive `target_words` or `length_scale`, and `score_chunks` raises `ValueError` on an empty chunk list or unknown `start` label.
"""
# - order: 6
# - title: Chunking

from __future__ import annotations

from collections.abc import Iterable

from fast5ever import Element, Text, parse_fragment
from fastcore.basics import chunked

from ._native import (md_chunks as _md_chunks, md_chunks_greedy as _md_chunks_greedy,
    md_chunks_structural as _md_chunks_structural, md_chunks_structural_batch as _md_chunks_structural_batch, parse_md as _parse_md)

__all__ = [
    "md_chunks_structural", "md_chunks_structural_batch", "md_chunks_greedy", "md_chunks",
    "score_chunks", "START_PENALTIES",
]

START_PENALTIES = {"h1": 0, "h2": 0, "h3": 1, "h4": 2, "h5+": 4, "body": 4}


def _visible_words(markdown):
    html = _parse_md(markdown).mdhtml()
    def text(node):
        if isinstance(node, Text): return node.text
        if isinstance(node, Element) and node.name in ("script", "template"): return ""
        return " ".join(text(child) for child in node.children)
    return len(text(parse_fragment(html)).split())


def md_chunks_structural(
    markdown: str,          # Markdown document text
    target_words: int = 700,# Target visible word count per chunk (must be positive)
) -> list[dict]:            # List of `{'md': str, 'start': str}` chunk dicts (`start` is `'h1'`..`'h6'` or `'body'`)
    "Split `markdown` hierarchically, cutting only at parsed top-level block boundaries."
    return [dict(md=md, start=start) for md,start in _md_chunks_structural(markdown, target_words)]


def md_chunks_structural_batch(
    markdowns: Iterable[str], # Sequence or iterable of Markdown documents
    target_words: int = 700,  # Target visible word count per chunk
    batch_size: int = 128,    # Documents processed per Rust GIL release
) -> list[list[dict]]:        # Per-document lists of `{'md': str, 'start': str}` chunk dicts
    "Chunk a batch of Markdown documents structurally with one GIL release per batch."
    return [[dict(md=md, start=start) for md,start in chunks] for batch in chunked(markdowns, batch_size)
        for chunks in _md_chunks_structural_batch(batch, target_words)]


def md_chunks_greedy(
    markdown: str,           # Markdown document text
    target_words: int = 700, # Target visible word count per chunk
    length_scale: int = 200, # Word-count scale trading off chunk length against boundary penalty
) -> list[dict]:             # List of `{'md': str, 'start': str}` chunk dicts
    "Split `markdown` at parsed block boundaries using a local length-and-boundary score."
    return [dict(md=md, start=start) for md,start in _md_chunks_greedy(markdown, target_words, length_scale)]


def md_chunks(
    markdown: str,          # Markdown document text
    target_words: int = 700,# Target visible word count per chunk
) -> list[dict]:            # List of `{'md': str, 'start': str}` chunk dicts
    "Split `markdown` hierarchically using the original heading/paragraph algorithm."
    return [dict(md=md, start=start) for md,start in _md_chunks(markdown, target_words)]


def score_chunks(
    chunks: Iterable[dict],             # Non-empty iterable of `{'md': str, 'start': str}` chunk dicts
    target_words: int = 700,            # Target visible word count per chunk
    length_scale: int = 50,             # Divisor scaling mean absolute word-count error
    start_penalties: dict | None = None,# Custom start-boundary penalty map (defaults to `START_PENALTIES`)
) -> dict:                              # Dict with `score`, `start_score`, `length_score`, `lengths`, `starts`, `max_length`
    "Score chunk quality by mean start-boundary penalty plus scaled mean absolute target-length error."
    chunks = list(chunks)
    if not chunks: raise ValueError("chunks must not be empty")
    if target_words <= 0 or length_scale <= 0: raise ValueError("target_words and length_scale must be positive")
    penalties = START_PENALTIES if start_penalties is None else start_penalties
    starts,lengths,start_costs = [],[],[]
    for chunk in chunks:
        start = chunk["start"]
        key = "h5+" if start.startswith("h") and int(start[1:]) >= 5 else start
        if key not in penalties: raise ValueError(f"no penalty for chunk start {start!r}")
        starts.append(start)
        lengths.append(_visible_words(chunk["md"]))
        start_costs.append(penalties[key])
    start_score = sum(start_costs) / len(chunks)
    length_score = sum(abs(length-target_words) for length in lengths) / len(chunks) / length_scale
    return dict(score=start_score+length_score, start_score=start_score, length_score=length_score,
        lengths=lengths, starts=starts, max_length=max(lengths))

