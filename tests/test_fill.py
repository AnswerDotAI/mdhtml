import pytest

from mdhtml.fill import instantiate, fill_md, preview_md, tokens
from mdhtml.mustache import MUSTACHE
from helpers import run_cli


def test_offer_template():
    source = """Café — {{company.name}}

{{#company}}
Dear {{who}}, from {{name}}.
{{/company}}

| Date | Shares | Company |
|---|---|---|
{{#grants}}
| {{date}} | {{shares}} | {{company.name}} |
{{/grants}}

{{^paid}}
Payment is pending.
{{/paid}}

Signed {{when}}.
"""
    values = dict(company=dict(name='Sam & Co'), who='Zoë', grants=[dict(date='α', shares='10'), dict(date='β', shares='20')], paid=False)
    partial = fill_md(source, values, strict=False)
    preview = preview_md(source, values)
    assert preview.count('data-field="shares"') == 2 and preview.count('data-field="#grants"') == 1
    assert 'data-field="^paid"' in preview and 'data-name="when"' in preview and preview.warnings
    assert 'Café — Sam & Co' in partial and 'Dear Zoë,' in partial
    assert '| α | 10 | Sam & Co |\n| β | 20 | Sam & Co |' in partial and 'Payment is pending.' in partial
    assert 'Signed {{when}}.' in partial and partial.warnings
    assert fill_md(source, dict(values, when=None), strict=False) == partial
    with pytest.raises(ValueError): fill_md(source, values)
    finished = fill_md(partial, dict(when='today'))
    assert 'Signed today.' in finished and '{{' not in finished and not finished.warnings
    with pytest.raises(ValueError): fill_md(partial, dict(when='today', unused=1))
    empty = fill_md(source, dict(values, grants=[], paid=True, when='today'))
    assert 'Payment is pending.' not in empty and '| α |' not in empty and not empty.warnings
    deferred = fill_md('{{#grant}}Due {{amount}}.{{/grant}}', dict(amount=9), strict=False)
    assert deferred == '{{#grant}}Due 9.{{/grant}}'
    assert fill_md('Name: {{name}}.', dict(name='<Sam & Co>')) == 'Name: <Sam & Co>.'


def test_list_and_tree_rules():
    lst = "{{#xs}}\n- Item {{.}}\n{{/xs}}\n"
    assert fill_md(lst, dict(xs=["a", "b"])) == "- Item a\n- Item b\n"
    assert fill_md(lst + "\nDone", dict(xs=[])) == "\nDone"
    partial = fill_md(lst, dict(xs=[None]), strict=False)
    assert partial == "- Item {{.}}\n" and "fields not in values" in partial.warnings[0]
    cross = "One {{#a}}two.\n\nThree {{/a}} four.\n"
    part = fill_md(cross, dict(a=True), strict=False)
    assert part == cross and any("tree" in w for w in part.warnings)             # tree-crossing defers with warning
    with pytest.raises(ValueError, match="tree"): fill_md(cross, dict(a=True))
    li = "- {{#a}}\n- x\n- {{/a}}\n"
    with pytest.raises(ValueError, match="tree"): fill_md(li, dict(a=True))    # marker list items are not siblings
    mixed = '<template data-op="mustache:value" data-name="x"></template>\n\n' + li
    assert fill_md(mixed, dict(a=True), strict=False) == mixed
    unknown = fill_md('Bad {{!note}}.', {}, strict=False)
    assert unknown == 'Bad {{!note}}.' and unknown.warnings
    with pytest.raises(ValueError): fill_md('Bad {{!note}}.', {})


def test_preview_keeps_markdown():
    src = "Contact {{user}}@example.com\n\n1. Deposit\n{{n}}. Payment\n\n- [{{done}}] Submit\n\n{{terms}}"
    values = dict(user='Sam', n='{{number}}', number=2, done='x', terms='\n{{heading}}', heading='# Terms')
    preview = preview_md(src, values)
    assert 'href="mailto:Sam@example.com"' in preview
    assert preview.count('<li>') == 3 and 'checked="checked"' in preview
    assert '<h1>' in preview and 'data-field="heading"' in preview and 'data-field="terms"' in preview


def test_source_scopes():
    src = "[^n]: {{name}}\n\n{{#ok}}yes{{/ok}}\n\nSee [^n]."
    assert fill_md(src, dict(name='Zoë', ok=True)) == "[^n]: Zoë\n\nyes\n\nSee [^n]."
    html = '> <div>{{#ok}}\n> <span\n> title="a > {{x}}">{{y}}</span>\n> {{/ok}}</div>'
    assert fill_md(html, dict(ok=True, y='Hello')) == '> <div>\n> <span\n> title="a > {{x}}">Hello</span>\n> </div>'
    for src in ('**{{#ok}}A** and **B{{/ok}}**', 'A <strong>{{#ok}}B</strong> C{{/ok}} D'):
        with pytest.raises(ValueError, match='tree'): fill_md(src, dict(ok=False))


