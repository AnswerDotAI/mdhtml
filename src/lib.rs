//! `mdhtml` parses `md`, this project's Markdown dialect. It targets predictable, bounded-time parsing and a useful MDHTML tree rather than exact source round-tripping. The dialect draws on CommonMark and GFM, with Pandoc choices for fenced divs, math, attributes, footnotes, and definition lists when extension dialects disagree.

pub mod ast;
mod attrs;
mod block;
pub mod chunk;
pub mod diagnostic;
mod entity;
#[cfg(feature = "dom")] pub mod export_html;
pub mod frontmatter;
mod highlight;
#[cfg(feature = "dom")] pub mod import;
mod inline;
mod inline_spans;
mod line;
pub mod render;
pub mod resolve;
pub mod scan;
pub mod template;
pub mod wikitext;
mod wrap;
pub mod write_md;

pub use ast::{
    Align, AssignedNumber, Attr, Block, DefinitionItem, DefinitionTerm, Disclosure, Document, Footnote, Inline, ListItem, Operation, OperationArg, Panel,
    PanelTitle, Reference, TableCell, TableCellData, TableEntry, TableRow, TableRowData,
};
pub use attrs::trailing_attr_span;
pub use block::{BlockData, BlockSpan, Fence};
pub use chunk::{
    ChunkStart, MdChunk, MdChunkRange, document_chunk_ranges_structural, document_chunks_structural, md_chunk_ranges_structural, md_chunks, md_chunks_greedy,
    md_chunks_structural,
};
pub use diagnostic::{Diagnostic, Severity};
pub use entity::decode_entities;
#[cfg(feature = "dom")] pub use fast5ever;
pub use highlight::highlight_md;
pub use inline::{InlineData, InlineNode};
pub use inline_spans::{SourceNode, source_nodes};
pub use render::{CODE_BLOCK_CLOSE, code_block_open, plain, render_block, render_inlines};
pub use template::{TemplateToken, TokenKind};
pub use wikitext::{parse as parse_wikitext, wiki2gfm, wiki2mdhtml};
pub use wrap::wrap_md;
pub use write_md::render_gfm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathMode { Off, On, Brackets, Dollars }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateForm { Auto, Inline, Block }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateDelimiter {
    pub syntax: String, pub open: String, pub close: String, pub balance: Option<(char, char)>, pub form: TemplateForm,
    /// Range-marker sigil spellings `(open, inverted, close)`, e.g. mustache's `("#", "^", "/")`. `None` means every token body is an opaque var.
    pub sigils: Option<(String, String, String)>,
}

impl std::str::FromStr for MathMode {
    type Err = String;
    fn from_str(name: &str) -> Result<Self, String> {
        Ok(match name {
            "off" => Self::Off, "on" => Self::On, "brackets" => Self::Brackets, "dollars" => Self::Dollars,
            _ => return Err(format!("math must be 'off', 'on', 'brackets' or 'dollars', not {name:?}"))
        })
    }
}

impl TemplateDelimiter {
    /// A delimiter from the fields a caller writes, or why they don't make one. `balance` and `sigils` are empty when it has none.
    pub fn new<S: AsRef<str>>(syntax: &str, open: &str, close: &str, form: &str, balance: &[S], sigils: &[S]) -> Result<Self, String> {
        if [syntax, open, close].contains(&"") { return Err("template syntax, open and close must not be empty".into()); }
        let form = match form {
            "auto" => TemplateForm::Auto, "inline" => TemplateForm::Inline, "block" => TemplateForm::Block,
            _ => return Err(format!("template form must be 'auto', 'inline' or 'block', not {form:?}"))
        };
        let chars: Result<Vec<char>, _> = balance.iter().map(|s| s.as_ref().parse()).collect();
        let balance = match chars.as_deref() {
            Ok([]) => None, Ok(&[a, b]) if a != b => Some((a, b)), _ => return Err("template balance must be a pair of different single characters".into())
        };
        let sigils: Vec<&str> = sigils.iter().map(AsRef::as_ref).collect();
        let sigils = match sigils[..] {
            [] => None, [a, b, c] if !sigils.contains(&"") && a != b && b != c && a != c => Some((a.into(), b.into(), c.into())),
            _ => return Err("template sigils must be three different non-empty strings, for a section, an inverted section and an end".into())
        };
        Ok(Self { syntax: syntax.into(), open: open.into(), close: close.into(), balance, form, sigils })
    }
}

/// Check that no two of `templates` open the same way. The longest opening delimiter wins, so two the same couldn't be told apart.
pub fn check_templates(templates: &[TemplateDelimiter]) -> Result<(), String> {
    let mut opens = std::collections::HashSet::new();
    match templates.iter().find(|t| !opens.insert(&t.open)) { Some(t) => Err(format!("two templates open with {:?}", t.open)), None => Ok(()) }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub math: MathMode, pub bare_autolinks: bool, pub implicit_figures: bool, pub nested_spans: bool, pub templates: Vec<TemplateDelimiter>,
    pub max_block_depth: usize, pub max_link_paren_depth: usize,
    /// Recognize a leading `key: value` frontmatter block as document metadata.
    pub frontmatter: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { math: MathMode::Brackets, bare_autolinks: true, implicit_figures: false, nested_spans: false, templates: Vec::new(), max_block_depth: 128,
            max_link_paren_depth: 32, frontmatter: true }
    }
}

pub fn parse(src: &str, options: &Options) -> Document { block::parse_document(src, options, None) }
/// Parse a document and return its original Markdown slice for each top-level block, in document order.
pub fn parse_spanned<'a>(src: &'a str, options: &Options) -> (Document, Vec<&'a str>) {
    let mut ranges = Vec::new();
    let doc = block::parse_document(src, options, Some(&mut ranges));
    let starts = line::line_offsets(src);
    (doc, ranges.iter().map(|r| &src[starts[r.start]..starts[r.end]]).collect())
}
pub fn block_spans(src: &str, options: &Options) -> Vec<BlockSpan> { block::parse_block_spans(src, options) }

/// Serialize a parsed [`Document`] to its MDHTML fragment.
pub fn render(doc: &Document) -> String { render::render_document(doc) }

/// Parse Markdown and serialize directly to an MDHTML fragment without collecting diagnostics.
pub fn md2mdhtml(src: &str, options: &Options) -> String { render(&block::parse_document_without_diagnostics(src, options)) }

/// Resolve references in symbolic MDHTML and write GitHub Markdown.
#[cfg(feature = "dom")]
pub fn mdhtml2gfm(source: &str) -> Result<String, String> {
    let mut document = import::from_mdhtml(source);
    resolve::bake_document(&mut document, &resolve::BakeOptions { links: false, ..Default::default() })?;
    Ok(render_gfm(&document))
}

/// Every inline construct and run of plain text in `src`, in document order, with byte ranges and nesting depth, plus the template tokens in raw HTML blocks.
pub fn inlines(src: &str, options: &Options) -> Vec<InlineNode> { inline_spans::inline_spans(src, options) }
