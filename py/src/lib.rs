use mdhtml::render::EncodeNode;
use mdhtml::{Diagnostic, Operation, Reference, TableEntry, frontmatter, import, write_md};
use resolve::{BakeOptions, CiteStyle, NumberHeadings, ReferenceIndex, ReferencePart, RefsMode};
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use pyo3::exceptions::{PyKeyError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::pybacked::PyBackedStr;
use pyo3::types::{IntoPyDict, PyDict};
use std::collections::HashMap;

use mdhtml::ast::{Attr, Block, Document, Inline};
use mdhtml::{BlockSpan, InlineData, InlineNode, MathMode, Options, SourceNode, TemplateDelimiter, TemplateForm, plain, render as render_document, resolve};

/// Set `key: value` pairs on a dict.
macro_rules! set { ($d:expr, $($key:ident: $value:expr),+) => { $($d.set_item(pyo3::intern!($d.py(), stringify!($key)), $value)?;)+ } }

/// A new dict of `key: value` pairs.
macro_rules! dict { ($py:expr, $($key:ident: $value:expr),+) => {{ let d = PyDict::new($py); set!(d, $($key: $value),+); d }} }

fn nodes<'py, T>(items: impl IntoIterator<Item = T>, node: impl FnMut(T) -> PyResult<Bound<'py, PyDict>>) -> PyResult<Vec<Bound<'py, PyDict>>> {
    items.into_iter().map(node).collect()
}

type TemplateArg = (String, String, String, Option<(String, String)>, String, Option<(String, String, String)>);

/// Frontmatter key/value pairs in source order.
type Meta = Vec<(String, String)>;

/// Immutable semantic document parsed from `md`, MediaWiki, or MDHTML, shared by all exporters.
#[pyclass(frozen, name = "Document", module = "mdhtml._native")]
struct PyDocument { doc: Document }

#[pymethods]
impl PyDocument {
    /// Parse canonical `mdhtml` into a `Document`, attaching optional `frontmatter` and `warnings`.
    #[staticmethod]
    #[pyo3(signature = (mdhtml, frontmatter="", warnings=None))]
    fn from_mdhtml(mdhtml: &str, frontmatter: &str, warnings: Option<Vec<String>>) -> Self {
        let mut doc = import::from_mdhtml(mdhtml);
        doc.frontmatter = frontmatter.into();
        doc.diagnostics.splice(0..0, warnings.unwrap_or_default().into_iter().map(|w| Diagnostic::warning("source", w)));
        Self { doc }
    }
    /// Top-level semantic block dicts in document order.
    #[getter]
    fn blocks<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDict>>> { block_nodes(py, &self.doc.blocks) }
    /// Mapping of footnote label to list of parsed block dicts.
    #[getter]
    fn footnotes<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let notes = PyDict::new(py);
        for note in &self.doc.footnotes { notes.set_item(&note.label, block_nodes(py, &note.blocks)?)?; }
        Ok(notes)
    }
    /// Raw leading YAML frontmatter string, or `''` when absent.
    #[getter]
    fn frontmatter(&self) -> &str { &self.doc.frontmatter }
    /// Leading frontmatter key/value metadata dict.
    #[getter]
    fn meta(&self) -> HashMap<String, String> { self.doc.meta().into_iter().collect() }
    /// Parse and resolution warning messages collected for this document.
    #[getter]
    fn warnings(&self) -> Vec<String> { self.doc.diagnostics.iter().map(ToString::to_string).collect() }
    /// Return a copy with URLs rewritten by `rewrite(url, is_image)` (return `None` to keep a URL unchanged).
    fn map_urls(&self, rewrite: &Bound<'_, PyAny>) -> PyResult<Self> {
        let mut doc = self.doc.clone();
        doc.map_urls(&mut |url, image| rewrite.call1((url, image))?.extract::<Option<String>>())?;
        Ok(Self { doc })
    }
    /// Build a `ReferenceIndex` for this document without mutating or baking it.
    #[pyo3(signature = (reftypes=None, number_headings=None, cite_style=None))]
    fn index(
        &self, reftypes: Option<HashMap<String, (String, String)>>, number_headings: Option<&Bound<'_, PyAny>>, cite_style: Option<&str>
    ) -> PyResult<PyReferenceIndex> {
        Ok(PyReferenceIndex {
            inner: ReferenceIndex::new(&self.doc, reftypes, parse_number_headings(number_headings)?, parse_cite_style(cite_style)?).map_err(vr)? })
    }
    /// Prepare numbers, citation text and bibliography layout; retain other references for native fields.
    #[pyo3(signature = (reftypes=None, number_headings=None, cite_style=None))]
    fn prepare(
        &self, reftypes: Option<HashMap<String, (String, String)>>, number_headings: Option<&Bound<'_, PyAny>>, cite_style: Option<&str>
    ) -> PyResult<(Self, PyReferenceIndex)> {
        let options =
            BakeOptions { reftypes, number_headings: parse_number_headings(number_headings)?, cite_style: parse_cite_style(cite_style)?, ..Default::default() };
        let mut doc = self.doc.clone();
        let inner = resolve::prepare_document(&mut doc, &options).map_err(vr)?;
        Ok((Self { doc }, PyReferenceIndex { inner }))
    }
    /// Return a new `Document` with cross-references, numbering, captions, and citations resolved in place (`refs` is `'resolve'`, `'ids'`, or `'lenient'`).
    #[pyo3(signature = (reftypes=None, number_headings=None, refs="resolve", links=true, cite_style=None))]
    fn bake(
        &self, py: Python<'_>, reftypes: Option<HashMap<String, (String, String)>>, number_headings: Option<&Bound<'_, PyAny>>, refs: &str, links: bool,
        cite_style: Option<&str>) -> PyResult<Self> {
        let options = BakeOptions { reftypes, number_headings: parse_number_headings(number_headings)?, refs: parse_refs(refs)?, links,
            cite_style: parse_cite_style(cite_style)? };
        let mut doc = self.doc.clone();
        py.detach(|| resolve::bake_document(&mut doc, &options)).map_err(vr)?;
        Ok(Self { doc })
    }
    /// Render this document to canonical MDHTML, optionally transforming nodes through `callbacks` keyed by node type.
    #[pyo3(signature = (callbacks=None))]
    fn mdhtml(&self, py: Python<'_>, callbacks: Option<&Bound<'_, PyDict>>) -> PyResult<String> {
        let Some(callbacks) = callbacks else { return Ok(canonical_mdhtml(&render_document(&self.doc))); };
        let error = RefCell::new(None);
        let hook = |node: EncodeNode<'_>, default: &str| -> Result<Option<String>, String> {
            let result = (|| -> PyResult<Option<String>> {
                let kind = match &node {
                    EncodeNode::Block(b) => block_kind(b), EncodeNode::Inline(i) => inline_kind(i), EncodeNode::Operation(..) => "operation"
                };
                let Some(callback) = callbacks.get_item(kind)? else { return Ok(None); };
                callback.call1((callback_node(py, node)?, default))?.extract()
            })();
            result.map_err(|e| { *error.borrow_mut() = Some(e); "Python callback raised".into() })
        };
        let result = mdhtml::render::encode_document_with(&self.doc, &hook, true);
        if let Some(error) = error.into_inner() { return Err(error); }
        result.map(|html| canonical_mdhtml(&html)).map_err(vr)
    }
    /// Serialize this document to `md` (or GitHub Markdown when `gfm=True`), passing through `raw` formats and rendering template operations via `tmpl`.
    #[pyo3(signature = (gfm=false, raw=None, tmpl=None))]
    fn markdown(&self, py: Python<'_>, gfm: bool, raw: Option<Vec<String>>, tmpl: Option<Bound<'_, PyAny>>) -> PyResult<String> {
        let error = RefCell::new(None);
        let render = |operation: &Operation, form: &str| -> Result<String, String> {
            let result = operation_node(py, operation, form).and_then(|node| tmpl.as_ref().unwrap().call1((node,))?.extract::<Option<String>>());
            result.map(Option::unwrap_or_default).map_err(|e| {
                *error.borrow_mut() = Some(e);
                "Python template renderer raised".into()
            })
        };
        let raw = raw.unwrap_or_else(|| vec!["md".into(), "gfm".into()]);
        let formats: Vec<_> = raw.iter().map(String::as_str).collect();
        let options = write_md::MarkdownOptions { gfm, raw: &formats, template: tmpl.as_ref().map(|_| &render as _) };
        let result = write_md::export_markdown(&self.doc, &options);
        if let Some(error) = error.into_inner() { return Err(error); }
        result.map_err(vr)
    }
}

