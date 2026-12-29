# Development

## Prerequisites

- Rust 1.91+
- Python 3.10+
- `fastws-cli` for `cargo develop`
- Development dependencies, installed by `pip install -e '.[dev]'`

## Building

For local development, build and install the extension into your environment:

```bash
cargo develop
```

The `release` profile is optimized and incremental for fast local iteration. CI builds wheels with `dist`, which enables full LTO with one codegen unit, disables incremental compilation, and strips the result. Use `cargo develop --profile dist` to reproduce that artifact locally.

`ship-rs-build` builds the distributable wheel. The `md2mdhtml` and `md2html` commands are Python console scripts (`python/mdhtml/__main__.py` and `python/mdhtml/md2html.py`, sharing `_cli.py`) over the `md2mdhtml` and `mdhtml2html` APIs; there is no separate Rust binary.

## Testing

The independent `mdhtml-lite` npm package lives in `lite/`. Run `vp install` there once, then `vp test` or `vp test watch`; no Python or Rust build is needed. `vp run dev` serves its streaming/tool-wrapping demo. The tests curate cases from the existing mdhtml fixtures. See `lite/dialect-mini.md` for its preview contract.

```bash
cargo fastfmt
cargo check --workspace
cargo clippy --workspace --all-targets
cargo clippy -p mdhtml-wasm --target wasm32-unknown-unknown
cargo test --workspace
pytest -q
cargo wasm
node --test tests/wasm.mjs
chkstyle python/mdhtml tests
```

The Python tests in `tests/` exercise the built native extension and the fast5ever boundary. Rust integration tests cover diagnostics, semantic import and GFM output.

## Layout

The repository is a Cargo workspace with one published crate and one binding crate per consumer. `src/` is the `mdhtml-crate` library: the parser, the `Document` model, the renderers, and the exporters, with no knowledge of any host language. The binding crates are never published to crates.io. The version lives once, in `[workspace.package]` of the root `Cargo.toml`, and every member inherits it.

`py/` is `mdhtml-py`, the PyO3 glue that `python/mdhtml/` imports as `mdhtml._native`. The build uses `manifest-path` in `pyproject.toml`.

`wasm/` is `mdhtml-wasm`, the browser binding. The crate exports `md2mdhtml` through the plain C ABI, with `alloc` and `free` for the buffers that carry strings as UTF-8 in the module's memory. `wasm/mdhtml.js` is the hand-written loader: its default export, `init`, instantiates the module, and its `md2mdhtml` takes and returns JavaScript strings. Options cross by name, with six strings for each template delimiter. Rust checks them with `TemplateDelimiter::new` and `check_templates`, as the Python binding does. If one is invalid, Rust returns its message with bit 31 of the result set, and `md2mdhtml` throws it as a `RangeError`. `renderInto` is JavaScript only. It compares each top-level node's HTML with what it last rendered into the element, because the page's own copy may have been highlighted or typeset since. In the browser the output of `md2mdhtml` goes straight into the DOM, and the browser's own parser does the tree construction that fast5ever does for Python.

`xtask/` builds the npm package `@answerdotai/mdhtml`. `cargo wasm`, a Cargo alias for it, builds `mdhtml-wasm` for `wasm32-unknown-unknown` and writes the package into the ignored `wasm/pkg/`: the module, `mdhtml.js`, `package.json` and a copy of `README.md`. `xtask` generates `package.json` on each run. Its version comes from `[workspace.package]` in `Cargo.toml`, and its description, licence, repository and README from `[project]` in `pyproject.toml`. Its name is the one value that `xtask` holds, because `mdhtml` was taken on npm. The build needs the target: `rustup target add wasm32-unknown-unknown`.

`cargo wasm` builds with the incremental `release` profile, leaving unchanged package files untouched. For publication, CI runs `cargo wasm --profile wasm`. This also runs Binaryen’s `wasm-opt -Oz` on the compiled module. The `wasm` profile is `dist` at `opt-level = "z"`, for size. `.cargo/config.toml` passes `--compress-relocations` to the linker for the wasm target only. Without it, the linker pads every function index in the code section to five bytes, and the module is about 6% larger. Native linkers reject the flag.

`node --test tests/wasm.mjs` runs Node's built-in test runner against the package in `wasm/pkg/`, through `mdhtml.js`. It checks rendering, `math` and `templates`, `renderInto`, and Unicode string transfer, including across memory growth. `renderInto` needs a DOM, which comes from the `linkedom` that `vp install` puts in `lite/`. After Rust changes, run `cargo wasm` before the test, because the test doesn't rebuild.

The Python binding uses public semantic model, encoder, writer and resolver APIs. Its dictionary projection is shared by Document inspection and encoder callbacks. Source-position inspection uses its separate trace serializers.

## Shared MDHTML core

