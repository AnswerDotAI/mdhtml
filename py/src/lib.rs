use mdhtml::render::EncodeNode;
use mdhtml::{Diagnostic, Operation, Reference, TableEntry, frontmatter, import, write_md};
use resolve::{BakeOptions, CiteStyle, NumberHeadings, ReferenceIndex, ReferencePart, RefsMode, TargetKind};
use std::cell::RefCell;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};

use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::pybacked::PyBackedStr;
use pyo3::types::{IntoPyDict, PyDict, PyList};
use std::collections::{HashMap, HashSet};

use mdhtml::ast::{Attr, Block, Document, Footnote, Inline};
use mdhtml::{
    BlockData, BlockSpan, Fence, InlineData, InlineNode, Options, SourceNode, TemplateDelimiter, TemplateToken, plain, render as render_document, resolve,
};

/// Set `key: value` pairs on a dict.
macro_rules! set { ($d:expr, $($key:ident: $value:expr),+) => { $($d.set_item(pyo3::intern!($d.py(), stringify!($key)), $value)?;)+ } }

/// A new dict of `key: value` pairs.
macro_rules! dict { ($py:expr, $($key:ident: $value:expr),+) => {{ let d = PyDict::new($py); set!(d, $($key: $value),+); d }} }

fn nodes<'py, T>(items: impl IntoIterator<Item = T>, node: impl FnMut(T) -> PyResult<Bound<'py, PyDict>>) -> PyResult<Vec<Bound<'py, PyDict>>> {
    items.into_iter().map(node).collect()
}

#[derive(Clone)]
#[pyclass(frozen, from_py_object)]
struct TemplateArg(TemplateDelimiter);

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
    fn blocks<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDict>>> { NodeExport::raw(py).blocks(&self.doc.blocks) }
    /// Mapping of footnote label to list of parsed block dicts.
    #[getter]
    fn footnotes<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> { NodeExport::raw(py).footnotes(&self.doc.footnotes) }
    /// Raw leading YAML frontmatter string, or `''` when absent.
    #[getter]
    fn frontmatter(&self) -> &str { &self.doc.frontmatter }
    /// Read-only leading frontmatter key/value metadata mapping in source order.
    #[getter]
    fn meta<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let d = self.doc.meta().into_py_dict(py)?;
        py.import(pyo3::intern!(py, "types"))?.getattr(pyo3::intern!(py, "MappingProxyType"))?.call1((d,))
    }
    /// Parse and resolution warning messages collected for this document.
    #[getter]
    fn warnings(&self) -> Vec<String> { self.doc.diagnostics.iter().map(ToString::to_string).collect() }
    /// Return a copy with URLs rewritten by `rewrite(url, is_image)` (return `None` to keep a URL unchanged).
    fn map_urls(&self, rewrite: &Bound<'_, PyAny>) -> PyResult<Self> {
        let mut doc = self.doc.clone();
        doc.map_urls(&mut |url, image| rewrite.call1((url, image))?.extract::<Option<String>>())?;
        Ok(Self { doc })
    }
    /// Return a copy with plain text replaced by `rewrite(text)` before numbering, heading ids and navigation. Return `None` to keep a text run.
    fn map_text(&self, rewrite: &Bound<'_, PyAny>) -> PyResult<Self> {
        let mut doc = self.doc.clone();
        doc.map_text(&mut |text| rewrite.call1((text,))?.extract::<Option<String>>())?;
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
    /// Render this document to MDHTML. Replacements from `callbacks` are inserted verbatim.
    #[pyo3(signature = (callbacks=None))]
    fn mdhtml(&self, py: Python<'_>, callbacks: Option<&Bound<'_, PyDict>>) -> PyResult<String> {
        let Some(callbacks) = callbacks else { return Ok(render_document(&self.doc)); };
        let error = RefCell::new(None);
        let hook = |node: EncodeNode<'_>, default: &str| {
            py_callback(py, callbacks, node, default, None).map_err(|e| {
                *error.borrow_mut() = Some(e);
                "Python callback raised".into()
            })
        };
        let result = mdhtml::render::encode_document_with(&self.doc, &hook, true);
        if let Some(error) = error.into_inner() { return Err(error); }
        result.map_err(vr)
    }
    /// Write this prepared document as GitHub Markdown, passing through `raw` formats and rendering template operations via `tmpl`.
    #[pyo3(signature = (*, raw=None, tmpl=None))]
    fn gfm(&self, py: Python<'_>, raw: Option<Vec<String>>, tmpl: Option<Bound<'_, PyAny>>) -> PyResult<String> {
        let error = RefCell::new(None);
        let render = |operation: &Operation, form: &str| -> Result<String, String> {
            let result =
                NodeExport::raw(py).operation(operation, form, None).and_then(|node| tmpl.as_ref().unwrap().call1((node,))?.extract::<Option<String>>());
            result.map(Option::unwrap_or_default).map_err(|e| {
                *error.borrow_mut() = Some(e);
                "Python template renderer raised".into()
            })
        };
        let raw = raw.unwrap_or_else(|| vec!["md".into(), "gfm".into()]);
        let formats: Vec<_> = raw.iter().map(String::as_str).collect();
        let options = write_md::GfmOptions { raw: &formats, template: tmpl.as_ref().map(|_| &render as _) };
        let result = write_md::export_gfm(&self.doc, &options);
        if let Some(error) = error.into_inner() { return Err(error); }
        result.map_err(vr)
    }
}