/// Cross-reference, citation, and heading-numbering index computed from a `Document`.
#[pyclass(frozen, name = "ReferenceIndex", module = "mdhtml._native")]
struct PyReferenceIndex { inner: ReferenceIndex }

#[pymethods]
impl PyReferenceIndex {
    /// Active heading numbering scheme (`None`, `False`, scheme name, or `{lvlText: numFmt}` dict).
    #[getter]
    fn number_headings(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        Ok(match &self.inner.number_headings {
            None => py.None(),
            Some(NumberHeadings::Off) => false.into_pyobject(py)?.to_owned().into_any().unbind(),
            Some(NumberHeadings::Name(name)) => name.into_pyobject(py)?.into_any().unbind(),
            Some(NumberHeadings::Scheme(scheme)) => {
                let d = PyDict::new(py);
                for (text, format) in scheme { d.set_item(text, format)?; }
                d.into_any().unbind()
            }
        })
    }
    /// Mapping of reference type prefixes (such as `'sec'`, `'fig'`, `'tbl'`) to `(singular, plural)` labels.
    #[getter]
    fn reftypes(&self) -> HashMap<String, (String, String)> { self.inner.reftypes.clone() }
    /// Mapping of target ids to target metadata dicts (kind, title, number, text).
    #[getter]
    fn targets<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let targets = PyDict::new(py);
        for (id, target) in &self.inner.targets {
            let value = target_node(py, target)?;
            targets.set_item(id, value)?;
        }
        Ok(targets)
    }
    /// Validate a single `reference` dict against this index, raising `ValueError` on unresolved or invalid targets.
    fn validate(&self, reference: &Bound<'_, PyDict>) -> PyResult<()> { self.inner.validate(&reference_from_py(reference)?).map_err(vr) }
    /// Plan how a reference group `items` renders into inline nodes and native `reference_field` dicts.
    fn plan<'py>(&self, py: Python<'py>, items: Vec<Bound<'py, PyDict>>) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let items = items.iter().map(reference_from_py).collect::<PyResult<Vec<_>>>()?;
        let (parts, _) = self.inner.plan(&items, RefsMode::Resolve).map_err(vr)?;
        nodes(parts, |part| match part {
            ReferencePart::Content(inline) => inline_node(py, &inline),
            ReferencePart::Field { reference, target, prefix, variant, bare } => {
                let d = target_node(py, target)?;
                set!(d, type: "reference_field", target: &reference.target, prefix: prefix, variant: variant, bare: bare);
                Ok(d)
            }
        })
    }
    /// Resolved citation style (`'author-year'` or `'numeric'`).
    #[getter]
    fn cite_style(&self) -> &'static str { match self.inner.cite_style { CiteStyle::AuthorYear => "author-year", CiteStyle::Numeric => "numeric" } }
    /// A reference group resolved to inline nodes in `resolve` mode: plain text, or links with `links=True`.
    #[pyo3(signature = (items, links=false))]
    fn resolve<'py>(&self, py: Python<'py>, items: Vec<Bound<'py, PyDict>>, links: bool) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let items = items.iter().map(reference_from_py).collect::<PyResult<Vec<_>>>()?;
        let (inlines, _) = self.inner.resolve(&items, RefsMode::Resolve, links).map_err(vr)?;
        inline_nodes(py, &inlines)
    }
}