def test_explicit_blocks_and_rows():
    from mdhtml import TemplateDelimiter
    delimiters = [TemplateDelimiter('block', '[[', ']]', form='block', sigils=('#', '^', '/')), *MUSTACHE]
    src = "::: note\nÉchéance\n> [[price]]\n:::\n\n{{#html}}\n| Cost |\n|---|\n[[#fees]]\n| {{.}} |\n[[/fees]]\n{{/html}}\n"
    price, outer, start, amount, end, close = tokens(src, delimiters)
    assert src[price['start']:price['end']] == '[[price]]' and src[slice(*price['extent'])] == '> [[price]]\n'
    assert start['form'] == end['form'] == 'row' and start['group'] == end['group'] != amount['group']
    assert outer['group'] == close['group'] != start['group']
    out = fill_md(src, dict(price=50, html=True, fees=[4, 3]), templates=delimiters, filled=lambda name,n: f'€{n:.2f}')
    assert '> €50.00\n' in out and out.endswith('| €4.00 |\n| €3.00 |\n')


def test_block_token_source_and_warnings():
    assert tokens("{{/early}}\n")[0]["source"].strip() == "{{/early}}"
    orphan = fill_md("Café\n\n{{/early}}\n", {}, strict=False)
    assert orphan == "Café\n\n{{/early}}\n" and any("unpaired close marker '{{/early}}'" in w for w in orphan.warnings)
    with pytest.raises(ValueError, match="unpaired close marker"): fill_md("{{/early}}\n", {})
    unknown = fill_md("{{!note}}\n", {}, strict=False)
    assert unknown == "{{!note}}\n" and any("unknown template token '{{!note}}'" in w for w in unknown.warnings)


def test_substitution_recursion():
    assert fill_md("{{a}}\n", dict(a="See {{b}}.", b="9")) == "See 9.\n"       # values are re-rendered
    assert fill_md("{{a}}\r\n", dict(a="See {{b}}.\r\nNext.", b="9")) == "See 9.\r\nNext.\r\n"
    with pytest.raises(ValueError, match="loop"): fill_md("{{loop}}\n", dict(loop="{{loop}}"))
    part = fill_md("{{a}}\n", dict(a="{{#x}} only open"), strict=False)
    assert "{{#x}}" in part                                                      # unbalanced marker stays local, deferred
    assert fill_md("{{a}}{{/x}}\n", dict(a="{{#x}}", x=True), strict=False).count("{{") == 2  # never pairs across the boundary
    assert fill_md('{{#a}}outer {{x}} {{#a}}inner {{x}}{{/a}}{{/a}}', dict(a=dict(x='1', a=dict(x='2')))) == 'outer 1 inner 2'


def test_instantiate():
    src = ("---\ntitle: Offer\nformdata:\n  who: Sam\n  gs:\n    - d: X\n      n: '1'\n---\n\n"
        "Dear {{who}},\n\n```{python}\n__data__['total'] = str(sum(int(g['n']) for g in __data__['gs'])) + ' shares'\n"
        "'Prepared for ' + __data__['who']\n```\n\n{{#gs}}\nGrant {{d}}: {{n}}.\n{{/gs}}\n\nTotal {{total}}.\n")
    out = instantiate(src, dict(who="Sam Q."), templates=iter(MUSTACHE))
    for sep in ("\r\n", "\r"):
        assert instantiate(src.replace("\n", sep), dict(who="Sam Q.")) == out
    assert "Dear Sam Q.," in out                                  # data argument beats frontmatter
    assert "Prepared for Sam Q." in out                           # block ran, last expression woven
    assert "Grant X: 1." in out and "Total 1 shares." in out      # __data__ mutation visible to fill
    assert "```" not in out and "---" not in out                  # fence gone, frontmatter never content
    noisy = instantiate("```{python}\nprint('noise')\n__data__['x'] = 'v'\nNone\n```\n\nX {{x}}.\n", dict())
    assert noisy == "noise\n\nX v.\n"                               # a block weaves what a notebook shows: prints included
    with pytest.raises(ZeroDivisionError): instantiate("```{python}\n1/0\n```\n", dict())
    with pytest.raises(Exception, match="empty"):
        instantiate("```{python}\nclass E(Exception):\n    def __bool__(self): return False\nraise E('empty')\n```\n", {})
    once = instantiate("{{#xs}}\n```{python}\n'ran'\n```\n{{/xs}}\n", dict(xs=["a", "b"]))
    assert once.count("ran") == 2 and "```" not in once           # runs once, woven text repeats as plain text
    injected = instantiate("{{code}}\n", dict(code="```{python}\n'boom'\n```"))
    assert "```{python}" in injected and "'boom'" in injected  # substituted code never executes, fence stays inert
    rich = instantiate("```{python}\nclass T:\n    def _repr_markdown_(self): return '**rich**'\nT()\n```", {})
    assert rich.strip() == '**rich**'
    assert instantiate("\nBefore\n\n```{python}\n'shown';\n```\n\nAfter", {}) == "\nBefore\n\n\nAfter"