/// Cross-reference, citation, and heading-numbering index computed from a `Document`.
#[pyclass(frozen, name = "ReferenceIndex", module = "mdhtml._native")]
struct PyReferenceIndex { inner: ReferenceIndex }

#[pymethods]
impl PyReferenceIndex {
    /// Resolved heading numbering: `None` if unset, `False` if disabled, or `(lvlText, numFmt)` pairs in level order.
    #[getter]
    fn number_headings(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        Ok(match &self.inner.number_headings {
            None => py.None(), Some(NumberHeadings::Off) => false.into_pyobject(py)?.to_owned().into_any().unbind(),
            Some(NumberHeadings::Scheme(scheme)) => scheme.into_pyobject(py)?.into_any().unbind()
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
    /// Top-level semantic block dicts for `document`, with references expanded into inline nodes and native `reference_field` dicts.
    #[pyo3(signature = (document, external_numbering=false))]
    fn blocks<'py>(&self, py: Python<'py>, document: &PyDocument, external_numbering: bool) -> PyResult<Vec<Bound<'py, PyDict>>> {
        NodeExport { py, plan: Some((&self.inner, external_numbering)) }.blocks(&document.doc.blocks)
    }
    /// Footnote block dicts for `document`, with references expanded into inline nodes and native `reference_field` dicts.
    #[pyo3(signature = (document, external_numbering=false))]
    fn footnotes<'py>(&self, py: Python<'py>, document: &PyDocument, external_numbering: bool) -> PyResult<Bound<'py, PyDict>> {
        NodeExport { py, plan: Some((&self.inner, external_numbering)) }.footnotes(&document.doc.footnotes)
    }
    /// Resolved citation style (`'author-year'` or `'numeric'`).
    #[getter]
    fn cite_style(&self) -> &'static str { match self.inner.cite_style { CiteStyle::AuthorYear => "author-year", CiteStyle::Numeric => "numeric" } }
}

/// The flat `meta` pairs of a leading frontmatter block, by the dialect's rule, without parsing the document: `[]` when it opens with none.
#[pyfunction]
fn frontmatter_meta(src: &str) -> Meta { frontmatter::meta(src) }

/// Split leading YAML frontmatter from `src`, returning `(payload, body)` with normalized `\n` line endings.
#[pyfunction]
fn split_frontmatter(src: &str) -> (String, String) {
    let (payload, body) = frontmatter::split(src);
    let norm = |s: &str| if s.contains('\r') { s.replace("\r\n", "\n").replace('\r', "\n") } else { s.to_string() };
    (norm(payload), norm(body))
}

fn parse_options(
    math: &str, bare_autolinks: bool, implicit_figures: bool, frontmatter: bool, templates: Option<&Bound<'_, PyAny>>, max_block_depth: Option<usize>,
    max_link_paren_depth: Option<usize>) -> PyResult<Options> {
    let mut options = Options { bare_autolinks, implicit_figures, frontmatter, ..source_options(math, templates)? };
    if let Some(depth) = max_block_depth { options.max_block_depth = depth; }
    if let Some(depth) = max_link_paren_depth { options.max_link_paren_depth = depth; }
    Ok(options)
}

#[pyfunction]
#[pyo3(signature = (
    markdown, *, math = "brackets", bare_autolinks = true, implicit_figures = false, frontmatter = true, templates = None,
    max_block_depth = None, max_link_paren_depth = None
))]
fn parse_md(
    py: Python<'_>, markdown: &str, math: &str, bare_autolinks: bool, implicit_figures: bool, frontmatter: bool, templates: Option<&Bound<'_, PyAny>>,
    max_block_depth: Option<usize>, max_link_paren_depth: Option<usize>) -> PyResult<PyDocument> {
    let options = parse_options(math, bare_autolinks, implicit_figures, frontmatter, templates, max_block_depth, max_link_paren_depth)?;
    let doc = guard(py, "parsing markdown", || import::parse_md(markdown, &options))?;
    Ok(PyDocument { doc })
}

#[pyfunction]
#[pyo3(signature = (
    markdown, width=None, *, math = "brackets", bare_autolinks = true, implicit_figures = false, frontmatter = true, templates = None,
    max_block_depth = None, max_link_paren_depth = None
))]
fn wrap_md(
    py: Python<'_>, markdown: &str, width: Option<usize>, math: &str, bare_autolinks: bool, implicit_figures: bool, frontmatter: bool,
    templates: Option<&Bound<'_, PyAny>>, max_block_depth: Option<usize>, max_link_paren_depth: Option<usize>) -> PyResult<String> {
    if width == Some(0) { return Err(PyValueError::new_err("width must be positive")); }
    let options = parse_options(math, bare_autolinks, implicit_figures, frontmatter, templates, max_block_depth, max_link_paren_depth)?;
    guard(py, "wrapping Markdown", || mdhtml::wrap_md(markdown, width, &options))
}