fn reference_from_py(node: &Bound<'_, PyDict>) -> PyResult<Reference> {
    let get = |key| node.get_item(key)?.ok_or_else(|| PyKeyError::new_err(key));
    Ok(Reference { target: get("target")?.extract()?, tokens: get("tokens")?.extract()?, prefix: get("prefix")?.extract()?, suffix: get("suffix")?.extract()? })
}

fn canonical_mdhtml(html: &str) -> String { mdhtml::fast5ever::parse_fragment(html, "body").to_html(mdhtml::fast5ever::DOCUMENT) }

/// The flat `meta` pairs of a leading frontmatter block, by the dialect's rule, without parsing the document: `[]` when it opens with none.
#[pyfunction]
fn frontmatter_meta(src: &str) -> Meta { frontmatter::extract(&src.replace("\r\n", "\n").replace('\r', "\n")).map(|(m, _)| m).unwrap_or_default() }

/// Split leading YAML frontmatter from `src`, returning `(payload, body)` with normalized `\n` line endings.
#[pyfunction]
fn split_frontmatter(src: &str) -> (String, String) {
    let source = src.replace("\r\n", "\n").replace('\r', "\n");
    let (payload, body) = frontmatter::split(&source);
    (payload.to_string(), body.to_string())
}

#[pyfunction]
#[pyo3(signature = (
    markdown, *, math = "brackets", bare_autolinks = true, implicit_figures = false, frontmatter = true, templates = None,
    max_block_depth = None, max_link_paren_depth = None
))]
fn parse_md(
    py: Python<'_>, markdown: &str, math: &str, bare_autolinks: bool, implicit_figures: bool, frontmatter: bool, templates: Option<Vec<TemplateArg>>,
    max_block_depth: Option<usize>, max_link_paren_depth: Option<usize>) -> PyResult<PyDocument> {
    let mut options =
        Options { math: parse_math_mode(math)?, bare_autolinks, implicit_figures, templates: parse_templates(templates)?, frontmatter, ..Options::default() };
    if let Some(depth) = max_block_depth { options.max_block_depth = depth; }
    if let Some(depth) = max_link_paren_depth { options.max_link_paren_depth = depth; }
    let doc = guard("parsing markdown", || py.detach(|| import::parse_md(markdown, &options)))?;
    Ok(PyDocument { doc })
}

#[pyfunction]
/// Render canonical MDHTML as deterministic `md` dialect source.
fn mdhtml2md(py: Python<'_>, mdhtml: &str) -> PyResult<String> { guard("rendering MDHTML as Markdown", || py.detach(|| mdhtml::mdhtml2md(mdhtml))) }

/// Reflow `markdown` paragraphs to `width` columns without altering non-prose blocks; `width=None` unwraps paragraphs onto single lines.
#[pyfunction]
#[pyo3(signature = (markdown, width=None))]
fn wrap_md(py: Python<'_>, markdown: &str, width: Option<usize>) -> PyResult<String> {
    if width == Some(0) { return Err(PyValueError::new_err("width must be positive")); }
    guard("wrapping Markdown", || py.detach(|| mdhtml::wrap_md(markdown, width)))
}

fn chunk_pairs(chunks: Vec<mdhtml::MdChunk>) -> Vec<(String, String)> { chunks.into_iter().map(|chunk| (chunk.md, chunk.start.as_str())).collect() }

#[pyfunction]
#[pyo3(signature = (markdown, target_words=700))]
fn md_chunks(py: Python<'_>, markdown: &str, target_words: usize) -> PyResult<Vec<(String, String)>> {
    if target_words == 0 { return Err(PyValueError::new_err("target_words must be positive")); }
    guard("chunking Markdown", || py.detach(|| mdhtml::md_chunks(markdown, target_words))).map(chunk_pairs)
}

#[pyfunction]
#[pyo3(signature = (markdown, target_words=700, length_scale=200))]
fn md_chunks_greedy(py: Python<'_>, markdown: &str, target_words: usize, length_scale: usize) -> PyResult<Vec<(String, String)>> {
    if target_words == 0 || length_scale == 0 { return Err(PyValueError::new_err("target_words and length_scale must be positive")); }
    guard("chunking Markdown", || py.detach(|| mdhtml::md_chunks_greedy(markdown, target_words, length_scale))).map(chunk_pairs)
}

#[pyfunction]
#[pyo3(signature = (markdown, target_words=700))]
fn md_chunks_structural(py: Python<'_>, markdown: &str, target_words: usize) -> PyResult<Vec<(String, String)>> {
    if target_words == 0 { return Err(PyValueError::new_err("target_words must be positive")); }
    guard("chunking Markdown", || py.detach(|| mdhtml::md_chunks_structural(markdown, target_words))).map(chunk_pairs)
}

#[pyfunction]
#[pyo3(signature = (markdown, target_words=700))]
fn md_chunks_structural_batch(py: Python<'_>, markdown: Vec<PyBackedStr>, target_words: usize) -> PyResult<Vec<Vec<(String, String)>>> {
    if target_words == 0 { return Err(PyValueError::new_err("target_words must be positive")); }
    guard("chunking Markdown", || {
        py.detach(move || markdown.into_iter().map(|source| chunk_pairs(mdhtml::md_chunks_structural(&source, target_words))).collect())
    })
}

/// Parse MediaWiki `wikitext` into an immutable semantic `Document`.
#[pyfunction]
fn parse_wiki(py: Python<'_>, wikitext: &str) -> PyResult<PyDocument> {
    Ok(PyDocument { doc: guard("parsing wikitext", || py.detach(|| mdhtml::parse_wikitext(wikitext)))? })
}

/// Run a panic-prone pure-Rust render step, converting any panic into a clean `RuntimeError` rather than aborting the interpreter or surfacing pyo3's `BaseException`-derived `PanicException`. The default panic hook still logs the panic location to stderr, which is what you want when reporting the bug.
fn guard<T>(what: &str, f: impl FnOnce() -> T) -> PyResult<T> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| PyRuntimeError::new_err(format!("internal error in mdhtml while {what} (this is a bug, please report it)")))
}

