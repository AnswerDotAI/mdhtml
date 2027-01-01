from base64 import b64decode

from aidialog.dialog import Message, snote, sraw, code_output
from helpers import PNG_B64, mk_dlg, run_cli


def test_notebook_readme(tmp_path):
    attachment = Message('![plot](attachment:plot.png)', msg_type=snote)
    attachment.mk_attachment(b64decode(PNG_B64), 'image/png', 'plot.png')
    image = [dict(output_type='display_data', data={'image/png': PNG_B64}, metadata={})]
    source = mk_dlg(tmp_path, [Message('---\nskip_exec: true\ncite_style: numeric\n---', msg_type=sraw),
        Message('#| hide\nsecret_setup()'), Message('other_secret()', meta={'nbdev': {'hide': ''}}),
        Message('#| export\n# Results', msg_type=snote), Message('1+1', output=code_output('2')),
        Message('plot()', output=image), attachment,
        Message('See [@paper].\n\n::: bibliography\nAuthor {#paper year=2020}\n: Author. *Paper*.\n:::', msg_type=snote)])
    dest = tmp_path/'README.md'
    images = tmp_path/'README_files'
    images.mkdir()
    (images/'stale.png').write_bytes(b'old')
    run_cli(['mdhtml-readme', source, '--out', str(dest)])
    text = dest.read_text()
    assert '# Results' in text and '1+1' in text and '2' in text
    assert r'\[1\]' in text and 'Author. *Paper*.' in text and 'cite_style:' not in text
    assert all(value not in text for value in ('secret_setup', 'other_secret', 'skip_exec', '#|', 'data:image', 'attachment:'))
    png, = set(images.iterdir()) - {images/'stale.png'}
    assert (images/'stale.png').read_bytes() == b'old' and f'README_files/{png.name}' in text and png.read_bytes() == b64decode(PNG_B64)
    keep_nb = mk_dlg(tmp_path, [Message('---\nnot frontmatter', msg_type=sraw), Message('# Body', msg_type=snote)])
    keep_out = tmp_path/'KEEP.md'
    run_cli(['mdhtml-readme', keep_nb, '--out', str(keep_out)])
    assert 'not frontmatter' in keep_out.read_text()