fn chunk_pairs(chunks: Vec<mdhtml::MdChunk>) -> Vec<(String, String)> { chunks.into_iter().map(|chunk| (chunk.md, chunk.start.as_str())).collect() }

#[pyfunction]
#[pyo3(signature = (markdown, target_words=700))]
fn md_chunks(py: Python<'_>, markdown: &str, target_words: usize) -> PyResult<Vec<(String, String)>> {
    if target_words == 0 { return Err(PyValueError::new_err("target_words must be positive")); }
    guard(py, "chunking Markdown", || mdhtml::md_chunks(markdown, target_words)).map(chunk_pairs)
}

#[pyfunction]
#[pyo3(signature = (markdown, target_words=700, length_scale=200))]
fn md_chunks_greedy(py: Python<'_>, markdown: &str, target_words: usize, length_scale: usize) -> PyResult<Vec<(String, String)>> {
    if target_words == 0 || length_scale == 0 { return Err(PyValueError::new_err("target_words and length_scale must be positive")); }
    guard(py, "chunking Markdown", || mdhtml::md_chunks_greedy(markdown, target_words, length_scale)).map(chunk_pairs)
}

#[pyfunction]
#[pyo3(signature = (markdown, target_words=700))]
fn md_chunks_structural(py: Python<'_>, markdown: &str, target_words: usize) -> PyResult<Vec<(String, String)>> {
    if target_words == 0 { return Err(PyValueError::new_err("target_words must be positive")); }
    guard(py, "chunking Markdown", || mdhtml::md_chunks_structural(markdown, target_words)).map(chunk_pairs)
}

#[pyfunction]
#[pyo3(signature = (markdown, target_words=700))]
fn md_chunks_structural_batch(py: Python<'_>, markdown: Vec<PyBackedStr>, target_words: usize) -> PyResult<Vec<Vec<(String, String)>>> {
    if target_words == 0 { return Err(PyValueError::new_err("target_words must be positive")); }
    guard(py, "chunking Markdown", move || markdown.into_iter().map(|source| chunk_pairs(mdhtml::md_chunks_structural(&source, target_words))).collect())
}

/// Parse MediaWiki `wikitext` into an immutable semantic `Document`.
#[pyfunction]
fn parse_wiki(py: Python<'_>, wikitext: &str) -> PyResult<PyDocument> {
    Ok(PyDocument { doc: guard(py, "parsing wikitext", || mdhtml::parse_wikitext(wikitext))? })
}

/// Run a panic-prone pure-Rust render step, converting any panic into a clean `RuntimeError` rather than aborting the interpreter or surfacing pyo3's `BaseException`-derived `PanicException`. The default panic hook still logs the panic location to stderr, which is what you want when reporting the bug.
fn guard<T: Send>(py: Python<'_>, what: &str, f: impl FnOnce() -> T + Send) -> PyResult<T> {
    catch_unwind(AssertUnwindSafe(|| py.detach(f)))
        .map_err(|_| PyRuntimeError::new_err(format!("internal error in mdhtml while {what} (this is a bug, please report it)")))
}

#[pyfunction]
#[pyo3(signature = (markdown, *, math = "brackets", templates = None, nested = false))]
fn blocks<'py>(py: Python<'py>, markdown: &str, math: &str, templates: Option<&Bound<'_, PyAny>>, nested: bool) -> PyResult<Vec<Bound<'py, PyDict>>> {
    let options = Options { nested_spans: nested, ..source_options(math, templates)? };
    let spans = guard(py, "parsing markdown", || mdhtml::block_spans(markdown, &options))?;
    nodes(&spans, |span| block_span_node(py, span, span.start, span.end))
}

fn block_span_node<'py>(py: Python<'py>, span: &BlockSpan, start: usize, end: usize) -> PyResult<Bound<'py, PyDict>> {
    let d = dict!(py, type: span.data.kind(), start: start, end: end, depth: span.depth);
    if let Some(attrs) = &span.attrs { set!(d, attrs: attr_node(py, attrs)?); if let Some(id) = &attrs.id { set!(d, id: id); } }
    match &span.data {
        BlockData::Heading { level, text } | BlockData::PanelTitle { level, text } => { set!(d, level: *level, text: text); }
        BlockData::Code { fence, info, lang, text } => {
            if let Some(fence) = *fence {
                fence_fields(&d, fence)?;
                set!(d, info: info);
            }
            if let Some(lang) = lang { set!(d, lang: lang); }
            set!(d, text: text);
        }
        BlockData::Raw { fence, format, text } => {
            fence_fields(&d, *fence)?;
            set!(d, info: format!("{{={format}}}"), text: text);
        }
        BlockData::Div { fence } | BlockData::Panel { fence } => fence_fields(&d, *fence)?,
        BlockData::Math { tex } => { set!(d, text: tex); }
        BlockData::Table { caption: Some(caption) } => { set!(d, caption: caption); }
        BlockData::Template(token) => {
            set!(d, form: "block");
            template_fields(&d, token)?;
        }
        _ => {}
    }
    Ok(d)
}