#[pyfunction]
#[pyo3(signature = (markdown, *, math = "brackets", implicit_figures = false, templates = None, nested = false))]
fn blocks<'py>(
    py: Python<'py>, markdown: &str, math: &str, implicit_figures: bool, templates: Option<Vec<TemplateArg>>, nested: bool
) -> PyResult<Vec<Bound<'py, PyDict>>> {
    let options =
        Options { math: parse_math_mode(math)?, implicit_figures, nested_spans: nested, templates: parse_templates(templates)?, ..Options::default() };
    let spans = guard("parsing markdown", || py.detach(|| mdhtml::block_spans(markdown, &options)))?;
    nodes(spans, |span| { let (start, end) = (span.start, span.end); block_span_node(py, span, start, end) })
}

fn block_span_node<'py>(py: Python<'py>, span: BlockSpan, start: usize, end: usize) -> PyResult<Bound<'py, PyDict>> {
    let d = dict!(py, type: span.kind, start: start, end: end, depth: span.depth);
    if let Some(attrs) = span.attrs { set!(d, attrs: attr_node(py, &attrs)?); }
    if let Some(info) = span.info { set!(d, info: info, info_has_attrs: span.info_has_attrs); }
    for (key, number) in [("fence_start", span.fence_start), ("title_line", span.panel_title), ("level", span.level.map(usize::from))] {
        if let Some(number) = number { d.set_item(key, number)?; }
    }
    for (key, text) in [
        ("lang", span.lang), ("text", span.text), ("id", span.id), ("caption", span.caption), ("url", span.url), ("title", span.title), ("body", span.body),
        ("name", span.token_name),
    ] { if let Some(text) = text { d.set_item(key, text)?; } }
    if let Some(panel) = span.panel { set!(d, panel: panel.pairs.into_py_dict(py)?, fence_end: span.fence_end); }
    if let Some(syntax) = span.syntax { set!(d, syntax: syntax, form: "block"); }
    if let Some(kind) = span.token_kind { set!(d, kind: kind.as_str(), inverted: kind.inverted()); }
    Ok(d)
}

/// Byte range of the trailing attribute group of `line`, or None: the group `strip_trailing_attr` would consume, as the dialect's own grammar judges it.
#[pyfunction]
fn trailing_attr_span(line: &str) -> Option<(usize, usize)> { mdhtml::trailing_attr_span(line) }

#[pyfunction]
#[pyo3(signature = (markdown, *, math = "brackets", bare_autolinks = true, templates = None))]
fn inlines<'py>(py: Python<'py>, markdown: &str, math: &str, bare_autolinks: bool, templates: Option<Vec<TemplateArg>>) -> PyResult<Vec<Bound<'py, PyDict>>> {
    let options = Options { math: parse_math_mode(math)?, bare_autolinks, templates: parse_templates(templates)?, ..Options::default() };
    nodes(guard("parsing markdown inlines", || py.detach(|| mdhtml::inlines(markdown, &options)))?, |node| inline_span_node(py, node, markdown))
}

#[pyfunction]
#[pyo3(signature = (markdown, *, math = "brackets", implicit_figures = false, templates = None))]
fn source_nodes<'py>(
    py: Python<'py>, markdown: &str, math: &str, implicit_figures: bool, templates: Option<Vec<TemplateArg>>) -> PyResult<Vec<Bound<'py, PyDict>>> {
    let options = Options { math: parse_math_mode(math)?, implicit_figures, templates: parse_templates(templates)?, ..Options::default() };
    nodes(guard("parsing markdown source nodes", || py.detach(|| mdhtml::source_nodes(markdown, &options)))?, |node| match node {
        SourceNode::Block { span, range } => block_span_node(py, span, range.start, range.end), SourceNode::Inline(node) => inline_span_node(py, node, markdown)
    })
}

