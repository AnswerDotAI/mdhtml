// Checks the npm package that `cargo wasm` writes into `wasm/pkg/`, in Node. The test passes the module's bytes to `init`, because
// Node's `fetch` can't read files. `vp install` in `lite/` supplies `linkedom`, the DOM for `renderInto`.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { parseHTML } from '../lite/node_modules/linkedom/esm/index.js';
import init, { fillMd, md2mdhtml, MUSTACHE, mustachePills, previewMd, renderInto } from '../wasm/pkg/mdhtml.js';

await init(readFileSync(new URL('../wasm/pkg/mdhtml_wasm.wasm', import.meta.url)));

test('renders Markdown through the JavaScript loader', () => {
    assert.equal(md2mdhtml('# Hello\n\n**world**'), '<h1>Hello</h1>\n<p><strong>world</strong></p>\n');
    assert.equal(md2mdhtml(''), '');
    const warnings = [];
    assert.match(md2mdhtml('Title\n\n```js\ncode', {onWarning: w => warnings.push(w)}), /<pre>/);
    assert.match(warnings[0], /line 3: unclosed fenced code/);
});

test('preserves Unicode across repeated calls and memory growth', () => {
    for (const text of ['café 日本語 🦀', '🦀'.repeat(100000), 'café 日本語 🦀']) {
        assert.equal(md2mdhtml(text), `<p>${text}</p>\n`);
    }
});

test('decodes HTML5 entities and handles Unicode punctuation flanking', () => {
    assert.equal(md2mdhtml('&copy; &AElig; &ngE; &zwnj; &#x1F980;'), '<p>© Æ ≧\u0338 \u200c 🦀</p>\n');
    // Non-ASCII Unicode punctuation (P*): U+201C blocks left-flanking after 'a', U+00AB/U+00BB allow '_' emphasis.
    assert.equal(md2mdhtml('a*“foo”*'), '<p>a*“foo”*</p>\n');
    assert.equal(md2mdhtml('«_foo_»'), '<p>«<em>foo</em>»</p>\n');
});

test('takes math and templates as in Python', () => {
    assert.equal(md2mdhtml('$x$'), '<p>$x$</p>\n');
    assert.match(md2mdhtml('$x$ costs $5', { math: 'dollars' }), /^<p><span class="math inline">x<\/span> costs \$5/);
    const templates = [{ syntax: 'mustache', open: '{{', close: '}}', sigils: ['#', '^', '/'] },
        { syntax: 'expr', open: '${', close: '}', balance: ['{', '}'], form: 'inline' }];
    const html = md2mdhtml('Hi {{ name }} ${f({1})}\n\n{{#items}}\n\n{{/items}}', { templates });
    assert.deepEqual([...html.matchAll(/data-op="([^"]+)" data-name="([^"]+)"/g)].map(m => m.slice(1)),
        [['mustache:value', 'name'], ['expr:value', 'f({1})'], ['mustache:section', 'items'], ['mustache:end', 'items']]);
    assert.throws(() => md2mdhtml('x', { math: 'dollar' }), { name: 'RangeError', message: /^math must be/ });
    for (const [wrong, message] of [[{ sigils: ['#', '/'] }, /sigils/], [{ balance: ['{'] }, /balance/], [{ form: 'inlined' }, /form/]]) {
        assert.throws(() => md2mdhtml('x', { templates: [{ ...templates[0], ...wrong }] }), { name: 'RangeError', message });
    }
    assert.throws(() => md2mdhtml('x', { templates: [templates[0], templates[0]] }), /two templates open with "\{\{"/);
});

test('recalculates one note with nested fields, preserving unresolved fields for later', () => {
    globalThis.document = parseHTML('<main></main>').document;
    const el = document.querySelector('main'), src = '{{#grants}}\n- {{client.name}}: {{amount}}\n{{/grants}}\n\nDate: {{date}}';
    const data = { client: { name: '**Zoë**' }, grants: [{ amount: '01' }, { amount: '20' }], elsewhere: 'extra' };
    const filled = (name, value) => name === 'amount' && typeof value === 'number' ? value.toFixed(2) : value;
    function recalc() {
        const { html, warnings } = previewMd(src, data, { filled });
        assert.deepEqual(warnings, ['fields not in values: date']);
        renderInto(el, html).forEach(mustachePills);
        return el.querySelector('li').textContent;
    }
    assert.equal(fillMd(src, data).text, '- **Zoë**: 01\n- **Zoë**: 20\n\nDate: {{date}}');
    assert.equal(recalc(), 'Zoë: 01');
    assert.equal(el.querySelectorAll('ul > li strong').length, 2);
    assert.equal(el.querySelectorAll('[data-field="amount"]').length, 2);
    assert.equal(el.querySelector('.tmpl-var').textContent, 'date');
    assert.throws(() => fillMd('{{a}}', { a: 1 }, { filled() { throw new TypeError('bad value'); } }), { name: 'TypeError', message: 'bad value' });
    data.grants[0].amount = 33;
    assert.equal(recalc(), 'Zoë: 33.00');
    assert.match(fillMd('{{#open}}', {}).warnings[0], /unclosed section.*open/);
    for (const rows of ['| Name | Share |\n|---|---|\n{{#people}}\n| {{name}} | 1 |\n{{/people}}',
                        '::: list-table\n{{#people}}\n* - {{name}}\n  - 1\n{{/people}}\n:::']) {
        renderInto(el, md2mdhtml(`{{^ok}}\n\n${rows}\n\n{{/ok}}`, { templates: MUSTACHE })).forEach(mustachePills);
        assert.deepEqual([...el.querySelectorAll('.tmpl-tok')].map(node => node.textContent), ['^ok', '#people', 'name', '/people', '/ok']);
        assert.equal(el.querySelectorAll('tbody tr').length, 3);
        assert.equal(el.querySelectorAll('.tmpl-row td[colspan="2"]').length, 2);
    }
});

test('renderInto replaces only from the first difference, whatever the page has changed since', () => {
    globalThis.document = parseHTML('<main></main>').document;
    const el = document.querySelector('main');
    assert.deepEqual(renderInto(el, md2mdhtml('# One\n\nTwo\n\n<div>a</div> b')).map(e => e.localName), ['h1', 'p', 'div']);
    const [h1, p] = el.children;
    p.innerHTML = 'coloured';
    el.lastChild.data = 'filled in';
    assert.deepEqual(renderInto(el, md2mdhtml('# One\n\nTwo\n\n<div>a</div> c')), []);
    assert.equal(el.textContent.replace(/\s+/g, ' ').trim(), 'One coloured a c');
    assert.deepEqual(renderInto(el, md2mdhtml('# One\n\nTwo **more**')).map(e => e.textContent), ['Two more']);
    assert.ok(el.firstChild === h1 && !p.isConnected && el.children.length === 2);
    renderInto(el, '<!--<p>x</p>-->');
    renderInto(el, '<p>x</p>');
    assert.equal(el.textContent, 'x');
    renderInto(el, '');
    assert.equal(el.childNodes.length, 0);
});