fn fence_fields(d: &Bound<'_, PyDict>, fence: Fence) -> PyResult<()> {
    set!(d, fence_start: fence.start);
    if let Some(end) = fence.end { set!(d, fence_end: end); }
    Ok(())
}

fn template_fields(d: &Bound<'_, PyDict>, token: &TemplateToken) -> PyResult<()> {
    set!(d, syntax: &token.syntax, body: &token.body, kind: token.kind.as_str(), name: &token.name, inverted: token.kind.inverted());
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (markdown, *, math = "brackets", templates = None))]
fn template_tokens<'py>(py: Python<'py>, markdown: &str, math: &str, templates: Option<&Bound<'_, PyAny>>) -> PyResult<Vec<Bound<'py, PyDict>>> {
    let options = source_options(math, templates)?;
    let spans = guard(py, "parsing template tokens", || mdhtml::template_tokens(markdown, &options))?;
    let offsets = CharOffsets::for_spans(markdown, &spans);
    nodes(&spans, |s| {
        let d = dict!(py, type: "template_token", start: offsets.at(s.range.start), end: offsets.at(s.range.end), source: &markdown[s.range.clone()],
            depth: s.depth, form: s.form, block: s.form != "inline", line: s.line,
            extent: (offsets.at(s.extent.start), offsets.at(s.extent.end)), group: s.group);
        template_fields(&d, &s.token)?;
        Ok(d)
    })
}

#[derive(Clone)]
struct Value<'py>(Bound<'py, PyAny>);

impl mdhtml::fill::FillValue for Value<'_> {
    type Error = PyErr;

    fn get(&self, key: &str) -> PyResult<Option<Self>> { let Ok(dict) = self.0.cast::<PyDict>() else { return Ok(None); }; Ok(dict.get_item(key)?.map(Self)) }

    fn is_null(&self) -> bool { self.0.is_none() }
    fn is_truthy(&self) -> PyResult<bool> { self.0.is_truthy() }
    fn items(&self) -> Option<impl Iterator<Item = Self>> { Some(self.0.cast::<PyList>().ok()?.iter().map(Self)) }
    fn error(message: String) -> PyErr { vr(message) }
}

#[pyfunction]
fn fill_md(
    markdown: &str, data: Bound<'_, PyDict>, math: &str, templates: Option<&Bound<'_, PyAny>>, filled: Option<&Bound<'_, PyAny>>
) -> PyResult<(String, Vec<String>, HashSet<String>)> {
    let options = source_options(math, templates)?;
    let result = mdhtml::fill::fill_md(markdown, Value(data.into_any()), &options, |name, value| match filled {
        Some(f) => f.call1((name, &value.0))?.extract(), None => value.0.str()?.extract()
    })?;
    Ok((result.text, result.warnings, result.used))
}

/// Return True for single-line Markdown prose that a preview can wrap in an inline element.
#[pyfunction]
fn can_mark_inline(text: &str) -> bool { mdhtml::fill::can_mark_inline(text) }

#[derive(Default)]
struct CharOffsets(Vec<usize>);

impl CharOffsets {
    fn new(src: &str) -> Self {
        if src.is_ascii() { return Self::default(); }
        let mut map = vec![0; src.len() + 1];
        let mut chars = 0;
        for (byte, _) in src.char_indices() { (map[byte], chars) = (chars, chars + 1); }
        map[src.len()] = chars;
        Self(map)
    }

    fn for_spans<T>(src: &str, spans: &[T]) -> Self { if spans.is_empty() { Self::default() } else { Self::new(src) } }
    fn at(&self, byte: usize) -> usize { if self.0.is_empty() { byte } else { self.0[byte] } }
}

#[pyfunction]
#[pyo3(signature = (markdown, *, math = "brackets", bare_autolinks = true, templates = None))]
fn inlines<'py>(py: Python<'py>, markdown: &str, math: &str, bare_autolinks: bool, templates: Option<&Bound<'_, PyAny>>) -> PyResult<Vec<Bound<'py, PyDict>>> {
    let options = Options { bare_autolinks, ..source_options(math, templates)? };
    let spans = guard(py, "parsing markdown inlines", || mdhtml::inlines(markdown, &options))?;
    let offsets = CharOffsets::for_spans(markdown, &spans);
    nodes(&spans, |node| inline_span_node(py, node, markdown, &offsets))
}

#[pyfunction]
#[pyo3(signature = (markdown, *, math = "brackets", templates = None, kinds = None))]
fn source_nodes<'py>(
    py: Python<'py>, markdown: &str, math: &str, templates: Option<&Bound<'_, PyAny>>, kinds: Option<HashSet<String>>) -> PyResult<Vec<Bound<'py, PyDict>>> {
    let options = source_options(math, templates)?;
    if kinds.as_ref().is_some_and(HashSet::is_empty) { return Ok(Vec::new()); }
    let spans = guard(py, "parsing markdown source nodes", || mdhtml::source_nodes(markdown, &options))?;
    let kept: Vec<_> = spans.iter().filter(|n| {
        kinds.as_ref().is_none_or(|ks| {
            ks.contains(match n { SourceNode::Block { span, .. } => span.data.kind(), SourceNode::Inline(n) => n.data.kind() })
        })
    }).collect();
    let offsets = CharOffsets::for_spans(markdown, &kept);
    nodes(kept, |node| match node {
        SourceNode::Block { span, range } => block_span_node(py, span, offsets.at(range.start), offsets.at(range.end)),
        SourceNode::Inline(n) => inline_span_node(py, n, markdown, &offsets),
    })
}