fn inline_span_node<'py>(py: Python<'py>, node: InlineNode, markdown: &str) -> PyResult<Bound<'py, PyDict>> {
    let d = dict!(py, type: node.kind, start: node.range.start, end: node.range.end, depth: node.depth);
    match node.data {
        InlineData::None => {}
        InlineData::Link { reference, url, title, url_range, alt } => {
            let (url_start, url_end) = url_range.map(|r| (r.start, r.end)).unzip();
            set!(d, form: if reference { "reference" } else { "inline" }, url: url, title: title, url_start: url_start, url_end: url_end);
            if let Some(alt) = alt { set!(d, alt: alt); }
        }
        InlineData::Code { text } => { set!(d, text: text); }
        InlineData::Math { delimiter, tex } => { set!(d, delimiter: delimiter, display: matches!(delimiter, "\\[" | "$$"), tex: tex); }
        InlineData::Raw { format, text } => { set!(d, format: format, text: text); }
        InlineData::Attrs { id } => { set!(d, id: id); }
        InlineData::Xref { refs, tokens } => { set!(d, refs: nodes(&refs, |item| reference_node(py, item))?, tokens: tokens); }
        InlineData::Template { syntax, body, kind, name } => {
            set!(d, form: "inline", source: &markdown[node.range.clone()], syntax: syntax, body: body, kind: kind.as_str(), name: name, inverted: kind.inverted());
        }
        InlineData::FootnoteRef { label } => { set!(d, label: label); }
        InlineData::Autolink { url } => { set!(d, url: url); }
    }
    Ok(d)
}

// ---------------------------------------------------------------------------
// Shared exporter machinery (src/resolve.rs) bindings
// ---------------------------------------------------------------------------

fn vr(e: String) -> PyErr { PyValueError::new_err(e) }

fn schemes<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    for (name, scheme) in resolve::schemes() {
        let d = PyDict::new(py);
        for (lvl, fmt) in scheme { d.set_item(lvl, fmt)?; }
        out.set_item(name, d)?;
    }
    Ok(out)
}

fn reftypes<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    for (name, pair) in resolve::reftypes() { out.set_item(name, pair)?; }
    Ok(out)
}

#[pyfunction]
#[pyo3(signature = (func, xtra))]
fn math_js(func: Option<&str>, xtra: &str) -> String { resolve::math_js(func, xtra) }

/// Return the dialect stylesheet CSS for rendered MDHTML pages; set `preview=True` to include preview styles.
#[pyfunction]
#[pyo3(signature = (preview=false))]
fn dialect_css(preview: bool) -> String { resolve::dialect_css(preview) }

/// Return classed-span inner HTML highlighting `src` as the `md` dialect itself, matching `hl='spans'` theme scopes.
#[pyfunction]
#[pyo3(signature = (src, class_prefix="hl-"))]
fn highlight_md(src: &str, class_prefix: &str) -> String { mdhtml::highlight_md(src, class_prefix) }

/// Heading numbering per a `{lvlText: numFmt}` scheme (Word semantics): `bump` at each heading, then read its display or full-context number.
#[pyclass(subclass, module = "mdhtml._native")]
struct HeadingNums { inner: resolve::HeadingNums }

#[pymethods]
impl HeadingNums {
    #[new]
    fn new(scheme: &Bound<'_, PyAny>) -> PyResult<HeadingNums> {
        let inner = if let Ok(name) = scheme.extract::<&str>() { resolve::HeadingNums::named(name).map_err(vr)? } else {
            let items: Vec<(String, String)> =
                scheme.cast::<PyDict>()?.iter().map(|(k, v)| Ok((k.extract::<String>()?, v.extract::<String>()?))).collect::<PyResult<_>>()?;
            resolve::HeadingNums::new(items).map_err(vr)?
        };
        Ok(HeadingNums { inner })
    }

    /// The scheme as `(lvlText, numFmt)` pairs in level order.
    #[getter]
    fn scheme(&self) -> Vec<(String, String)> { self.inner.scheme.clone() }

    /// Current heading counter per level.
    #[getter]
    fn counts(&self) -> Vec<u32> { self.inner.counts.clone() }

    /// Advance level `lvl` (0-based), resetting deeper levels; returns the display number, or None beyond the scheme.
    fn bump(&mut self, lvl: usize) -> Option<String> { self.inner.bump(lvl) }

    /// The number as shown at a level-`lvl` heading.
    fn display(&self, lvl: usize) -> String { self.inner.display(lvl) }

    /// Word-style full context: ancestor displays concatenated, unless `lvl`'s own lvlText already includes them.
    fn full(&self, lvl: usize) -> String { self.inner.full(lvl) }
}

#[pymodule]
mod _native {
    use super::*;
    #[pymodule_export]
    use super::{
        HeadingNums, PyDocument, PyReferenceIndex, blocks, code_span, dialect_css, export_html, frontmatter_meta, highlight_md, inlines, math_js, md_chunks,
        md_chunks_greedy, md_chunks_structural, md_chunks_structural_batch, mdhtml2md, parse_md, parse_wiki, source_nodes, split_frontmatter,
        trailing_attr_span, wrap_md,
    };
    #[allow(non_upper_case_globals)] #[pymodule_export] const __version__: &str = env!("CARGO_PKG_VERSION");

