# Development

## Prerequisites

- Latest stable Rust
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
cargo test -p mdhtml-crate --no-default-features
pytest -q
cargo wasm
node --test tests/wasm.mjs
chkstyle python/mdhtml tests
```

The Python tests in `tests/` exercise the built native extension and the fast5ever boundary. Rust integration tests cover diagnostics, semantic import and GFM output.

## Layout

The repository is a Cargo workspace with one published crate and one binding crate per consumer. `src/` is the `mdhtml-crate` library: the parser, the `Document` model, the renderers, and the exporters, with no knowledge of any host language. The binding crates are never published to crates.io. The version lives once, in `[workspace.package]` of the root `Cargo.toml`, and every member inherits it.

`py/` is `mdhtml-py`, the PyO3 glue that `python/mdhtml/` imports as `mdhtml._native`. The build uses `manifest-path` in `pyproject.toml`.

`wasm/mdhtml.js` loads `mdhtml-wasm` without the Rust `dom` feature. Its default export, `init`, supplies the module's host functions. Each synchronous `md2mdhtml`, `fillMd` or `previewMd` call keeps the options and data in JavaScript. Rust reads selected properties and list items through those functions. Strings cross as UTF-8 through buffers from `alloc`. The module's `run` entry point sends warnings followed by the result or an error message. The loader throws a `RangeError` for invalid options.

`renderInto` compares each top-level node's HTML with the previous render for that element. The page can highlight or typeset the inserted nodes without changing that comparison. The browser parses the MDHTML for insertion.

`xtask/` builds the npm package `@answerdotai/mdhtml`. `cargo wasm`, a Cargo alias for it, builds `mdhtml-wasm` for `wasm32-unknown-unknown` and writes the package into the ignored `wasm/pkg/`: the module, `mdhtml.js`, `package.json` and a copy of `README.md`. `xtask` generates `package.json` on each run. Its version comes from `[workspace.package]` in `Cargo.toml`, and its description, licence, repository and README from `[project]` in `pyproject.toml`. Its name is the one value that `xtask` holds, because `mdhtml` was taken on npm. The build needs the target: `rustup target add wasm32-unknown-unknown`.

`cargo wasm` builds with the incremental `release` profile, leaving unchanged package files untouched. For publication, CI runs `cargo wasm --profile wasm`. This also runs Binaryen’s `wasm-opt -Oz` on the compiled module. The `wasm` profile is `dist` at `opt-level = "z"`, for size. `.cargo/config.toml` passes `--compress-relocations` to the linker for the wasm target only. Without it, the linker pads every function index in the code section to five bytes, and the module is about 6% larger. Native linkers reject the flag.

`node --test tests/wasm.mjs` runs Node's built-in tests against the package in `wasm/pkg/` through `mdhtml.js`. It checks rendering, recalculation with nested fields and warnings, option validation and Unicode transfer across memory growth. `renderInto` uses the DOM from `linkedom`, installed by `vp install` in `lite/`. Run `cargo wasm` after changing Rust or JavaScript. The tests do not rebuild the package.

The Python binding uses public semantic model, encoder, writer and resolver APIs. Its dictionary projection is shared by Document inspection and encoder callbacks. Source-position inspection uses its separate trace serializers.

## Shared MDHTML core

`Document` is the shared semantic model. Panels, references and operations have explicit types; table cells, definitions, Figure bodies and operation operands contain blocks. MDHTML is its browser-readable import/encoding boundary. Source drafts, scanner tokens and rewrite traces remain separate from the semantic model. Importers and exporters share the Rust interpretation of raw payloads, metadata, plain text and references.

`Block::Plain` holds bare prose: text beside a list marker or footnote label, the contents of a pipe table cell, or a definition. It renders without a `p`. Explicit paragraphs keep their wrapper. A standalone image is a `Block::Paragraph` with a single `Inline::Image` child. Python reports such a paragraph as `image_block` for document inspection and render callbacks. The block parser recognizes math fences and whole-line formulas before inline parsing.

Pipe tables, list-tables and imported HTML tables use `Block::Table`. `table_layout` computes the column count and each cell’s position and spans without allocating a grid. Missing or invalid spans count as one. Use `table_columns` for the count alone. `TableCellData.header` distinguishes `th` from `td`. Membership in `head` determines which rows repeat. The source trace describes a list-table as a fenced div containing lists.

Public conversion names use `x2y`, with both representations explicit: `md2mdhtml`, `wiki2mdhtml`, `wiki2gfm` (Rust), `md2gfm`, `mdhtml2gfm`, `mdhtml2html`, `mdhtml2typst`, `mdhtml2pdf`, external `mdhtml2docx`, `md2dom`, and `mdhtml2dom`. Operations within a representation, including `blocks`, `rewrite`, and `fill_md`, keep ordinary verbs.

`src/write_md.rs` writes GitHub Markdown. It renders children once, even when the result determines whether to use Markdown delimiters or HTML tags. Rust's `mdhtml2gfm` imports symbolic MDHTML and resolves references. When starting with a `Document`, call `resolve::bake_document` before `render_gfm` or `document_chunk_ranges_structural` to resolve references. Without baking, these functions show the symbolic references as code.

`resolve::prepare_document` assigns numbers, formats the bibliography and resolves citations. It returns the reference index and adds warnings to `Document.diagnostics`. `ReferenceIndex::plan` supplies ordinary inline content and native-field instructions. Typst and DOCX project blocks and footnotes via `ReferenceIndex.blocks`/`footnotes` without citation-specific logic. Static formats use `resolve::bake_document` to resolve the remaining cross-references too. Python retains an immutable native `Document` and projects values for each format. Bibliography records contain explicit citation-author text, optional year text and formatted block bodies. The parser does not infer bibliographic fields from prose.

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

Rust’s `parse` and the WASM binding build inline elements and Markdown-enabled block containers directly. `parse_spanned` returns one source slice per top-level block, including both tags of a Markdown-enabled container. Raw HTML blocks stay opaque. `export_html::export_document` resolves references, prepares heading ids, links and navigation, then renders the document with table layout and code highlighting. Neither parsing Markdown nor exporting a `Document` requires the `dom` feature.

The `dom` feature enables fast5ever-backed import. Rust’s `import::parse_md` and Python’s `parse_md` import each raw HTML block separately. Comments stay intact. A fragment can yield several blocks, footnotes and diagnostics. Markdown elsewhere in the document never goes through HTML serialization and reimport. Use `import::from_mdhtml` for a complete symbolic MDHTML fragment. `export_html::export_html` combines that import with finished HTML export.

The Python adapter imports fastpylight lazily. It passes inner spans from `highlighted_inner` or UTF-16 token ranges from `highlight_ranges` through `HtmlExportOptions::hl_fn`. The Rust renderer supplies the surrounding tags and calls `code_wrap` with the finished block. Without the `hl` extra or a custom highlighter, `mdhtml2html` leaves non-Markdown code plain and warns. Markdown fences use mdhtml’s own highlighter. The code hooks run synchronously on the caller’s thread. PyO3 borrows the callbacks and propagates Python exceptions. With no callbacks, it detaches from Python during export.

`ops()` searches a mutable MDHTML DOM, including inert `template.content`. It returns live fast5ever nodes for source-specific cleanup. Exporters consume semantic Document values instead; `ops()` does not define their traversal or mutation policy.

## Render callbacks

`Document.mdhtml(callbacks=...)` and `mdhtml2html(..., callbacks=...)` use the same child-first Rust encoder. The shared hook receives a third argument, `in_link`, which Python exposes in the callback node. Python receives the semantic dictionary and the node's default markup. Returning `None` keeps the default. Replacements pass through verbatim, without HTML parsing or further processing. Operation operands are inert. Image alt is plain text. Figure bodies and captions are independent structured fields.

## Template tokens

Configured delimiters are recognized by `src/template.rs`. The block parser isolates whole-line `auto` and `block` tokens; the inline scanner handles `auto` and `inline` tokens elsewhere. Source traces retain delimiter spelling and offsets. The semantic model contains `Operation { syntax, action, name, args, content }`, with inert block-capable operands and an optional selected operand index. MDHTML encodes operations as `template[data-op][data-name]` elements. Python's `TemplateDelimiter` calls the Rust constructor at creation and retains the validated delimiter. Both bindings use `check_templates` to reject duplicate openers.

`template_tokens(src, options)` reads one source trace. Each `TemplateSpan` records the exact UTF-8 byte range to replace, the extent to omit for a section marker, its placement (`inline`, `block` or `row`) and its source group. Compare groups within a single parse. See [Filling sections](docs/DIALECT.md#filling-sections) for the scope rules.

`mdhtml::fill::fill_md` pairs section markers in source order and writes Markdown. Each binding implements `FillValue` to look up keys and iterate lists without copying the input into a Rust value tree. The `filled` formatter receives the original value. The result includes warnings and the top-level keys used. Python's `mdhtml.fill` handles strict mode, unused keys, YAML, notebook selection and code execution.

`mdhtml::fill::preview_md` also records the name and starting byte of each substitution and included section. The parser uses these positions to label nearby text with spans. Only the MDHTML output contains the annotations. Neither binding needs a DOM to locate fields.

## Source rewriting

The block parser records the source ranges of the text it keeps. A paragraph can span several lines. A heading, caption, definition term, definition or retained table cell contributes its own inline range. `inlines`, `rewrite` and `highlight_md` use those ranges rather than inferring prose from syntax highlighting. Code and block math stay opaque. Raw HTML blocks contribute only their template tokens.

`rewrite` visits the block and inline nodes from `source_nodes` in source order. Each node has a UTF-8 byte range. PyO3 uses the same metadata as `blocks` and `inlines`. Block ranges include container prefixes and the terminating newline. The parser records each standalone template token once. For rewriting, an `auto` token covers its exact spelling and a `block` token covers its whole line, including when the marker appears between table rows. Replacing a parent skips its descendants. `rewrite` inserts replacements without reindenting or serializing them.

The block parser and its trace consumers share one `Source` per input. It records each physical line and its starting byte offset. Parsing starts after any frontmatter, preserving the original line numbers. Highlighting reuses the frontmatter slice. Trace-only parses skip semantic document construction.

`wrap_md(src, width, options)` uses the same options for block and inline parsing. It reflows each paragraph within its source range, using the container's continuation prefix. It splits words at whitespace outside inline atoms and keeps paragraphs containing multiline atoms unchanged.

Before accepting a new line break, `wrap_md` asks `block::one_paragraph` whether the text still parses as a single paragraph. The check runs outside the original containers, so it also rejects lines that could close a fenced div or an HTML container. The paragraph can exceed the requested width.

Rust spans use UTF-8 byte offsets into the original input, including CRLF line endings. PyO3 converts them to Python character offsets for non-ASCII input in `inlines`, `template_tokens`, and `source_nodes`, filtering requested `kinds` before building offsets or node dicts so `rewrite` stays concise in Python over `fastcore.tools.replace_spans`. `inlines` reports each construct as one contiguous source range without requiring a source-mapped semantic AST.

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