fn inline_span_node<'py>(py: Python<'py>, node: &InlineNode, markdown: &str, offsets: &CharOffsets) -> PyResult<Bound<'py, PyDict>> {
    let d = dict!(py, type: node.data.kind(), start: offsets.at(node.range.start), end: offsets.at(node.range.end), depth: node.depth);
    match &node.data {
        InlineData::Link { url, title, url_range } => link_fields(&d, url, title.as_deref(), url_range.as_ref(), offsets)?,
        InlineData::Image { alt, url, title, url_range } => {
            link_fields(&d, url, title.as_deref(), url_range.as_ref(), offsets)?;
            set!(d, alt: alt);
        }
        InlineData::Code { text } => { set!(d, text: text); }
        InlineData::Math { delimiter, tex } => { set!(d, delimiter: *delimiter, tex: tex); }
        InlineData::Raw { format, text } => { set!(d, format: format, text: text); }
        InlineData::Attrs { id } => { set!(d, id: id); }
        InlineData::Xref { refs, tokens } => { set!(d, refs: nodes(refs, |item| reference_node(py, item))?, tokens: tokens); }
        InlineData::Template(token) => {
            set!(d, form: "inline", source: &markdown[node.range.clone()]);
            template_fields(&d, token)?;
        }
        InlineData::FootnoteRef { label } => { set!(d, label: label); }
        InlineData::Autolink { url } => { set!(d, url: url); }
        _ => {}
    }
    Ok(d)
}

