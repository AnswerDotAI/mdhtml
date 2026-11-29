"""Mustache `TemplateDelimiter` configuration and operation renderers for HTML previews and Markdown export.

Pass `MUSTACHE` as `templates=MUSTACHE` to `parse_md` or `md2mdhtml`, paired with `mustache_pill` for HTML preview badges or `mustache_text` / `mustache_code` for Markdown serialization.

```{python}
op = {"syntax": "mustache", "action": "var", "name": "client", "form": "inline"}
assert mustache_text(op) == "{{client}}" and mustache_code(op) == "`{{client}}`"
```
"""
# - order: 7
# - title: Mustache helpers

from html import escape

from .parse import TemplateDelimiter
from ._native import code_span

__all__ = ["MUSTACHE", "mustache_pill", "mustache_text", "mustache_code"]

MUSTACHE = (TemplateDelimiter("mustache", "{{", "}}", sigils=("#", "^", "/")),)


def mustache_pill(node: dict, html: str) -> str | None:
    "Render a Mustache operation as a styled HTML pill in previews."
    if node['syntax'] != 'mustache': return None
    kind = 'sect' if node['action'] in ('section', 'inverted', 'end') else 'var'
    pill = f'<span class="tmpl-tok tmpl-{kind}">{escape(mustache_text(node))}</span>'
    if node['form'] == 'row': return f'<tr class="tmpl-row"><td colspan="{node["columns"]}">{pill}</td></tr>'
    return pill


def mustache_text(node: dict) -> str:
    "Render a semantic Mustache operation in canonical Mustache spelling."
    sigil = dict(section='#', inverted='^', end='/').get(node['action'], '')
    return '{{' + sigil + node['name'] + '}}'


def mustache_code(node: dict) -> str:
    "Render a semantic Mustache operation as a literal Markdown code span."
    return code_span(mustache_text(node))

