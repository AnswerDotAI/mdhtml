"""Convert Pandoc citations and their BibTeX source to mdhtml's inline bibliography format."""

import re
from html import escape
from pathlib import Path

from .parse import rewrite


def _author(entry):
    people = entry.persons.get('author') or entry.persons.get('editor')
    if not people: return entry.key
    def surname(p): return ' '.join(map(str, p.rich_prelast_names + p.rich_last_names))
    if len(people)>2: return surname(people[0]) + ' et al.'
    return ' and '.join(map(surname, people))


def bibtex2md(
    md:str,        # Markdown with Pandoc citations
    bib:str|Path,  # BibTeX file
) -> str:
    """Convert `@key` and `(@key)` in prose and append the entire bibliography. Keys must start with an ASCII letter or digit and contain only ASCII letters, digits, underscores and hyphens. Requires `mdhtml[bibtex]`."""
    try:
        from pybtex.database import parse_file
        from pybtex.backends.markdown import Backend
        from pybtex.style.formatting.unsrt import Style
    except ImportError as e: raise ImportError('Install mdhtml[bibtex] to convert BibTeX') from e

    data, backend = parse_file(str(bib)), Backend()
    for key,entry in data.entries.items():
        if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_-]*', key): raise ValueError(f'Unsupported BibTeX key: {key!r}')
        fields = entry.fields
        if 'date' in fields: fields.setdefault('year', fields['date'][:4])
        if 'url' in fields: fields['url'] = fields['url'].strip('<>')
        if 'eprint' in fields: fields['eprint'] = fields['eprint'].split(' [')[0]

    def cite(m):
        entry = data.entries.get(m[1] or m[2])
        if entry is None: return m[0]
        return f'[@{entry.key}]' + ('' if m[1] else '{ref=text}')
    def prose(node): return re.sub(r'\(@([\w-]+)\)|(?<![\w\\])@([\w-]+)', cite, node['source'])
    def keep(node): return node['source']
    md = rewrite(md, dict(text=prose, link=keep, image=keep), math='dollars')

    refs = []
    for ref in Style().format_bibliography(data):
        entry = data.entries[ref.key]
        year = escape(entry.fields.get('year', '')).replace('\\', '&#92;')
        if year: year = f' year="{year}"'
        body = ' '.join(ref.text.render(backend).splitlines())
        refs.append(f'{_author(entry)} {{#{ref.key}{year}}}\n: {body}')
    return md.rstrip() + '\n\n::: bibliography\n' + '\n\n'.join(refs) + '\n:::\n'
