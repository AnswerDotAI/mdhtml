// The JavaScript side of `src/lib.rs`. Strings cross as UTF-8 in the module's memory. A call can grow that memory, which
// detaches every view of it, so each view is made just before it's used.
const encoder = new TextEncoder(), decoder = new TextDecoder();
let wasm;

/** Instantiate the module from `source`: its bytes, or a `Response` or promise of one. By default it fetches `mdhtml_wasm.wasm` beside this file. */
export default async function init(source = fetch(new URL('mdhtml_wasm.wasm', import.meta.url))) {
    source = await source;
    ({ instance: { exports: wasm } } = await (source instanceof Response ? WebAssembly.instantiateStreaming(source) : WebAssembly.instantiate(source)));
}

/** Copy `text` into the module's memory. Returns its pointer and length, for a call that takes the buffer and frees it. */
function pass(text) {
    const bytes = encoder.encode(text), ptr = wasm.alloc(bytes.length);
    new Uint8Array(wasm.memory.buffer, ptr, bytes.length).set(bytes);
    return [ptr, bytes.length];
}

/** One template delimiter, as the six strings that `lib.rs` reads. The parts of `balance` and `sigils` are separated by U+001F. */
const delimiterFields = ({ syntax, open, close, form = 'auto', balance, sigils }) =>
    [syntax, open, close, form, (balance ?? []).join('\x1f'), (sigils ?? []).join('\x1f')];

/** Render Markdown to an MDHTML fragment. `math` and `templates` are as in Python's `md2mdhtml`, with a plain object for each `TemplateDelimiter`.
 * An invalid option throws a `RangeError` with the reason. */
export function md2mdhtml(src, { math = 'brackets', templates } = {}) {
    const fields = (templates ?? []).flatMap(delimiterFields);
    const result = wasm.md2mdhtml(...pass(src), ...pass(math), ...pass(fields.join('\0')));
    const out = Number(result >> 32n), len = Number(result & 0x7fffffffn);
    const text = decoder.decode(new Uint8Array(wasm.memory.buffer, out, len));
    wasm.free(out, len);
    if (result & 0x80000000n) throw new RangeError(text);
    return text;
}

const rendered = new WeakMap();
/** Put the HTML in `html` into `el`, replacing only from the first top-level node that differs from the last call for `el`. Returns the new elements, in order.
 * You can change what's inside the elements, but leave them in place. */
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