    #[pymodule_init]
    fn init(m: &Bound<'_, PyModule>) -> PyResult<()> { m.add("SCHEMES", schemes(m.py())?)?; m.add("REFTYPES", reftypes(m.py())?) }
}

#[pyfunction]
fn code_span(text: &str) -> String { write_md::code_span(text) }

fn parse_math_mode(mode: &str) -> PyResult<MathMode> {
    match mode {
        "off" => Ok(MathMode::Off), "on" => Ok(MathMode::On), "brackets" => Ok(MathMode::Brackets), "dollars" => Ok(MathMode::Dollars),
        _ => Err(PyValueError::new_err("math must be 'off', 'on', 'brackets', or 'dollars'"))
    }
}

fn parse_templates(args: Option<Vec<TemplateArg>>) -> PyResult<Vec<TemplateDelimiter>> {
    let args = args.unwrap_or_default();
    let mut opens = std::collections::HashSet::new();
    args.into_iter().map(|(syntax, open, close, balance, form, sigils)| {
        if syntax.is_empty() { return Err(PyValueError::new_err("template syntax must not be empty")); }
        if open.is_empty() || close.is_empty() { return Err(PyValueError::new_err("template delimiters must not be empty")); }
        if !opens.insert(open.clone()) { return Err(PyValueError::new_err("each template opening delimiter must be unique")); }
        let balance = balance.map(|(a, b)| {
            let mut a = a.chars();
            let mut b = b.chars();
            match (a.next(), a.next(), b.next(), b.next()) {
                (Some(a), None, Some(b), None) if a != b => Ok((a, b)),
                _ => Err(PyValueError::new_err("template balance must be a pair of different single characters")),
            }
        }).transpose()?;
        let form = match form.as_str() {
            "auto" => TemplateForm::Auto, "inline" => TemplateForm::Inline, "block" => TemplateForm::Block,
            _ => { return Err(PyValueError::new_err("template form must be 'auto', 'inline', or 'block'")); }
        };
        Ok(TemplateDelimiter { syntax, open, close, balance, form, sigils })
    }).collect()
}

fn attr_node<'py>(py: Python<'py>, attrs: &Attr) -> PyResult<Bound<'py, PyDict>> {
    Ok(dict!(py, id: attrs.id.as_deref(), classes: &attrs.classes, pairs: &attrs.pairs))
}

fn semantic_attrs<'py>(py: Python<'py>, attrs: Option<&Attr>) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    if let Some(attrs) = attrs {
        if let Some(id) = &attrs.id { set!(d, id: id); }
        if !attrs.classes.is_empty() { set!(d, class: attrs.classes.join(" ")); }
        for (key, value) in &attrs.pairs { d.set_item(key, value)?; }
    }
    Ok(d)
}

fn number_node<'py>(py: Python<'py>, number: &Option<mdhtml::AssignedNumber>) -> PyResult<Option<Bound<'py, PyDict>>> {
    number.as_ref().map(|number| Ok(dict!(py, display: &number.display, reference: &number.reference, leaf: &number.leaf))).transpose()
}

fn target_node<'py>(py: Python<'py>, target: &resolve::Target) -> PyResult<Bound<'py, PyDict>> {
    Ok(dict!(py, kind: target.kind.as_str(), text: &target.text, number: number_node(py, &target.number)?, year: &target.year))
}

fn block_nodes<'py>(py: Python<'py>, blocks: &[Block]) -> PyResult<Vec<Bound<'py, PyDict>>> { nodes(blocks, |block| block_node(py, block)) }
fn inline_nodes<'py>(py: Python<'py>, inlines: &[Inline]) -> PyResult<Vec<Bound<'py, PyDict>>> { nodes(inlines, |inline| inline_node(py, inline)) }

fn block_kind(block: &Block) -> &'static str {
    match block {
        Block::Paragraph { .. } => "paragraph", Block::Plain { .. } => "plain", Block::Heading { .. } => "heading", Block::Panel(_) => "panel",
        Block::BlockQuote { .. } => "block_quote", Block::Div { .. } => "div", Block::Element { .. } => "element", Block::List { .. } => "list",
        Block::DefinitionList { .. } => "definition_list", Block::Bibliography { .. } => "bibliography", Block::Table { .. } => "table",
        Block::Figure { .. } => "figure", Block::CodeBlock { .. } => "code_block", Block::Script { .. } => "script_block", Block::Math { .. } => "math_block",
        Block::Raw { .. } => "raw_block", Block::Html { .. } => "html_block", Block::Operation(_) => "operation",
        Block::ThematicBreak { .. } => "thematic_break"
    }
}

fn inline_kind(item: &Inline) -> &'static str {
    match item {
        Inline::Text(_) => "text", Inline::Emph { .. } => "emph", Inline::Strong { .. } => "strong", Inline::Strike { .. } => "strike",
        Inline::Highlight { .. } => "highlight", Inline::Superscript { .. } => "superscript", Inline::Subscript { .. } => "subscript",
        Inline::Span { .. } => "span", Inline::Element { .. } => "element_inline", Inline::Code { .. } => "code", Inline::Link { .. } => "link",
        Inline::Image { .. } => "image", Inline::Math { .. } => "math_inline", Inline::Reference { .. } => "reference",
        Inline::FootnoteRef { .. } => "footnote_ref", Inline::Operation(_) => "operation", Inline::Raw { .. } => "raw_inline", Inline::Html(_) => "html_inline",
        Inline::SoftBreak => "soft_break", Inline::HardBreak => "hard_break"
    }
}