def test_fill_cli(tmp_path):
    tpl = tmp_path / "t.md"
    tpl.write_text("---\nformdata:\n  who: Sam\n---\n\nHi {{who}}, {{n}} shares.{{#paid}} Paid.{{/paid}}\n")
    vals = tmp_path / "v.yml"
    vals.write_text("n: 1000\npaid: false\n")
    res = run_cli(["fillmd", str(tpl), "--data", str(vals)])
    assert res.stdout == "Hi Sam, 1000 shares.\n" and res.stderr == ""


def test_instantiate_nb():
    from aidialog.dialog import Dialog, Message, snote, sraw
    from mdhtml.fill import instantiate_nb
    dlg = lambda msgs: Dialog(name='doc', messages=msgs)
    res = instantiate_nb(dlg([
        Message("---\neval: true\nformdata:\n  who: Alice\n---", msg_type=sraw),
        Message("# Report for {{who}}", msg_type=snote),
        Message("x = 6*7"),
        Message('f"Result: {x}"'),
        Message('__data__["when"] = "today"'),
        Message('#| eval: false\nraise Exception("must not run")'),
        Message("Generated {{when}}.", msg_type=snote)]))
    assert "# Report for Alice" in res
    assert "Result: 42" in res
    assert "Generated today." in res
    assert "6*7" not in res and "---" not in res

    stale = Message("'lawyer scratch'")
    stale.output = [dict(output_type='stream', name='stdout', text='stale output\n')]
    prompt = Message('Question?', msg_type='prompt', output='Saved reply')
    res = instantiate_nb(dlg([Message('---\nformdata:\n  who: Alice\n---', msg_type=sraw),
        Message('Hi {{who}}:', msg_type=snote), stale, prompt, Message('#| eval: true\n"fresh"')]))
    assert 'Hi Alice:' in res and 'fresh' in res
    assert 'stale output' not in res and 'lawyer scratch' not in res
    assert 'Question?' in res and 'Saved reply' not in res
    assert stale.output and prompt.ai_res == 'Saved reply'
    hidden = Message('hidden', msg_type=snote)
    hidden.pinned = True
    note = Message('kept', msg_type=snote)
    assert instantiate_nb(dlg([note, hidden])).strip() == 'kept'
    selected = Message('selected', msg_type=snote)
    selected.meta_exported = selected.pinned = True
    assert instantiate_nb(dlg([note, selected])).strip() == 'selected'
    bad = Message('#| eval: true\n1/0')
    with pytest.raises(ZeroDivisionError) as error: instantiate_nb(dlg([bad]))
    assert any(bad.id in note for note in error.value.__notes__)
    falsy = Message("#| eval: true\nclass E(Exception):\n    def __bool__(self): return False\nraise E('empty')")
    with pytest.raises(Exception, match="empty"): instantiate_nb(dlg([falsy]))


def test_nested_formdata_merge():
    from aidialog.dialog import Dialog, Message, snote, sraw
    from mdhtml.fill import instantiate_nb
    fm = ("---\nformdata:\n  company:\n    name: ''\n    signatory:\n      name: ''\n      title: CEO\n"
          "    signature: '`{{signature, r1}}`'\n  extra:\n    note: keep\n  drop: unused\n---\n")
    body = "{{company.name}} / {{company.signatory.name}} ({{company.signatory.title}}) {{company.signature}}{{#extra}} {{note}}{{/extra}}\n"
    data = dict(company=dict(name="Acme", signatory=dict(name="Rachel")), extra=False, drop=None)
    assert instantiate(fm + "\n" + body, data) == "Acme / Rachel (CEO) `{{signature, r1}}`\n"
    d = Dialog(name='doc', messages=[Message(fm.strip(), msg_type=sraw), Message(body, msg_type=snote)])
    assert instantiate_nb(d, data).strip() == "Acme / Rachel (CEO) `{{signature, r1}}`"
    assert data == dict(company=dict(name="Acme", signatory=dict(name="Rachel")), extra=False, drop=None)