fn link_fields(d: &Bound<'_, PyDict>, url: &str, title: Option<&str>, url_range: Option<&Range<usize>>, offsets: &CharOffsets) -> PyResult<()> {
    let form = if url_range.is_some() { "inline" } else { "reference" };
    let (url_start, url_end) = url_range.map(|r| (offsets.at(r.start), offsets.at(r.end))).unzip();
    set!(d, form: form, url: url, title: title, url_start: url_start, url_end: url_end);
    Ok(())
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

/// Parse colwidths into (source, weight) pairs. Fixed lengths have weight None. Pass the table's column count to require one width per column.
#[pyfunction]
#[pyo3(signature = (widths, columns=None))]
fn parse_colwidths(widths: &str, columns: Option<usize>) -> PyResult<Vec<(&str, Option<f64>)>> {
    Ok(mdhtml::render::parse_colwidths(widths, columns).map_err(vr)?.0)
}

#[pymodule]
mod _native {
    use super::*;
    #[pymodule_export]
    use super::{
        PyDocument, PyReferenceIndex, blocks, can_mark_inline, code_span, dialect_css, export_html, fill_md, frontmatter_meta, highlight_md, inlines, math_js,
        md_chunks, md_chunks_greedy, md_chunks_structural, md_chunks_structural_batch, parse_colwidths, parse_md, parse_wiki, source_nodes, split_frontmatter,
        template_arg, template_tokens, wrap_md,
    };
    #[allow(non_upper_case_globals)] #[pymodule_export] const __version__: &str = env!("CARGO_PKG_VERSION");

    #[pymodule_init]
    fn init(m: &Bound<'_, PyModule>) -> PyResult<()> { m.add("SCHEMES", schemes(m.py())?)?; m.add("REFTYPES", reftypes(m.py())?) }
}

#[pyfunction]
fn code_span(text: &str) -> String { write_md::code_span(text) }

#[pyfunction]
fn template_arg(syntax: &str, open: &str, close: &str, form: &str, balance: Vec<String>, sigils: Vec<String>) -> PyResult<TemplateArg> {
    TemplateDelimiter::new(syntax, open, close, form, &balance, &sigils).map(TemplateArg).map_err(vr)
}

fn source_options(math: &str, args: Option<&Bound<'_, PyAny>>) -> PyResult<Options> {
    let math = math.parse().map_err(vr)?;
    let templates = match args {
        Some(it) => it.try_iter()?.map(|x| {
            let x = x?;
            x.getattr(pyo3::intern!(x.py(), "_arg")).ok().and_then(|a| a.extract::<TemplateArg>().ok()).map(|a| a.0)
                .ok_or_else(|| PyTypeError::new_err("templates must contain TemplateDelimiter objects"))
        }).collect::<PyResult<_>>()?,
        None => Vec::new(),
    };
    mdhtml::check_templates(&templates).map_err(vr)?;
    Ok(Options { math, templates, ..Options::default() })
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

#[derive(Clone, Copy)]
struct NodeExport<'a, 'py> { py: Python<'py>, plan: Option<(&'a ReferenceIndex, bool)> }

fn block_kind(block: &Block) -> &'static str {
    match block {
        Block::Paragraph { children, .. } if matches!(children.as_slice(), [Inline::Image { .. }]) => "image_block", Block::Paragraph { .. } => "paragraph",
        Block::Plain { .. } => "plain", Block::Heading { .. } => "heading", Block::Panel(_) => "panel", Block::BlockQuote { .. } => "block_quote",
        Block::Div { .. } => "div", Block::Element { .. } => "element", Block::List { .. } => "list", Block::DefinitionList { .. } => "definition_list",
        Block::Bibliography { .. } => "bibliography", Block::Table { .. } => "table", Block::Figure { .. } => "figure", Block::CodeBlock { .. } => "code_block",
        Block::Script { .. } => "script_block", Block::Math { .. } => "math_block", Block::Raw { .. } => "raw_block", Block::Html { .. } => "html_block",
        Block::Operation(_) => "operation", Block::ThematicBreak { .. } => "thematic_break"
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

impl<'py> NodeExport<'_, 'py> {
    fn raw(py: Python<'py>) -> Self { Self { py, plan: None } }
    fn blocks(&self, blocks: &[Block]) -> PyResult<Vec<Bound<'py, PyDict>>> { nodes(blocks, |block| self.block(block)) }
    fn footnotes(&self, footnotes: &[Footnote]) -> PyResult<Bound<'py, PyDict>> {
        let notes = PyDict::new(self.py);
        for note in footnotes { notes.set_item(&note.label, self.blocks(&note.blocks)?)?; }
        Ok(notes)
    }
    fn inlines(&self, items: &[Inline]) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let Some((index, external)) = self.plan else { return nodes(items, |item| self.inline(item)); };
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let Inline::Reference { attrs, items } = item else { out.push(self.inline(item)?); continue; };
            let (parts, _) = index.plan(items, RefsMode::Resolve).map_err(vr)?;
            let projected = nodes(parts, |part| match part {
                ReferencePart::Content(inline) => self.inline(&inline),
                ReferencePart::Field { reference, target, prefix, variant, bare } => {
                    if !external && target.kind == TargetKind::Heading && !matches!(variant.as_str(), "text" | "page") && target.number.is_none() {
                        return Err(vr(format!("heading #{} has no number; use {{ref=text}}", reference.target)));
                    }
                    let d = target_node(self.py, target)?;
                    set!(d, type: "reference_field", target: &reference.target, prefix: prefix, variant: variant, bare: bare);
                    Ok(d)
                }
            })?;
            if attrs.is_empty() { out.extend(projected); }
            else { out.push(dict!(self.py, type: "span", attrs: semantic_attrs(self.py, Some(attrs))?, children: projected)); }
        }
        Ok(out)
    }
    fn block(&self, block: &Block) -> PyResult<Bound<'py, PyDict>> {
        if let Block::Operation(operation) = block { return self.operation(operation, "block", None); }
        let py = self.py;
        let attributes = |attrs| semantic_attrs(py, Some(attrs));
        let d = dict!(py, attrs: semantic_attrs(py, block.attrs())?);
        match block {
            Block::Paragraph { children, .. } | Block::Plain { children } => { set!(d, children: self.inlines(children)?); }
            Block::Heading { level, children, number, .. } => { set!(d, level: level, children: self.inlines(children)?, number: number_node(py, number)?); }
            Block::Panel(panel) => {
                let title =
                    panel.title.as_ref().map(|title| Ok::<_, PyErr>(dict!(py, attrs: attributes(&title.attrs)?, children: self.inlines(&title.children)?)));
                set!(d, kind: &panel.kind, label: panel.label(), disclosure: panel.disclosure.as_str(), title: title.transpose()?, body: self.blocks(&panel.body)?);
            }
            Block::BlockQuote { children, .. } | Block::Div { children, .. } => { set!(d, children: self.blocks(children)?); }
            Block::Element { tag, children, .. } => { set!(d, children: self.blocks(children)?, tag: tag); }
            Block::List { ordered, start, items, .. } => {
                let items = nodes(items, |item| Ok(dict!(py, attrs: attributes(&item.attrs)?, checked: item.checked, blocks: self.blocks(&item.blocks)?)))?;
                set!(d, ordered: ordered, start: start, items: items);
            }
            Block::DefinitionList { items, .. } => {
                let items = nodes(items, |item| {
                    let terms = nodes(&item.terms, |term| Ok(dict!(py, attrs: attributes(&term.attrs)?, children: self.inlines(&term.inlines)?)))?;
                    let definitions = item.definitions.iter().map(|blocks| self.blocks(blocks)).collect::<PyResult<Vec<_>>>()?;
                    Ok(dict!(py, terms: terms, definitions: definitions))
                })?;
                set!(d, items: items);
            }
            Block::Bibliography { entries, .. } => {
                let entries = nodes(entries, |entry| {
                    Ok(dict!(
                        py, attrs: attributes(&entry.attrs)?, author: self.inlines(&entry.author)?, year: &entry.year, body: self.blocks(&entry.body)?))
                })?;
                set!(d, entries: entries);
            }
            Block::Table { head, rows, foot, caption, number, .. } => {
                let mut positions = Vec::new();
                let columns = mdhtml::ast::table_layout(head, rows, foot, |x, w, h| positions.push((x, w, h)));
                let mut positions = positions.into_iter();
                let mut entries = |entries| self.table(entries, columns, &mut positions);
                set!(d, columns: columns, head: entries(head)?, rows: entries(rows)?,
                    foot: entries(foot)?, caption: self.inlines(caption)?, caption_text: plain(caption), number: number_node(py, number)?);
            }
            Block::Figure { body, caption, number, .. } => {
                set!(d, body: self.blocks(body)?, caption: self.inlines(caption)?, caption_text: plain(caption), number: number_node(py, number)?);
            }
            Block::CodeBlock { lang, text, .. } => { set!(d, text: text, lang: lang); }
            Block::Script { lang, text } => { set!(d, text: text, lang: lang); }
            Block::Math { tex, number, .. } => { set!(d, tex: tex, number: number_node(py, number)?); }
            Block::Raw { format, text } => { set!(d, format: format, text: text); }
            Block::Html { raw } => { set!(d, raw: raw); }
            Block::ThematicBreak { .. } => {}
            Block::Operation(_) => unreachable!(),
        }
        set!(d, type: block_kind(block));
        Ok(d)
    }
    fn table(&self, entries: &[TableEntry], columns: usize, positions: &mut impl Iterator<Item = (usize, usize, usize)>) -> PyResult<Vec<Bound<'py, PyDict>>> {
        nodes(entries, |entry| match entry {
            TableEntry::Operation(op) => self.operation(op, "row", Some(columns)),
            TableEntry::Row(row) => {
                let cells = nodes(row.cells.iter().zip(positions.by_ref()), |(cell, (column, colspan, rowspan))| {
                    Ok(dict!(self.py, attrs: semantic_attrs(self.py, Some(&cell.attrs))?, align: cell.align.as_str(), header: cell.header, column: column,
                        colspan: colspan, rowspan: rowspan, content: self.blocks(&cell.content)?))
                })?;
                Ok(dict!(self.py, type: "row", attrs: semantic_attrs(self.py, Some(&row.attrs))?, cells: cells))
            }
        })
    }
    fn inline(&self, item: &Inline) -> PyResult<Bound<'py, PyDict>> {
        if let Inline::Operation(operation) = item { return self.operation(operation, "inline", None); }
        let d = dict!(self.py, attrs: semantic_attrs(self.py, item.attrs())?);
        if let Some(children) = item.children() { set!(d, children: self.inlines(children)?); }
        match item {
            Inline::Text(text) => { set!(d, text: text); } Inline::Element { tag, .. } => { set!(d, tag: tag); }
            Inline::Code { text, .. } => { set!(d, text: text); } Inline::Link { url, title, .. } => { set!(d, url: url, title: title); }
            Inline::Image { alt, url, title, .. } => { set!(d, alt: alt, url: url, title: title); } Inline::Math { tex, .. } => { set!(d, tex: tex); }
            Inline::Reference { items, .. } => { set!(d, items: nodes(items, |item| reference_node(self.py, item))?); }
            Inline::FootnoteRef { label } => { set!(d, label: label); } Inline::Raw { format, text } => { set!(d, format: format, text: text); }
            Inline::Html(raw) => { set!(d, raw: raw); } _ => {}
        }
        set!(d, type: inline_kind(item));
        Ok(d)
    }
    fn operation(&self, op: &Operation, form: &str, columns: Option<usize>) -> PyResult<Bound<'py, PyDict>> {
        let args = nodes(&op.args, |arg| Ok(dict!(self.py, name: &arg.name, content: Self::raw(self.py).blocks(&arg.content)?)))?;
        let d = dict!(self.py, type: "operation", form: form, attrs: PyDict::new(self.py), syntax: &op.syntax, action: &op.action, name: &op.name, content: op.content, args: args);
        if let Some(columns) = columns { set!(d, columns: columns); }
        Ok(d)
    }
}