`Document` is the shared semantic model. Panels, references and operations have explicit types; table cells, definitions, Figure bodies and operation operands contain blocks. MDHTML is its browser-readable import/encoding boundary. Source drafts, scanner tokens and rewrite traces remain separate from the semantic model. Importers and exporters share the Rust interpretation of raw payloads, metadata, plain text and references.

`Block::Plain` holds bare prose: text beside a list marker or footnote label, the contents of a pipe table cell, or a definition. It renders without a `p`. Explicit paragraphs keep their wrapper. A standalone image is a `Block::Paragraph` with a single `Inline::Image` child. Python reports such a paragraph as `image_block` for document inspection and render callbacks. The block parser recognizes math fences and whole-line formulas before inline parsing.

Public conversion names use `x2y`, with both representations explicit: `md2mdhtml`, `wiki2mdhtml`, `wiki2gfm` (Rust), `md2gfm`, `mdhtml2gfm`, `mdhtml2html`, `mdhtml2typst`, `mdhtml2pdf`, external `mdhtml2docx`, `md2dom`, and `mdhtml2dom`. Operations within a representation, including `blocks`, `rewrite`, and `fill_md`, keep ordinary verbs.

`src/write_md.rs` writes GitHub Markdown. It renders children once, even when the result determines whether to use Markdown delimiters or HTML tags. Rust's `mdhtml2gfm` imports symbolic MDHTML and resolves references. When starting with a `Document`, call `resolve::bake_document` before `render_gfm` or `document_chunk_ranges_structural` to resolve references. Without baking, these functions show the symbolic references as code.

`resolve::prepare_document` assigns numbers, formats the bibliography and resolves citations. It returns the reference index and adds warnings to `Document.diagnostics`. `ReferenceIndex::plan` supplies ordinary inline content and native-field instructions. Typst and DOCX use this plan without citation-specific logic. Static formats use `resolve::bake_document` to resolve the remaining cross-references too. Python retains an immutable native `Document` and projects values for each format. Bibliography records contain explicit citation-author text, optional year text and formatted block bodies. The parser does not infer bibliographic fields from prose.

`Document.frontmatter` retains the complete recognized fenced YAML. `Document::meta()` derives simple flat string pairs. Python's MDHTML result carries the same `frontmatter` and exposes a derived read-only `meta` mapping. Recognition and splitting live in `src/frontmatter.rs`; filling parses the selected payload with the existing string-preserving loader. Notebook metadata selection and merging remain notebook-specific.

The wikitext importer is a lower-level scanner in `src/wikitext.rs`. It emits the shared `Document` model directly, using the same block and inline types as the `md` parser. Balanced multiline templates, references, math, links, and the common literal-HTML subset are recognized without a source-rewriting prepass. Expansion-dependent islands are explicit raw `wikitext` carriers. A wikitext table that cannot lower structurally instead becomes visible document text, so recognized children such as templates and links remain available to downstream cleanup. Template resolution and article-content policy belong to downstream importers such as `wiki2dataset`, which clean the `Document` before serialization.

`src/chunk.rs` contains the historical textual Wikipedia chunker plus two parsed-block alternatives: the same hierarchical passes over safe top-level boundaries, and a local score-guided greedy picker. Their PyO3 results record each chunk's true starting boundary. `python/mdhtml/chunk.py` contains the shared experimental scorer; it counts visible rendered words and reports boundary and length components independently.

`document_chunk_ranges_structural` returns `(gfm, chunks)` from a `Document`. The writer records UTF-8 byte ranges for top-level blocks during GFM export. Footnote definitions remain in the output but outside the ranges. `document_chunks_structural` materializes the chunks. For stored Markdown, `md_chunk_ranges_structural` uses the source boundaries directly. Wikipedia stage 2 reads this source with `MathMode::Dollars` and uses offsets into the stored article, never into a new serialization.

## Docs

```python
from mdhtml.tools import gen_docs
gen_docs()
```

`gen_docs(check=True)` raises instead of writing when `docs/sample.html` is out of date; run it alongside the tests above.

## HTML tree

The optional `dom` feature enables fast5ever-backed import and finished HTML processing. For Markdown with embedded HTML, use `import::parse_md`. It parses the complete fragment before returning a `Document`. `import::from_mdhtml` imports symbolic MDHTML. Both keep URL values intact. `export_document` trusts its input, resolves references and renders HTML. It parses that output for highlighting, navigation ids, namespace prefixes and table layout. The direct `parse` path leaves embedded HTML opaque, even if you later call `export_document`. Wikitext import, source tools, reference baking and GFM export also work without `dom`. The browser binding uses `parse` and relies on the browser's HTML parser.