fn block_node<'py>(py: Python<'py>, block: &Block) -> PyResult<Bound<'py, PyDict>> {
    if let Block::Operation(operation) = block { return operation_node(py, operation, "block"); }
    let attributes = |attrs| semantic_attrs(py, Some(attrs));
    let d = dict!(py, attrs: semantic_attrs(py, block.attrs())?, form: "block");
    match block {
        Block::Paragraph { children, .. } | Block::Plain { children } => { set!(d, children: inline_nodes(py, children)?); }
        Block::Heading { level, children, number, .. } => { set!(d, level: level, children: inline_nodes(py, children)?, number: number_node(py, number)?); }
        Block::Panel(panel) => {
            let title =
                panel.title.as_ref().map(|title| Ok::<_, PyErr>(dict!(py, attrs: attributes(&title.attrs)?, children: inline_nodes(py, &title.children)?)));
            set!(d, kind: &panel.kind, label: panel.label(), disclosure: panel.disclosure.as_str(), title: title.transpose()?, body: block_nodes(py, &panel.body)?);
        }
        Block::BlockQuote { children, .. } | Block::Div { children, .. } => { set!(d, children: block_nodes(py, children)?); }
        Block::Element { tag, children, .. } => { set!(d, children: block_nodes(py, children)?, tag: tag); }
        Block::List { ordered, start, tight, items, .. } => {
            let items = nodes(items, |item| Ok(dict!(py, attrs: attributes(&item.attrs)?, checked: item.checked, blocks: block_nodes(py, &item.blocks)?)))?;
            set!(d, ordered: ordered, start: start, tight: tight, items: items);
        }
        Block::DefinitionList { items, .. } => {
            let items = nodes(items, |item| {
                let terms = nodes(&item.terms, |term| Ok(dict!(py, attrs: attributes(&term.attrs)?, children: inline_nodes(py, &term.inlines)?)))?;
                let definitions = item.definitions.iter().map(|blocks| block_nodes(py, blocks)).collect::<PyResult<Vec<_>>>()?;
                Ok(dict!(py, terms: terms, definitions: definitions))
            })?;
            set!(d, items: items);
        }
        Block::Bibliography { entries, .. } => {
            let entries = nodes(entries, |entry| {
                Ok(dict!(
                py, attrs: attributes(&entry.attrs)?, author: inline_nodes(py, &entry.author)?, year: &entry.year, body: block_nodes(py, &entry.body)?))
            })?;
            set!(d, entries: entries);
        }
        Block::Table { aligns, head, rows, foot, caption, number, .. } => {
            let columns = mdhtml::ast::table_columns(aligns, head, rows, foot);
            let entries = |entries| table_nodes(py, entries, columns);
            set!(d, columns: columns, aligns: aligns.iter().map(ToString::to_string).collect::<Vec<_>>(), head: entries(head)?, rows: entries(rows)?,
                foot: entries(foot)?, caption: inline_nodes(py, caption)?, caption_text: plain(caption), number: number_node(py, number)?);
        }
        Block::Figure { body, caption, number, .. } => {
            set!(d, body: block_nodes(py, body)?, caption: inline_nodes(py, caption)?, caption_text: plain(caption), number: number_node(py, number)?);
        }
        Block::CodeBlock { lang, text, .. } => { set!(d, text: text, lang: lang); }
        Block::Script { lang, text } => { set!(d, text: text, lang: lang); }
        Block::Math { tex, number, .. } => { set!(d, tex: tex, number: number_node(py, number)?); }
        Block::Raw { format, text } => { set!(d, format: format, text: text); }
        Block::Html { raw } => { set!(d, raw: raw); }
        Block::ThematicBreak { .. } | Block::Operation(_) => {}
    }
    set!(d, type: block_kind(block));
    Ok(d)
}

fn table_nodes<'py>(py: Python<'py>, entries: &[TableEntry], columns: usize) -> PyResult<Vec<Bound<'py, PyDict>>> {
    nodes(entries, |entry| match entry {
        TableEntry::Operation(op) => callback_node(py, EncodeNode::Operation(op, "row", Some(columns))),
        TableEntry::Row(row) => {
            let cells = nodes(&row.cells, |cell| {
                Ok(dict!(
                py, attrs: semantic_attrs(py, Some(&cell.attrs))?, align: cell.align.to_string(), content: block_nodes(py, &cell.content)?))
            })?;
            Ok(dict!(py, type: "row", attrs: semantic_attrs(py, Some(&row.attrs))?, cells: cells))
        }
    })
}

fn inline_node<'py>(py: Python<'py>, item: &Inline) -> PyResult<Bound<'py, PyDict>> {
    if let Inline::Operation(operation) = item { return operation_node(py, operation, "inline"); }
    let d = dict!(py, attrs: semantic_attrs(py, item.attrs())?, form: "inline");
    if let Some(children) = item.children() { set!(d, children: inline_nodes(py, children)?); }
    match item {
        Inline::Text(text) => { set!(d, text: text); } Inline::Element { tag, .. } => { set!(d, tag: tag); }
        Inline::Code { text, .. } => { set!(d, text: text); } Inline::Link { url, title, .. } => { set!(d, url: url, title: title); }
        Inline::Image { alt, url, title, .. } => { set!(d, alt: alt, url: url, title: title); }
        Inline::Math { display, tex, .. } => { set!(d, display: display, tex: tex); }
        Inline::Reference { items, .. } => { set!(d, items: nodes(items, |item| reference_node(py, item))?); }
        Inline::FootnoteRef { label } => { set!(d, label: label); } Inline::Raw { format, text } => { set!(d, format: format, text: text); }
        Inline::Html(raw) => { set!(d, raw: raw); } _ => {}
    }
    set!(d, type: inline_kind(item));
    Ok(d)
}