fn reference_node<'py>(py: Python<'py>, item: &Reference) -> PyResult<Bound<'py, PyDict>> {
    Ok(dict!(py, target: &item.target, tokens: &item.tokens, prefix: &item.prefix, suffix: &item.suffix))
}

fn py_callback(py: Python<'_>, callbacks: &Bound<'_, PyDict>, node: EncodeNode<'_>, default: &str, in_link: Option<bool>) -> PyResult<Option<String>> {
    let kind = match &node { EncodeNode::Block(b) => block_kind(b), EncodeNode::Inline(i) => inline_kind(i), EncodeNode::Operation(..) => "operation" };
    let Some(cb) = callbacks.get_item(kind)? else { return Ok(None); };
    let exp = NodeExport::raw(py);
    let dict = match node {
        EncodeNode::Block(block) => exp.block(block)?, EncodeNode::Inline(inline) => exp.inline(inline)?,
        EncodeNode::Operation(op, form, columns) => exp.operation(op, form, columns)?
    };
    if let Some(in_link) = in_link { set!(dict, in_link: in_link); }
    cb.call1((dict, default))?.extract()
}

// ---------------------------------------------------------------------------
// HTML exporter (src/export_html.rs) binding
// ---------------------------------------------------------------------------

fn parse_cite_style(value: Option<&str>) -> PyResult<Option<CiteStyle>> { value.map(|name| CiteStyle::parse(name).map_err(vr)).transpose() }