Non-Markdown syntax highlighting is an optional Python-layer adapter rather than a Rust dependency. The three code hooks run synchronously on the caller’s thread. PyO3 borrows the callbacks and propagates Python exceptions. With no callbacks, it detaches from Python during export. Python imports fastpylight lazily and passes its result through `HtmlExportOptions::hl_fn`; the base Rust crate therefore carries no fastpylight or tree-sitter code. Without the `hl` extra, `mdhtml2html` leaves those code blocks plain and reports a warning, while Markdown fences continue to use mdhtml's own highlighter.

`ops()` searches a mutable MDHTML DOM, including inert `template.content`. It returns live fast5ever nodes for source-specific cleanup. Exporters consume semantic Document values instead; `ops()` does not define their traversal or mutation policy.

## Render callbacks

`Document.mdhtml(callbacks=...)` uses the Rust encoder's child-first hook. Python receives the same semantic dictionaries as `Document.blocks`, plus the default rendered HTML. Returning None keeps the default; replacement HTML replaces that node. Operation operands are inert and are not traversed by callbacks. Image alt is plain text; Figure body and caption are independent structured fields. The bridge does not construct or transform a second tree, or add Figure snapshot fields.

## Template tokens

Configured delimiters are recognized by `src/template.rs`. The block parser isolates whole-line `auto` and `block` tokens; the inline scanner handles `auto` and `inline` tokens elsewhere. Source traces retain delimiter spelling and offsets. The semantic model contains `Operation { syntax, action, name, args, content }`, with inert block-capable operands and an optional selected operand index. MDHTML encodes operations as `template[data-op][data-name]` elements. Python's `TemplateDelimiter` calls the Rust constructor at creation and retains the validated delimiter. Both bindings use `check_templates` to reject duplicate openers.

## Source rewriting

The block parser records the source ranges of the text it keeps. A paragraph can span several lines. A heading, caption, definition term, definition or retained table cell contributes its own inline range. `inlines`, `rewrite` and `highlight_md` use those ranges rather than inferring prose from syntax highlighting. Code and block math stay opaque. Raw HTML blocks contribute only their template tokens.

`rewrite` accepts any block or inline type through the native `source_nodes` inventory. One block parse and its trace supply the nested blocks and inline collector, with uniform UTF-8 byte ranges; the PyO3 bridge reuses the inspection APIs' metadata serializers. Whole-line block ranges include container prefixes and the terminating newline. Template ownership comes from the parsed delimiter form: auto tokens belong to the inline collector, while explicit block-only tokens own opaque regions. No duplicate inventory needs reconciliation. Block and inline targets share the source-order replacement loop; replacing a parent suppresses its descendants. No replacement is reindented or serialized.

`parse_source` normalizes CR/LF and blanks recognized frontmatter lines once for rendering and every trace consumer. Original physical line positions remain intact; highlighting uses the recognized metadata extent without recognizing or masking it again. Trace-only parses do not finalize an unused semantic AST or parse prose for it.

`wrap_md` uses those same full-trace prose regions plus each paragraph's exact body range and canonical continuation prefix. This keeps attached IALs and leading link definitions outside the edit, preserves nested list/quote/footnote structure, and protects parsed inline atoms when choosing wrap points.

Before accepting a new line break, `wrap_md` asks `block::one_paragraph` whether the text still parses as a single paragraph. The check runs outside the original containers, so it also rejects lines that could close a fenced div or an HTML container. The paragraph can exceed the requested width.

Native offsets refer to normalized UTF-8 input. The Python wrapper maps them back to character offsets in the original string, including CRLF input, invokes callbacks in source order, and passes disjoint edits to `fastcore.tools.replace_spans`. `inlines` reports each construct as one contiguous source range. It does not require or imply a source-mapped semantic AST.

## Release

Publishing is handled by GitHub Actions in `.github/workflows/ci.yml` and is triggered by pushing a tag matching `v*`.

Release flow is: release first, then bump.

1. Confirm tests pass:

```bash
pytest -q
```

2. Confirm the release version in `Cargo.toml` (`[workspace.package].version`; every crate inherits it). `pyproject.toml` gets the Python package version from Cargo via `dynamic = ["version"]`.

3. Release:

```bash
ship-release
```

It tags `v<version>`, pushes branch and tag, then bumps `Cargo.toml`, refreshes the editable install, and pushes the bump to `main` without a tag.

No local build is required for release. A push to `main` runs the `lite`, `test` and `wasm` jobs. On a `v*` tag, CI also builds the wheels for Linux and macOS and the sdist, alongside `test`. Once `test` and those builds pass, it creates a GitHub Release and publishes to PyPI. It publishes `mdhtml-crate` to crates.io after `test` passes. After `test`, `wasm` and `lite` pass, it publishes both npm packages (`@answerdotai/mdhtml` from `wasm/pkg` and `mdhtml-lite` from `lite`) through npm's trusted publishing.

The `test` and `wasm` jobs cache compiled dependencies with `Swatinem/rust-cache`. The repository has no `Cargo.lock`. Each job creates one before the cache step. A new dependency version then changes the cache key.