fn reference_node<'py>(py: Python<'py>, item: &Reference) -> PyResult<Bound<'py, PyDict>> {
    Ok(dict!(py, target: &item.target, tokens: &item.tokens, prefix: &item.prefix, suffix: &item.suffix))
}

fn operation_node<'py>(py: Python<'py>, op: &Operation, form: &str) -> PyResult<Bound<'py, PyDict>> {
    let args = nodes(&op.args, |arg| Ok(dict!(py, name: &arg.name, content: block_nodes(py, &arg.content)?)))?;
    Ok(
        dict!(py, type: "operation", form: form, attrs: PyDict::new(py), syntax: &op.syntax, action: &op.action, name: &op.name, content: op.content, args: args),
    )
}

fn callback_node<'py>(py: Python<'py>, node: EncodeNode<'_>) -> PyResult<Bound<'py, PyDict>> {
    match node {
        EncodeNode::Block(block) => block_node(py, block),
        EncodeNode::Inline(inline) => inline_node(py, inline),
        EncodeNode::Operation(op, form, columns) => {
            let value = operation_node(py, op, form)?;
            if let Some(columns) = columns { set!(value, columns: columns); }
            Ok(value)
        }
    }
}

// ---------------------------------------------------------------------------
// HTML exporter (src/export_html.rs) binding
// ---------------------------------------------------------------------------

fn parse_cite_style(value: Option<&str>) -> PyResult<Option<CiteStyle>> { value.map(|name| CiteStyle::parse(name).map_err(vr)).transpose() }

fn parse_number_headings(value: Option<&Bound<'_, PyAny>>) -> PyResult<Option<NumberHeadings>> {
    use resolve::NumberHeadings;
    Ok(match value {
        None => None,
        Some(o) if o.is_none() => None,
        Some(o) if o.extract::<bool>().is_ok_and(|b| !b) => Some(NumberHeadings::Off),
        Some(o) => Some(match o.extract::<String>() {
            Ok(name) => NumberHeadings::Name(name),
            Err(_) => NumberHeadings::Scheme(o.cast::<PyDict>()?.iter().map(|(k, v)| Ok((k.extract()?, v.extract()?))).collect::<PyResult<_>>()?),
        }),
    })
}

fn parse_refs(refs: &str) -> PyResult<RefsMode> {
    match refs {
        "resolve" => Ok(RefsMode::Resolve), "ids" => Ok(RefsMode::Ids), "lenient" => Ok(RefsMode::Lenient),
        _ => Err(PyValueError::new_err(format!("unknown refs mode {refs:?}")))
    }
}

#[pyfunction]
#[pyo3(signature = (document, reftypes, number_headings, hl, toc, refs, id_prefix, fn_salt, hl_lang, code_wrap, hl_fn, auto_ids, gh_ids, cite_style))]
fn export_html(
    py: Python<'_>, document: &PyDocument, reftypes: Option<HashMap<String, (String, String)>>, number_headings: Option<&Bound<'_, PyAny>>, hl: Option<&str>,
    toc: bool, refs: &str, id_prefix: &str, fn_salt: &str, hl_lang: Option<Py<PyAny>>, code_wrap: Option<Py<PyAny>>, hl_fn: Option<Py<PyAny>>, auto_ids: bool,
    gh_ids: bool, cite_style: Option<&str>) -> PyResult<(String, Vec<String>)> {
    use mdhtml::export_html::{HlMode, HtmlExportOptions};
    let number_headings = parse_number_headings(number_headings)?;
    let hook_err: Mutex<Option<PyErr>> = Mutex::new(None);
    let stash = |e: PyErr| -> String { *hook_err.lock().unwrap() = Some(e); "python hook raised".to_string() };
    let hl_lang_c = hl_lang.as_ref().map(|f| {
        move |text: &str, lang: Option<&str>| -> Result<Option<String>, String> {
            Python::attach(|py| f.bind(py).call1((text, lang))?.extract()).map_err(stash)
        }
    });
    let code_wrap_c = code_wrap.as_ref().map(|f| {
        move |html: &str, lang: Option<&str>, text: &str| -> Result<Option<String>, String> {
            Python::attach(|py| f.bind(py).call1((html, lang, text))?.extract()).map_err(stash)
        }
    });
    let hl_fn_c = hl_fn.as_ref().map(|f| {
        move |text: &str, lang: &str, _mode: HlMode| -> Result<Option<String>, String> {
            Python::attach(|py| f.bind(py).call1((text, lang))?.extract()).map_err(stash)
        }
    });
    let opts = HtmlExportOptions { reftypes, number_headings, hl: match hl {
        None => None, Some("spans") => Some(HlMode::Spans), Some(_) => Some(HlMode::Api)
    }, toc, refs: parse_refs(refs)?, id_prefix: id_prefix.to_string(), fn_salt: fn_salt.to_string(), hl_lang: hl_lang_c.as_ref().map(|c| c as _),
        code_wrap: code_wrap_c.as_ref().map(|c| c as _), hl_fn: hl_fn_c.as_ref().map(|c| c as _), auto_ids, gh_ids, cite_style: parse_cite_style(cite_style)? };
    let result = if hl_lang.is_none() && code_wrap.is_none() && hl_fn.is_none() {
        py.detach(|| mdhtml::export_html::export_document(&document.doc, &opts))
    } else { mdhtml::export_html::export_document(&document.doc, &opts) };
    if let Some(e) = hook_err.into_inner().unwrap() { return Err(e); }
    result.map_err(vr)
}