fn parse_number_headings(value: Option<&Bound<'_, PyAny>>) -> PyResult<Option<NumberHeadings>> {
    Ok(match value {
        None => None,
        Some(o) if o.is_none() => None,
        Some(o) if o.extract::<bool>().is_ok_and(|b| !b) => Some(NumberHeadings::Off),
        Some(o) => Some(if let Ok(name) = o.extract::<&str>() { NumberHeadings::parse(name).map_err(vr)? }
        else if let Ok(dict) = o.cast::<PyDict>() {
            let pairs = dict.iter().map(|(k, v)| Ok((k.extract()?, v.extract()?))).collect::<PyResult<_>>()?;
            NumberHeadings::scheme(pairs).map_err(vr)?
        } else { NumberHeadings::scheme(o.extract::<Vec<(String, String)>>()?).map_err(vr)? }),
    })
}

fn parse_refs(refs: &str) -> PyResult<RefsMode> {
    match refs {
        "resolve" => Ok(RefsMode::Resolve), "ids" => Ok(RefsMode::Ids), "lenient" => Ok(RefsMode::Lenient),
        _ => Err(PyValueError::new_err(format!("unknown refs mode {refs:?}")))
    }
}

#[pyfunction]
#[pyo3(signature = (document, reftypes, number_headings, hl, toc, refs, id_prefix, fn_salt, hl_lang, code_wrap, hl_fn, auto_ids, gh_ids, cite_style, unlisted_divs, callbacks=None))]
fn export_html(
    py: Python<'_>, document: &PyDocument, reftypes: Option<HashMap<String, (String, String)>>, number_headings: Option<&Bound<'_, PyAny>>, hl: Option<&str>,
    toc: bool, refs: &str, id_prefix: &str, fn_salt: &str, hl_lang: Option<&Bound<'_, PyAny>>, code_wrap: Option<&Bound<'_, PyAny>>,
    hl_fn: Option<&Bound<'_, PyAny>>, auto_ids: bool, gh_ids: bool, cite_style: Option<&str>, unlisted_divs: Vec<String>, callbacks: Option<&Bound<'_, PyDict>>
) -> PyResult<(String, Vec<String>)> {
    use mdhtml::export_html::{Highlighted, HlMode, HtmlExportOptions, export_document};
    let (number_headings, refs, cite_style) = (parse_number_headings(number_headings)?, parse_refs(refs)?, parse_cite_style(cite_style)?);
    let hl = match hl {
        None => None, Some("spans") => Some(HlMode::Spans), Some("api") => Some(HlMode::Api),
        Some(mode) => return Err(PyValueError::new_err(format!("unknown highlighting mode {mode:?}")))
    };
    let options = || HtmlExportOptions { reftypes, number_headings, hl, toc, refs, id_prefix: id_prefix.into(), fn_salt: fn_salt.into(), auto_ids, gh_ids,
        cite_style, unlisted_divs, ..Default::default() };
    if hl_lang.is_none() && code_wrap.is_none() && hl_fn.is_none() && callbacks.is_none() {
        return py.detach(|| export_document(&document.doc, &options())).map_err(vr);
    }
    let error = RefCell::new(None);
    let stash = |e| { *error.borrow_mut() = Some(e); String::from("Python callback raised") };
    let hl_lang = hl_lang.map(|f| move |text: &str, lang: Option<&str>| f.call1((text, lang)).and_then(|v| v.extract()).map_err(stash));
    let code_wrap = code_wrap.map(|f| move |html: &str, lang: Option<&str>, text: &str| f.call1((html, lang, text)).and_then(|v| v.extract()).map_err(stash));
    let hl_fn = hl_fn.map(|f| {
        move |text: &str, lang: &str, mode: HlMode| {
            let result = f.call1((text, lang, mode == HlMode::Api)).and_then(|v| v.extract::<Option<(bool, String)>>()).map_err(stash)?;
            Ok(result.map(|(tokens, data)| if tokens { Highlighted::Tokens(data) } else { Highlighted::Html(data) }))
        }
    });
    let encode =
        callbacks.map(|cbs| move |node: EncodeNode<'_>, default: &str, in_link: bool| py_callback(py, cbs, node, default, Some(in_link)).map_err(stash));
    let opts = HtmlExportOptions { hl_lang: hl_lang.as_ref().map(|f| f as _), code_wrap: code_wrap.as_ref().map(|f| f as _),
        hl_fn: hl_fn.as_ref().map(|f| f as _), encode_hook: encode.as_ref().map(|f| f as _), ..options() };
    let result = export_document(&document.doc, &opts);
    if let Some(error) = error.into_inner() { return Err(error); }
    result.map_err(vr)
}
