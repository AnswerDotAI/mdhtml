// The JavaScript side of `src/lib.rs`. Strings cross as UTF-8 in the module's memory. A call can grow that memory, which
// detaches every view of it, so each view is made just before it's used.
const encoder = new TextEncoder(), decoder = new TextDecoder('utf-8', { ignoreBOM: true });
let wasm, active;

export const MUSTACHE = [{ syntax: 'mustache', open: '{{', close: '}}', sigils: ['#', '^', '/'] }];

/** Instantiate the module from `source`: its bytes, or a `Response` or promise of one. By default it fetches `mdhtml_wasm.wasm` beside this file. */
export default async function init(source = fetch(new URL('mdhtml_wasm.wasm', import.meta.url))) {
    source = await source;
    ({ instance: { exports: wasm } } = await (source instanceof Response ? WebAssembly.instantiateStreaming(source, { env }) : WebAssembly.instantiate(source, { env })));
}

function pass(text) {
    const bytes = encoder.encode(text), ptr = wasm.alloc(bytes.length);
    new Uint8Array(wasm.memory.buffer, ptr, bytes.length).set(bytes);
    return [ptr, bytes.length];
}

const read = (ptr, len) => decoder.decode(new Uint8Array(wasm.memory.buffer, ptr, len));
const keep = value => active.values.push(value) - 1;

const env = {
    member(i, ptr, len) {
        const obj = active.values[i], key = read(ptr, len);
        return obj && typeof obj === 'object' && !Array.isArray(obj) && Object.hasOwn(obj, key) ? keep(obj[key]) : -1;
    },
    array_len(i) {
        const value = active.values[i];
        return Array.isArray(value) ? value.length : -1;
    },
    item: (i, j) => keep(active.values[i][j]),
    is_null: i => active.values[i] == null,
    truthy(i) {
        const value = active.values[i];
        return value && typeof value === 'object' ? Object.keys(value).length > 0 : !!value;
    },
    string(i, ptr, len) {
        try {
            const value = active.values[i];
            const [out, size] = pass(len && active.filled ? active.filled(read(ptr, len), value) : value);
            return BigInt(out) << 32n | BigInt(size);
        } catch (error) {
            active.error = error;
            return 0n;
        }
    },
    emit(ptr, len) { active.output.push(read(ptr, len)); },
};

function run(src, options = {}, fill) {
    const { math = 'brackets', templates = fill ? MUSTACHE : [], filled } = options;
    const previous = active, output = [];
    active = { values: [{ math, templates, ...fill }], output, filled };
    try {
        const failed = wasm.run(...pass(src));
        if ('error' in active) throw active.error;
        const text = output.pop();
        if (failed) throw new RangeError(text);
        return { text, warnings: output };
    } finally { active = previous; }
}

/** Return MDHTML and call onWarning(message) for each Markdown diagnostic. Invalid options throw a RangeError. */
export function md2mdhtml(src, options = {}) {
    const { text, warnings } = run(src, options);
    for (const warning of warnings) options.onWarning?.(warning);
    return text;
}

/** Fill a Markdown template and return { text, warnings }. `filled(name, value)` can format each value as Markdown. */
export function fillMd(src, data, options) { return run(src, options, { data }); }

/** Fill and render a template with the same options as `fillMd`. Return { html, warnings }. The HTML has `data-field` labels beside filled content. */
export function previewMd(src, data, options) {
    const { text: html, warnings } = run(src, options, { data, preview: true });
    return { html, warnings };
}

/** Display unresolved Mustache fields and section markers in one element returned by `renderInto`. */
export function mustachePills(root) {
    const selector = 'template[data-op^="mustache:"]';
    for (const slot of root.matches(selector) ? [root] : root.querySelectorAll(selector)) {
        const {op, name} = slot.dataset, doc = slot.ownerDocument;
        const prefix = {section: '#', inverted: '^', end: '/'}[op.split(':')[1]] || '';
        const pill = doc.createElement('mark');
        pill.className = prefix ? 'tmpl-tok tmpl-sect' : 'tmpl-tok tmpl-var';
        pill.textContent = prefix + name;
        if (slot.parentElement.matches('thead,tbody,tfoot')) {
            const row = doc.createElement('tr'), cell = doc.createElement('td');
            row.className = 'tmpl-row';
            if (slot.dataset.columns) cell.setAttribute('colspan', slot.dataset.columns);
            cell.append(pill);
            row.append(cell);
            slot.replaceWith(row);
        } else slot.replaceWith(pill);
    }
}

const rendered = new WeakMap();
/** Put the HTML in `html` into `el`, replacing only from the first top-level node that differs from the last call for `el`. Returns the new elements, in order.
 * Each returned element can be decorated or replaced by a single element in the same position. */
export function renderInto(el, html) {
    const template = document.createElement('template');
    template.innerHTML = html;
    const nodes = [...template.content.childNodes];
    const keys = nodes.map(node => node.outerHTML ?? node.nodeType + node.data); // An element's HTML starts with `<`, so no other node matches it
    const isElement = node => node.nodeType === node.ELEMENT_NODE;

    const last = rendered.get(el) ?? [];
    let same = 0;
    while (same < keys.length && keys[same] === last[same]) same++;
    // The page may have replaced text between elements since, so what's kept has to end with an element
    while (same && !isElement(nodes[same - 1])) same--;

    const kept = nodes.slice(0, same).filter(isElement).length;
    const lastKept = el.children[kept - 1];
    while (el.lastChild && el.lastChild !== lastKept) el.lastChild.remove();

    const added = nodes.slice(same);
    el.append(...added);
    rendered.set(el, keys);
    return added.filter(isElement);
}
