use crate::ast::{
    Align, Attr, Block, DefinitionItem, DefinitionTerm, Document, Footnote, Inline, ListItem, Panel, TableCellData, TableEntry, TableRow, TableRowData,
};
use crate::attrs::{
    normalize_label, parse_attr_line, parse_braced_attr, parse_fence_info, parse_span_ial, raw_attr, script_fence_lang, strip_trailing_attr,
    trailing_attr_span, valid_link_label,
};
use crate::entity::{decode_entities, unescape_backslash_punctuation};
use crate::inline::{InlineContext, LinkRef, parse_inlines, parse_link_destination};
use crate::line::Line;
use crate::template::{TemplateToken, TokenKind, html_tokens, line_token};
use crate::{Diagnostic, MathMode, Options, TemplateForm, frontmatter};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::{mem, ops::Range};

pub fn parse_document(src: &str, options: &Options, ranges: Option<&mut Vec<Range<usize>>>) -> Document {
    let (mut doc, trace) = parse_document_with_trace(src, options, ranges);
    doc.diagnostics = trace.diagnostics();
    doc
}

pub(crate) fn parse_document_without_diagnostics(src: &str, options: &Options) -> Document { parse_document_with_trace(src, options, None).0 }

fn parse_document_with_trace(src: &str, options: &Options, ranges: Option<&mut Vec<Range<usize>>>) -> (Document, Trace) {
    let mut parser = Parser::new(src, options, TraceLevel::Warnings, SpanMode::None);
    let mut blocks = parser.parse_blocks();
    let ctx = InlineContext::new(options, &parser.link_defs, &parser.footnote_defs);
    let mut footnotes = Vec::new();
    take_footnotes(&mut blocks, &mut footnotes);
    let mut doc = Document { blocks: finalize_spanned(blocks, &ctx, ranges), footnotes: finalize_footnotes(footnotes, &ctx), diagnostics: Vec::new(),
        frontmatter: parser.source.frontmatter };
    doc.footnotes.extend(ctx.notes.into_inner());
    (doc, parser.trace)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpanMode { None, TopLevel, All }

pub(crate) fn parse_source(src: &str, options: &Options, level: TraceLevel, spans: SpanMode) -> Parsed {
    debug_assert!(level >= TraceLevel::Boundaries);
    let mut parser = Parser::new(src, options, level, spans);
    let blocks = parser.parse_blocks();
    if spans != SpanMode::None {
        let ctx = InlineContext::new(options, &parser.link_defs, &parser.footnote_defs);
        draft_spans(blocks, 0, &mut parser.trace.spans, &ctx, level, spans == SpanMode::All);
        // Link reference spans interleave with the drafts' spans; a
        // stable sort keeps each parent ahead of a child on its start line.
        parser.trace.spans.sort_by_key(|span| span.start);
    }
    Parsed { link_defs: parser.link_defs, footnote_defs: parser.footnote_defs, trace: parser.trace, frontmatter_len: parser.source.frontmatter_len }
}

/// Everything parse post-passes need: the event trace and the link/footnote tables for building an `InlineContext` over trace regions.
pub(crate) struct Parsed {
    pub trace: Trace, pub link_defs: HashMap<String, LinkRef>, pub footnote_defs: HashSet<String>,
    /// The normalized source's recognized frontmatter extent, before line blanking.
    pub frontmatter_len: usize,
}

/// How much the parser's trace records. `Warnings` is the default pipeline's only cost; `Boundaries` records structural locations, `Blocks` adds construct metadata for `blocks()`, and `Full` adds editable regions.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TraceLevel { Warnings, Boundaries, Blocks, Full }

/// The highlight bucket a recorded syntax range maps to.
#[derive(Clone, Copy)]
pub(crate) enum SyntaxScope { Punct, Label, Attr, Link }

/// An editable source region recorded at `Full` trace level.
pub(crate) struct Region { pub kind: RegionKind, pub start: usize, pub end: usize, pub prefix: String }

struct Unclosed { line: usize, what: &'static str, expected: String }

/// A block-syntax byte range within one line, classified by the code that consumed it (`Full` level only).
pub(crate) struct SyntaxRange { pub line: usize, pub start: usize, pub end: usize, pub scope: SyntaxScope }

pub(crate) struct Trace {
    unclosed: Vec<Unclosed>, pub regions: Vec<Region>, pub syntax: Vec<SyntaxRange>,
    /// Block spans in source order, each with its depth (`Boundaries` level and up).
    pub spans: Vec<BlockSpan>,
    /// Per line, the byte offset where container syntax ends (`Full` level only; empty otherwise). Lines the builder never fed stay 0.
    pub content_starts: Vec<usize>, level: TraceLevel, span_mode: SpanMode, prefix: String,
}

impl Trace {
    fn new(level: TraceLevel, span_mode: SpanMode, lines: usize) -> Self {
        Self { unclosed: Vec::new(), regions: Vec::new(), syntax: Vec::new(), spans: Vec::new(),
            content_starts: if level >= TraceLevel::Full { vec![0; lines] } else { Vec::new() }, prefix: String::new(), level, span_mode }
    }

    fn unclosed(&mut self, line: usize, what: &'static str, expected: &str) { self.unclosed.push(Unclosed { line, what, expected: expected.to_string() }); }

    /// Record the span of a link reference, which no draft carries (a no-op when spans aren't requested).
    fn span(&mut self, span: BlockSpan) { if self.span_mode != SpanMode::None { self.spans.push(span); } }

    fn region(&mut self, kind: RegionKind, start: usize, end: usize) {
        if self.level >= TraceLevel::Full {
            let prefix = if kind == RegionKind::Prose { self.prefix.clone() } else { String::new() };
            self.regions.push(Region { kind, start, end, prefix });
        }
    }

    /// Record one whole line as syntax (`Full` level only): the end is `usize::MAX`, clamped to the line length by consumers. Used at finalize time, when the consuming code no longer holds the raw line.
    fn line_syntax(&mut self, line: usize, scope: SyntaxScope) {
        if self.level >= TraceLevel::Full {
            self.syntax.push(SyntaxRange { line, start: self.content_starts.get(line).copied().unwrap_or(0), end: usize::MAX, scope });
        }
    }

    /// Structured diagnostics in source order.
    fn diagnostics(&self) -> Vec<Diagnostic> {
        let mut found: Vec<(usize, Diagnostic)> = self.unclosed.iter()
            .map(|u| (u.line, Diagnostic::warning("unclosed", format!("unclosed {} (expected '{}')", u.what, u.expected)).with_line(u.line + 1))).collect();
        found.sort_by_key(|(line, _)| *line);
        found.into_iter().map(|(_, diagnostic)| diagnostic).collect()
    }
}

struct Source<'a> { lines: Vec<Cow<'a, str>>, frontmatter: String, frontmatter_len: usize }

impl<'a> Source<'a> {
    fn new(src: &'a str, frontmatter: bool) -> Self {
        let text = if src.contains('\r') { Cow::Owned(src.replace("\r\n", "\n").replace('\r', "\n")) } else { Cow::Borrowed(src) };
        let frontmatter_len = if frontmatter { frontmatter::extent(&text).unwrap_or(0) } else { 0 };
        let frontmatter = text[..frontmatter_len].to_string();
        let blank_lines = text[..frontmatter_len].lines().count();
        let mut lines: Vec<_> = match text {
            Cow::Borrowed(src) => src.lines().map(Cow::Borrowed).collect(), Cow::Owned(src) => src.lines().map(|line| Cow::Owned(line.to_string())).collect()
        };
        // Keep physical line positions while removing metadata from every parse consumer.
        for line in lines.iter_mut().take(blank_lines) { *line = Cow::Borrowed(""); }
        Self { lines, frontmatter, frontmatter_len }
    }

    fn len(&self) -> usize { self.lines.len() }

    fn line(&self, i: usize) -> &str { &self.lines[i] }

    fn get(&self, i: usize) -> Option<&str> { self.lines.get(i).map(AsRef::as_ref) }
}

struct Parser<'a> { source: Source<'a>, i: usize, options: &'a Options, link_defs: HashMap<String, LinkRef>, footnote_defs: HashSet<String>, trace: Trace }

/// What an edit region's text is: Markdown prose that `inlines` scans, or a raw HTML block scanned only for template tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RegionKind {
    Prose,
    /// Prose scanned as line units (a definition list: terms and definitions
    /// are per-line).
    ProseLines,
    /// Prose scanned as one unit per syntax-delimited segment (a table:
    /// each cell parses alone).
    ProseCells,
    Html,
}

struct DraftFootnote { label: String, blocks: Vec<Draft> }

#[derive(Clone)]
struct DraftListItem {
    attrs: Attr, checked: Option<bool>, num: usize, raw_first: String,
    /// The marker line.
    line: usize, blocks: Vec<Draft>,
}

#[derive(Clone)]
struct DraftDefinitionItem { terms: Vec<String>, definitions: Vec<String> }

type DraftTableRow = TableRowData<String>;
type DraftTableCell = TableCellData<String>;

fn draft_inline_table_row(cells: Vec<String>, aligns: &[Align]) -> DraftTableRow {
    DraftTableRow { attrs: Attr::default(), cells: cells.into_iter().enumerate()
            .map(|(i, content)| DraftTableCell { attrs: Attr::default(), align: aligns.get(i).copied().unwrap_or_default(), content }).collect() }
}

/// A draft block and its source span. Each pass that reshapes drafts keeps `start`/`end` covering the block's source lines.
#[derive(Clone)]
struct Draft { start: usize, end: usize, fence: Option<DraftFence>, block: DraftBlock }

#[derive(Clone)]
struct DraftFence { start: usize, end: Option<usize>, info: Option<String>, info_has_attrs: bool }

impl Draft {
    fn paragraph(text: String, start: usize, end: usize) -> Self {
        Draft { start, end, fence: None, block: DraftBlock::Paragraph { attrs: Attr::default(), text } }
    }
}
#[derive(Clone)]
enum DraftTableEntry { Row(DraftTableRow), Token(TemplateToken) }

#[derive(Clone)]
enum DraftBlock {
    Paragraph { attrs: Attr, text: String },
    Heading { level: u8, attrs: Attr, text: String },
    BlockQuote { attrs: Attr, children: Vec<Draft> },
    List { attrs: Attr, ordered: bool, start: usize, tight: bool, items: Vec<DraftListItem> },
    DefinitionList { attrs: Attr, items: Vec<DraftDefinitionItem> },
    CodeBlock { attrs: Attr, lang: Option<String>, text: String },
    Html { raw: String },
    ThematicBreak { attrs: Attr },
    Table { attrs: Attr, aligns: Vec<Align>, head: Vec<DraftTableRow>, rows: Vec<DraftTableEntry>, caption: Option<String> },
    Div { attrs: Attr, children: Vec<Draft> },
    Math { attrs: Attr, tex: String },
    Raw { format: String, text: String },
    TemplateToken(TemplateToken),
    Script { lang: String, text: String },
    /// A footnote definition, moved into the document's footnotes before finalize.
    Footnote { label: String, children: Vec<Draft> },
    /// A `markdown="1"` container: its open and close tags and the blocks
    /// between them, spliced into the surrounding list at finalize.
    HtmlContainer { children: Vec<Draft> },
}

impl DraftBlock {
    fn attrs_mut(&mut self) -> Option<&mut Attr> {
        match self {
            DraftBlock::Paragraph { attrs, .. } | DraftBlock::Heading { attrs, .. } | DraftBlock::BlockQuote { attrs, .. } | DraftBlock::List { attrs, .. }
            | DraftBlock::DefinitionList { attrs, .. } | DraftBlock::CodeBlock { attrs, .. } | DraftBlock::ThematicBreak { attrs, .. }
            | DraftBlock::Table { attrs, .. } | DraftBlock::Div { attrs, .. } | DraftBlock::Math { attrs, .. } => Some(attrs), DraftBlock::Html { .. }
            | DraftBlock::TemplateToken(_) | DraftBlock::Raw { .. } | DraftBlock::Script { .. } | DraftBlock::Footnote { .. }
            | DraftBlock::HtmlContainer { .. } => None
        }
    }

    /// The block lists nested directly in this block: a container's children, or each list item's blocks.
    fn children_mut(&mut self) -> Vec<&mut Vec<Draft>> {
        match self {
            DraftBlock::BlockQuote { children, .. } | DraftBlock::Div { children, .. } | DraftBlock::Footnote { children, .. }
            | DraftBlock::HtmlContainer { children } => vec![children],
            DraftBlock::List { items, .. } => items.iter_mut().map(|item| &mut item.blocks).collect(), _ => Vec::new()
        }
    }

    fn into_children(self) -> Vec<Vec<Draft>> {
        match self {
            DraftBlock::BlockQuote { children, .. } | DraftBlock::Div { children, .. } | DraftBlock::Footnote { children, .. }
            | DraftBlock::HtmlContainer { children } => vec![children], DraftBlock::List { items, .. } => items.into_iter().map(|item| item.blocks).collect(),
            _ => Vec::new()
        }
    }
}

fn finalize_footnotes(items: Vec<DraftFootnote>, ctx: &InlineContext<'_>) -> Vec<Footnote> {
    items.into_iter().map(|item| Footnote { label: item.label, blocks: finalize_blocks(item.blocks, ctx) }).collect()
}

/// Final blocks for `blocks`; a markdown container's children splice into the list around it.
fn finalize_blocks(blocks: Vec<Draft>, ctx: &InlineContext<'_>) -> Vec<Block> { finalize_spanned(blocks, ctx, None) }

fn finalize_spanned(blocks: Vec<Draft>, ctx: &InlineContext<'_>, mut ranges: Option<&mut Vec<Range<usize>>>) -> Vec<Block> {
    let mut out = Vec::new();
    for draft in blocks {
        match draft.block {
            DraftBlock::HtmlContainer { children } => out.extend(finalize_spanned(children, ctx, ranges.as_deref_mut())),
            block => {
                if let Some(ranges) = &mut ranges { ranges.push(draft.start..draft.end); }
                out.push(finalize_block(block, ctx));
            }
        }
    }
    out
}

fn finalize_block(block: DraftBlock, ctx: &InlineContext<'_>) -> Block {
    match block {
        DraftBlock::Paragraph { attrs, text } => finalize_paragraph(attrs, &text, ctx),
        DraftBlock::Heading { level, attrs, text } => Block::Heading { level, attrs, children: parse_inlines(&text, ctx), number: None },
        DraftBlock::BlockQuote { attrs, children } => Block::BlockQuote { attrs, children: finalize_blocks(children, ctx) },
        DraftBlock::List { attrs, ordered, start, tight, items } => Block::List { attrs, ordered, start, tight,
            items: items.into_iter().map(|item| ListItem { attrs: item.attrs, checked: item.checked, blocks: finalize_blocks(item.blocks, ctx) }).collect() },
        DraftBlock::DefinitionList { attrs, items } => Block::DefinitionList { attrs, items: items.into_iter().map(|item| DefinitionItem { terms: item.terms
                        .into_iter().map(|term| {
                            let (text, attrs) = strip_trailing_attr(&term);
                            DefinitionTerm { attrs, inlines: parse_inlines(&text, ctx) }
                        }).collect(), definitions: item.definitions.into_iter().map(|def| Block::prose(parse_inlines(&def, ctx))).collect() }).collect() },
        DraftBlock::CodeBlock { attrs, lang, text, .. } => Block::CodeBlock { attrs, lang, text },
        DraftBlock::Raw { format, text } => Block::Raw { format, text },
        DraftBlock::Script { lang, text } => Block::Script { lang, text },
        DraftBlock::TemplateToken(token) => Block::Operation(token.into()),
        DraftBlock::Html { raw } => {
            let tokens = html_tokens(&raw, &ctx.options.templates);
            if tokens.is_empty() { Block::Html { raw } } else {
                let mut encoded = String::with_capacity(raw.len());
                let mut at = 0;
                for t in tokens {
                    encoded.push_str(&raw[at..t.start]);
                    encoded.push_str(&crate::render_inlines(&[Inline::Operation(t.token.into())]));
                    at = t.end;
                }
                encoded.push_str(&raw[at..]);
                Block::Html { raw: encoded }
            }
        }
        DraftBlock::ThematicBreak { attrs } => Block::ThematicBreak { attrs },
        DraftBlock::Table { attrs, aligns, head, rows, caption } => {
            let caption = caption.map(|text| parse_inlines(&text, ctx)).unwrap_or_default();
            let entries = rows.into_iter().map(|entry| match entry {
                DraftTableEntry::Row(row) => TableEntry::Row(finalize_table_row(row, ctx)), DraftTableEntry::Token(token) => TableEntry::Operation(token.into())
            }).collect();
            Block::Table { attrs, aligns, head: head.into_iter().map(|row| TableEntry::Row(finalize_table_row(row, ctx))).collect(), rows: entries,
                foot: Vec::new(), caption, number: None }
        }
        DraftBlock::Div { attrs, children } => {
            let mut children = finalize_blocks(children, ctx);
            if let Some(mut panel) = Panel::from_attrs(&attrs) {
                if matches!(children.first(), Some(Block::Heading { .. })) {
                    let Block::Heading { attrs, children, .. } = children.remove(0) else { unreachable!() };
                    panel.title = Some(crate::ast::PanelTitle { attrs, children });
                }
                panel.body = children;
                Block::Panel(panel)
            } else if attrs.has_class("bibliography") { crate::ast::bibliography_block(attrs, children) }
            else { Block::Div { attrs, children } }
        }
        DraftBlock::Math { attrs, tex, .. } => Block::Math { attrs, tex, number: None },
        DraftBlock::Footnote { .. } | DraftBlock::HtmlContainer { .. } => unreachable!("footnotes move out and containers splice before finalize_block"),
    }
}

/// Promote a lone image once its paragraph's inline grammar is final.
fn finalize_paragraph(mut attrs: Attr, text: &str, ctx: &InlineContext<'_>) -> Block {
    let (mut children, caption) = crate::inline::paragraph_inlines(text, ctx);
    let Some(caption) = caption else { return Block::Paragraph { attrs, children }; };
    let mut image = children.pop().unwrap();
    if let Some(image_attrs) = image.attrs_mut() {
        if let Some(id) = image_attrs.id.take() { attrs.id.get_or_insert(id); }
        for class in mem::take(&mut image_attrs.classes) { attrs.push_class(class); }
    }
    Block::Figure { attrs, caption, body: Block::prose(vec![image]), number: None }
}

fn finalize_table_row(row: DraftTableRow, ctx: &InlineContext<'_>) -> TableRow {
    TableRow { attrs: row.attrs, cells: row.cells.into_iter()
            .map(|cell| TableCellData { attrs: cell.attrs, align: cell.align, content: Block::prose(parse_inlines(&cell.content, ctx)) }).collect() }
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, options: &'a Options, level: TraceLevel, spans: SpanMode) -> Self {
        let source = Source::new(src, options.frontmatter);
        let trace = Trace::new(level, spans, source.len());
        Self { source, i: 0, options, link_defs: HashMap::new(), footnote_defs: HashSet::new(), trace }
    }

    fn parse_blocks(&mut self) -> Vec<Draft> {
        let mut blocks: Vec<Draft> = Vec::new();
        while self.i < self.source.len() {
            if is_sep_line(self.line()) {
                self.i += 1;
            } else if let Some((label, lr, next)) = parse_link_ref_at(&self.source.lines, self.i, self.options.max_link_paren_depth) {
                self.add_link_def(label, lr);
                self.trace.span(BlockSpan::plain("link_ref", self.i, next));
                self.i = next;
            } else if parse_attr_line(self.line()).is_some() {
                blocks.push(Draft::paragraph(self.line().trim().to_string(), self.i, self.i + 1));
                self.i += 1;
            } else { blocks.extend(self.container_block()); }
        }
        enforce_ordered_lists(&mut blocks);
        bind_ials(blocks, &mut self.trace)
    }

    fn add_link_def(&mut self, label: String, link_ref: LinkRef) { self.link_defs.entry(normalize_label(&label)).or_insert(link_ref); }

    fn line(&self) -> &str { self.source.line(self.i) }

    fn container_block(&mut self) -> Vec<Draft> {
        let mut builder = ContainerBuilder::new(self.options, self.trace.level >= TraceLevel::Full);
        let mut nonblank = self.i + 1;
        while self.i < self.source.len() {
            let line = self.line();
            if nonblank <= self.i { nonblank = self.i + 1; }
            while nonblank < self.source.len() && self.source.line(nonblank).trim().is_empty() { nonblank += 1; }
            let next_nonblank = self.source.get(nonblank);
            builder.cur_line = self.i;
            if !builder.feed_line(line, next_nonblank) { break; }
            self.i += 1;
        }
        if self.trace.level >= TraceLevel::Full {
            for &(line, cs) in &builder.content_starts { if let Some(slot) = self.trace.content_starts.get_mut(line) { *slot = cs; } }
            self.trace.syntax.append(&mut builder.syntax);
        }
        builder.trace_unclosed(&mut self.trace);
        builder.finish(self, self.i)
    }
}

/// Append the spans of `blocks` and everything nested in them to `out`, parents before children: each draft's span with its depth and the kind its final block reports. A heading that opens a panel is its title.
fn draft_spans(blocks: Vec<Draft>, depth: usize, out: &mut Vec<BlockSpan>, ctx: &InlineContext<'_>, level: TraceLevel, recurse: bool) {
    let details = level >= TraceLevel::Blocks;
    for draft in blocks {
        let kind = match &draft.block {
            DraftBlock::Paragraph { .. } => "paragraph", DraftBlock::Heading { .. } => "heading", DraftBlock::BlockQuote { .. } => "block_quote",
            DraftBlock::List { .. } => "list", DraftBlock::DefinitionList { .. } => "definition_list",
            DraftBlock::CodeBlock { .. } | DraftBlock::Script { .. } => "code_block", DraftBlock::Html { .. } => "html_block",
            DraftBlock::ThematicBreak { .. } => "thematic_break", DraftBlock::Table { .. } => "table", DraftBlock::Div { .. } => "div",
            DraftBlock::Math { .. } => "math_block", DraftBlock::Raw { .. } => "raw_block", DraftBlock::TemplateToken(_) => "template_token",
            DraftBlock::Footnote { .. } => "footnote_def", DraftBlock::HtmlContainer { .. } => "html_container"
        };
        let mut span = BlockSpan::plain(kind, draft.start, draft.end);
        span.depth = depth;
        if let DraftBlock::Heading { level, .. } = draft.block { span.level = Some(level); }
        if !details {
            out.push(span);
            if recurse { for children in draft.block.into_children() { draft_spans(children, depth + 1, out, ctx, level, recurse); } }
            continue;
        }
        if let Some(fence) = draft.fence {
            span.fence_start = Some(fence.start);
            span.fence_end = fence.end;
            span.info = fence.info;
            span.info_has_attrs = fence.info_has_attrs;
        }
        let mut block = draft.block;
        span.attrs = block.attrs_mut().map(mem::take);
        span.id = span.attrs.as_ref().and_then(|attrs| attrs.id.clone());
        match &mut block {
            DraftBlock::Heading { text, .. } | DraftBlock::Raw { text, .. } => span.text = Some(mem::take(text)),
            DraftBlock::Math { tex, .. } => span.text = Some(mem::take(tex)),
            DraftBlock::CodeBlock { lang, text, .. } => {
                span.lang = lang.take();
                span.text = Some(mem::take(text));
            }
            DraftBlock::Script { lang, text } => {
                span.lang = Some(mem::take(lang));
                span.text = Some(mem::take(text));
            }
            DraftBlock::Table { caption, .. } => span.caption = caption.take(),
            DraftBlock::Paragraph { text, .. } if ctx.options.implicit_figures && text.starts_with("![") => {
                // Trace-only probing owns its notes; document finalization parses independently.
                let attrs = span.attrs.take().unwrap_or_default();
                match finalize_paragraph(attrs, text, &ctx.scratch()) {
                    Block::Figure { attrs, caption, body, .. } => {
                        span.kind = "figure";
                        span.text = Some(crate::plain(&caption));
                        span.id = attrs.id.clone();
                        span.attrs = Some(attrs);
                        if let [Block::Paragraph { children, .. }] = body.as_slice() && let [Inline::Image { url, title, .. }] = children.as_slice() {
                            span.url = Some(url.clone());
                            span.title = title.clone();
                        }
                    }
                    Block::Paragraph { attrs, .. } => span.attrs = Some(attrs),
                    _ => unreachable!(),
                }
            }
            DraftBlock::TemplateToken(t) => {
                span.syntax = Some(mem::take(&mut t.syntax));
                span.body = Some(mem::take(&mut t.body));
                span.token_kind = Some(t.kind);
                span.token_name = Some(mem::take(&mut t.name));
                span.token_form = Some(t.form);
            }
            DraftBlock::Div { children, .. } => {
                if let Some(attrs) = &span.attrs && let Some(panel) = Panel::from_attrs(attrs).map(|p| crate::render::panel_attrs(&p)) {
                    span.kind = "panel";
                    span.panel = Some(panel);
                    span.panel_title = children.first().filter(|c| matches!(c.block, DraftBlock::Heading { .. })).map(|c| c.start);
                }
            }
            _ => {}
        }
        let titled = span.panel_title.is_some();
        out.push(span);
        if recurse {
            let first = out.len();
            for children in block.into_children() { draft_spans(children, depth + 1, out, ctx, level, recurse); }
            if titled && first < out.len() { out[first].kind = "panel_title"; }
        }
    }
}

/// Move the footnote definitions in `blocks`, at any depth, into `out` in parse order.
fn take_footnotes(blocks: &mut Vec<Draft>, out: &mut Vec<DraftFootnote>) {
    for mut draft in mem::take(blocks) {
        for children in draft.block.children_mut() { take_footnotes(children, out); }
        if let DraftBlock::Footnote { label, children } = draft.block { out.push(DraftFootnote { label, blocks: children }); } else { blocks.push(draft); }
    }
}

/// A block's source location: `kind` names the block type and `start`/`end` are half-open 0-based line indices into the source. Code and math blocks also carry their inner `text` (and `info`/`lang` for fences); headings carry `level`, `id`, and attr-stripped `text`, tables `id` and `caption`, implicit figures `id`, `text` (the alt), `url`, and `title`, and template tokens `syntax` and `body`.
#[derive(Clone, Debug)]
pub struct BlockSpan {
    /// Parsed attributes for blocks that carry them.
    pub attrs: Option<Attr>,
    /// Canonical panel attributes, independent of the authoring aliases used.
    pub panel: Option<Attr>,
    /// Source line of the first-child heading used as the panel title.
    pub panel_title: Option<usize>,
    /// Opening fence line for divs and code, excluding any attached attribute lists.
    pub fence_start: Option<usize>,
    /// Closing div fence line; an unclosed div has none.
    pub fence_end: Option<usize>, pub kind: &'static str, pub start: usize, pub end: usize, pub info: Option<String>,
    /// Whether the authored fence info uses the parser's attribute syntax.
    pub info_has_attrs: bool, pub lang: Option<String>, pub text: Option<String>, pub level: Option<u8>, pub id: Option<String>, pub caption: Option<String>,
    pub url: Option<String>, pub title: Option<String>, pub syntax: Option<String>, pub body: Option<String>, pub token_kind: Option<TokenKind>,
    pub token_name: Option<String>,
    /// The grammar's owner: auto tokens have inline source spans; block-only tokens do not.
    pub(crate) token_form: Option<TemplateForm>,
    /// Containers around the block: 0 at top level, plus one for each enclosing block quote, list, div, footnote, or markdown container.
    pub depth: usize,
}

impl BlockSpan {
    fn plain(kind: &'static str, start: usize, end: usize) -> Self {
        Self { attrs: None, panel: None, panel_title: None, fence_start: None, fence_end: None, kind, start, end, info: None, info_has_attrs: false, lang: None,
            text: None, level: None, id: None, caption: None, url: None, title: None, syntax: None, body: None, token_kind: None, token_name: None,
            token_form: None, depth: 0 }
    }
}

/// A glued `: caption` line for the table it directly follows: one colon (not a fenced-div `:::`), then whitespace, then non-empty caption text.
fn table_caption_line(line: &str) -> Option<&str> {
    let (byte, _) = def_marker_rest(line)?;
    let cap = line[byte..].trim();
    (!cap.is_empty()).then_some(cap)
}

fn is_sep_line(line: &str) -> bool { let t = line.trim(); t.is_empty() || t == "^" }

pub fn parse_block_spans(src: &str, options: &Options) -> Vec<BlockSpan> {
    parse_source(src, options, TraceLevel::Blocks, if options.nested_spans { SpanMode::All } else { SpanMode::TopLevel }).trace.spans
}

pub(crate) fn parse_block_boundaries(src: &str, options: &Options) -> Vec<BlockSpan> {
    parse_source(src, options, TraceLevel::Boundaries, if options.nested_spans { SpanMode::All } else { SpanMode::TopLevel }).trace.spans
}

fn merge_def_lists(drafts: Vec<Draft>, contiguous: bool) -> Vec<Draft> {
    let mut out: Vec<Draft> = Vec::with_capacity(drafts.len());
    for mut draft in drafts {
        if let DraftBlock::DefinitionList { attrs, items } = &mut draft.block
            && let Some(Draft { end, block: DraftBlock::DefinitionList { attrs: last_attrs, items: last_items }, .. }) = out.last_mut()
            && if contiguous { *end == draft.start } else { last_attrs == attrs } {
                last_items.append(items);
                *end = draft.end;
                continue;
            }
        out.push(draft);
    }
    out
}

/// Bind each attribute line to the block it touches, above it first and then below, and join neighbouring definition lists. A line that touches neither stays a paragraph.
fn bind_ials(drafts: Vec<Draft>, trace: &mut Trace) -> Vec<Draft> {
    let merged = merge_def_lists(drafts, true);
    let mut blocks: Vec<Draft> = Vec::with_capacity(merged.len());
    let mut drafts = merged.into_iter().peekable();
    while let Some(draft) = drafts.next() {
        let DraftBlock::Paragraph { attrs, text } = &draft.block else { blocks.push(draft); continue; };
        let Some(line) = parse_attr_line(text) else { blocks.push(draft); continue; };
        // Any attribute lines above this one have already bound to it.
        let mut attrs = attrs.clone();
        attrs.merge(&line);
        let target = if let Some(previous) = blocks.last_mut() && previous.end == draft.start && previous.block.attrs_mut().is_some() {
            Some(previous)
        } else if let Some(next) = drafts.peek_mut() && next.start == draft.end && next.block.attrs_mut().is_some() { Some(next) }
        else { None };
        if let Some(target) = target {
            target.block.attrs_mut().unwrap().merge(&attrs);
            target.start = target.start.min(draft.start);
            target.end = target.end.max(draft.end);
            for line in draft.start..draft.end { trace.line_syntax(line, SyntaxScope::Attr); }
        } else { blocks.push(draft); }
    }
    merge_def_lists(blocks, false)
}

/// A resumable numbered-list chain within one block sequence: the last item number, the latest segment's position, the section level when the chain opened, and whether the chain spans more than one segment.
struct OlChain { last_num: usize, seg: usize, section_level: u8, chained: bool }

/// Enforce the dialect's numbered-list rules on one block sequence (containers have already been enforced bottom-up before IAL binding). A numbered list opens only at 1; a segment whose first number continues the live chain (== or +1 vs its last item) resumes it; any other opener reverts to paragraph text, as does a chain holding a single item in total. A chain stops being resumable at a heading at or above the section level where it opened, or when another list takes its place.
fn enforce_ordered_lists(blocks: &mut Vec<Draft>) {
    let mut chain: Option<OlChain> = None;
    let mut section_level = u8::MAX;
    let mut revert = vec![false; blocks.len()];
    let mut any_revert = false;
    for i in 0..blocks.len() {
        match &blocks[i].block {
            DraftBlock::Heading { level, .. } => {
                if chain.as_ref().is_some_and(|c| *level <= c.section_level) { any_revert |= end_chain(chain.take(), blocks, &mut revert); }
                section_level = *level;
            }
            DraftBlock::List { ordered: true, items, .. } => {
                let first = items[0].num;
                let last = items[items.len() - 1].num;
                chain = match chain.take() {
                    Some(mut c) if first == c.last_num || first == c.last_num + 1 => {
                        c.chained = true;
                        c.seg = i;
                        c.last_num = last;
                        Some(c)
                    }
                    prev if first == 1 => {
                        any_revert |= end_chain(prev, blocks, &mut revert);
                        Some(OlChain { last_num: last, seg: i, section_level, chained: false })
                    }
                    prev => {
                        revert[i] = true;
                        any_revert = true;
                        prev
                    }
                };
            }
            DraftBlock::List { .. } => any_revert |= end_chain(chain.take(), blocks, &mut revert),
            _ => {}
        }
    }
    any_revert |= end_chain(chain.take(), blocks, &mut revert);
    if !any_revert { return; }
    for (i, draft) in mem::take(blocks).into_iter().enumerate() {
        if revert[i] && let DraftBlock::List { items, tight, .. } = draft.block { blocks.extend(revert_list(items, tight)); } else { blocks.push(draft); }
    }
}

fn end_chain(chain: Option<OlChain>, blocks: &[Draft], revert: &mut [bool]) -> bool {
    if let Some(c) = chain && !c.chained && let DraftBlock::List { items, .. } = &blocks[c.seg].block && items.len() == 1 { revert[c.seg] = true; return true; }
    false
}

/// Give reverted items back their markers as paragraph text. In a tight list the lines were adjacent, so they read as one paragraph.
fn revert_list(items: Vec<DraftListItem>, tight: bool) -> Vec<Draft> {
    let mut out: Vec<Draft> = items.into_iter().flat_map(revert_item).collect();
    if tight { merge_adjacent_paragraphs(&mut out); }
    out
}

fn merge_adjacent_paragraphs(blocks: &mut Vec<Draft>) {
    for draft in mem::take(blocks) {
        if let DraftBlock::Paragraph { attrs, text } = &draft.block
            && let Some(Draft { end, block: DraftBlock::Paragraph { attrs: prev_attrs, text: prev }, .. }) = blocks.last_mut() {
                prev.push('\n');
                prev.push_str(text);
                prev_attrs.merge(attrs);
                *end = draft.end;
                continue;
            }
        blocks.push(draft);
    }
}

/// Give a reverted item back its marker. A paragraph that starts on the marker line takes the raw first line in place of its stripped one; otherwise the marker line becomes a paragraph of its own.
fn revert_item(item: DraftListItem) -> Vec<Draft> {
    let mut blocks = item.blocks.into_iter().peekable();
    let mut out = Vec::new();
    if let Some(Draft { start, end, fence, block: DraftBlock::Paragraph { attrs, text } }) =
        blocks.next_if(|d| d.start == item.line && matches!(d.block, DraftBlock::Paragraph { .. })) {
            let text = match text.split_once('\n') { Some((_, rest)) => format!("{}\n{}", item.raw_first, rest), None => item.raw_first };
            out.push(Draft { start, end, fence, block: DraftBlock::Paragraph { attrs, text } });
        } else { out.push(Draft::paragraph(item.raw_first, item.line, item.line + 1)); }
    out.extend(blocks);
    out
}

struct ContainerBuilder<'a> {
    nodes: Vec<BuildNode>, stack: Vec<usize>, options: &'a Options, leaf_open: bool, pending_blank_items: Vec<usize>, cur_line: usize, record_trace: bool,
    /// Byte offset of the current chain content within the raw line.
    cur_offset: usize, content_starts: Vec<(usize, usize)>, syntax: Vec<SyntaxRange>,
}

struct BuildNode { kind: BuildKind, children: Vec<usize>, start_line: usize }

#[derive(Clone, Copy)]
enum Strip { Quote, Indent(usize) }

impl Strip {
    fn apply(self, content: &mut String) -> bool {
        match self {
            Strip::Quote => quoted(content).map(|inner| *content = inner).is_some(), Strip::Indent(_) if content.trim().is_empty() => { content.clear(); true }
            Strip::Indent(width) if indent(content) >= width => { *content = strip_indent(content, width); true } Strip::Indent(_) => false
        }
    }
}

fn is_blank_in(strips: &[Strip], line: &str) -> bool {
    if strips.is_empty() { return line.trim().is_empty(); }
    let mut content = line.to_string();
    for &strip in strips { if !strip.apply(&mut content) { break; } }
    content.trim().is_empty()
}

enum BuildKind {
    HtmlContainer {
        /// Element name; a lone `</tag>` line closes the container.
        tag: String,
        /// The `</tag>` line; `None` while open or when the input ends first.
        close_line: Option<usize>,
        /// Set when the container suspends a balanced raw HTML block (`<td markdown="1">`): the tag and its depth, resumed on close.
        resume: Option<(String, usize)>,
    },
    Root,
    BlockQuote,
    List { ordered: bool, start: usize, kind: char, last_num: usize },
    ListItem { attrs: Attr, checked: Option<bool>, content_indent: usize, loose: bool, num: usize, raw_first: String },
    Footnote { label: String },
    DefinitionList { item: DraftDefinitionItem },
    Div { attrs: Attr, fence_len: usize, close_line: Option<usize> },
    FencedCode { ch: char, len: usize, fence_indent: usize, info: String, text: String, closed: bool },
    Math { close: &'static str, attrs: Attr, tex: String, closed: bool },
    Paragraph { lines: Vec<String> },
    Heading { level: u8, attrs: Attr, text: String },
    ThematicBreak,
    IndentedCode { text: String },
    HtmlBlock { end: HtmlBlockEnd, raw: String, closed: bool },
    Table { attrs: Attr, aligns: Vec<Align>, head: Vec<DraftTableRow>, rows: Vec<DraftTableEntry>, trim_leading_body_pipe: bool, caption: Option<String> },
}

impl<'a> ContainerBuilder<'a> {
    fn new(options: &'a Options, record: bool) -> Self {
        Self { nodes: vec![BuildNode { kind: BuildKind::Root, children: Vec::new(), start_line: 0 }], stack: vec![0], options, leaf_open: false,
            pending_blank_items: Vec::new(), cur_line: 0, record_trace: record, cur_offset: 0, content_starts: Vec::new(), syntax: Vec::new() }
    }

    /// Record where content starts on the current raw line, from the stripped remainder: syntax coloring and scan segments both key off it. Suffix-matched; a tab-expanded indent (not a suffix) rounds down to the straddling tab, erring toward scanning a harmless space.
    fn note_content(&mut self, line: &str, content: &str) {
        if !self.record_trace { return; }
        let cs = if content.is_empty() { line.len() } else if line.ends_with(content) { line.len() - content.len() } else { line.find('\t').unwrap_or(0) };
        self.cur_offset = cs;
        self.content_starts.push((self.cur_line, cs));
    }

    /// Record a classified syntax range at in-line offsets on the current line. Callers pass offsets relative to the string they hold plus `self.cur_offset`.
    fn note_syntax(&mut self, start: usize, end: usize, scope: SyntaxScope) {
        if self.record_trace && start < end { self.syntax.push(SyntaxRange { line: self.cur_line, start, end, scope }); }
    }

    /// The in-line offset of `line`'s first nonblank character.
    fn lead(&self, line: &str) -> usize { self.cur_offset + line.len() - line.trim_start().len() }

    /// Record all of `line` but the blanks around it.
    fn note_line(&mut self, line: &str, scope: SyntaxScope) { self.note_syntax(self.lead(line), self.cur_offset + line.trim_end().len(), scope); }

    /// Record the marker that starts `line`, `len` bytes long.
    fn note_marker(&mut self, line: &str, len: usize, scope: SyntaxScope) {
        let lead = self.lead(line);
        self.note_syntax(lead, lead + len, scope);
    }

    /// The recorded content start for an earlier line this pass (0 when never fed, matching the trace default).
    fn recorded_cs(&self, line: usize) -> usize { self.content_starts.iter().rev().find(|&&(l, _)| l == line).map(|&(_, cs)| cs).unwrap_or(0) }

    fn feed_line(&mut self, line: &str, next_nonblank: Option<&str>) -> bool {
        let mut content = line.to_string();
        self.match_containers(&mut content);
        self.note_content(line, &content);
        if self.feed_open_fenced_code(&content) || self.feed_open_math(&content) || self.feed_closing_div(&content) || self.feed_open_html_block(&content)
            || self.feed_closing_html_container(&content) || self.feed_open_indented_code(&content, next_nonblank) { return true; }
        self.close_finished_list(&content, next_nonblank);
        if self.at_root_after_complete_block() && !self.leaf_open { return false; }
        if content.trim().is_empty() {
            if self.stack.len() == 1 { return false; }
            if self.current_is_list() { return true; }
            self.mark_blank();
            self.leaf_open = false;
            return true;
        }
        if !self.open_starters(&mut content) { return false; }
        self.note_content(line, &content);
        if content.trim().is_empty() { self.leaf_open = false; return true; }
        self.mark_content();
        self.append_leaf(&content);
        true
    }

    /// Strip the syntax of container `idx` from the front of `content`. False when the line isn't inside that container.
    fn enter(&self, idx: usize, content: &mut String) -> bool {
        match &self.nodes[idx].kind {
            BuildKind::BlockQuote => Strip::Quote.apply(content), BuildKind::List { .. } | BuildKind::Div { .. } | BuildKind::HtmlContainer { .. } => true,
            BuildKind::ListItem { content_indent, .. } => Strip::Indent(*content_indent).apply(content),
            BuildKind::Footnote { .. } => Strip::Indent(4).apply(content), _ => false
        }
    }

    /// Close the containers that don't hold this line, and strip the syntax of those that do.
    fn match_containers(&mut self, content: &mut String) {
        let mut matched = 1;
        while let Some(&idx) = self.stack.get(matched) {
            let empty_item = matches!(self.nodes[idx].kind, BuildKind::ListItem { .. }) && content.trim().is_empty() && !self.item_has_content(idx);
            if empty_item || !self.enter(idx, content) { break; }
            matched += 1;
        }
        self.stack.truncate(matched);
        self.refresh_leaf_open();
    }

    /// `line` as `containers` would leave it, if it's inside all of them.
    fn content_in(&self, containers: &[usize], line: &str) -> Option<String> {
        let mut content = line.to_string();
        containers.iter().all(|&idx| self.enter(idx, &mut content)).then_some(content)
    }

    fn close_finished_list(&mut self, content: &str, next_nonblank: Option<&str>) {
        let Some((&idx, outer)) = self.stack.split_last() else { return };
        let BuildKind::List { .. } = self.nodes[idx].kind else { return };
        let continues = |line: &str| list_marker(line).is_some_and(|marker| self.list_matches(idx, marker));
        if content.trim().is_empty() && next_nonblank.and_then(|next| self.content_in(&outer[1..], next)).is_some_and(|next| continues(&next)) {
            self.pending_blank_items = self.nodes[idx].children.last().copied().into_iter().collect();
            return;
        }
        if !thematic_line(content) && continues(content) { return; }
        self.stack.pop();
        self.refresh_leaf_open();
    }

    fn open_starters(&mut self, content: &mut String) -> bool {
        while self.can_nest() && !thematic_line(content) {
            if let Some(inner) = quoted(content) {
                self.open_container(BuildKind::BlockQuote);
                *content = inner;
                continue;
            }
            let Some(marker) = list_marker(content) else { break };
            if self.leaf_open && !list_interrupts_paragraph(content) { break; }
            if !self.stack.last().is_some_and(|&idx| self.list_matches(idx, marker)) {
                if self.at_root_after_complete_block() { return false; }
                self.open_container(BuildKind::List { ordered: marker.ordered, start: marker.start, last_num: marker.start, kind: marker.kind });
            }
            self.open_list_item(marker, content);
        }
        true
    }

    fn open_node(&mut self, kind: BuildKind) -> usize {
        let idx = self.nodes.len();
        self.nodes.push(BuildNode { kind, children: Vec::new(), start_line: self.cur_line });
        self.nodes[*self.stack.last().unwrap()].children.push(idx);
        idx
    }

    fn open_container(&mut self, kind: BuildKind) {
        self.mark_content();
        let idx = self.open_node(kind);
        self.stack.push(idx);
    }

    /// Open an item in the list at the stack's tip, leaving `content` as the item's first line.
    fn open_list_item(&mut self, marker: Marker, content: &mut String) {
        let list = *self.stack.last().unwrap();
        self.loosen(self.nodes[list].children.last().copied());
        if let BuildKind::List { last_num, .. } = &mut self.nodes[list].kind { *last_num = marker.start; }
        let first = strip_marker_content(content, marker);
        let raw_first = mem::replace(content, first);
        let (attrs, checked) = prepare_list_item(content);
        self.open_container(BuildKind::ListItem { attrs, checked, content_indent: marker.content_indent, loose: false, num: marker.start, raw_first });
    }

    /// Make `item` loose if a blank line was waiting for more content in it.
    fn loosen(&mut self, item: Option<usize>) {
        if let Some(item) = item && self.pending_blank_items.contains(&item) && let BuildKind::ListItem { loose, .. } = &mut self.nodes[item].kind {
            *loose = true;
        }
        self.pending_blank_items.clear();
    }

    fn append_leaf(&mut self, line: &str) {
        self.leaf_open = if self.append_table_row(line) || self.append_definition_marker(line) || self.convert_paragraph_to_table(line)
            || self.convert_paragraph_to_definition_list(line) || self.append_paragraph_continuation(line) || self.open_fenced_code(line)
            || self.open_math(line) { true }
        else if self.open_fenced_div(line) { false }
        else if self.open_footnote(line) || self.open_indented_code(line) { true }
        else if self.open_html_container(line) { false }
        else if self.open_html_block(line) { true }
        else if self.open_atx_heading(line) { false }
        else if thematic_line(line) {
                self.note_line(line, SyntaxScope::Punct);
                self.open_node(BuildKind::ThematicBreak);
                false
            } else { self.open_node(BuildKind::Paragraph { lines: vec![line.into()] }); true };
    }

    fn append_paragraph_continuation(&mut self, line: &str) -> bool {
        let templates = &self.options.templates;
        let Some(BuildKind::Paragraph { lines }) = self.open_leaf() else { return false };
        // Each attribute line stands alone until `bind_ials` finds its block.
        if parse_attr_line(&lines[0]).is_some() { return false; }
        if paragraph_interrupts(line) || line_token(line, templates).is_some() || lines.len() == 1 && line_token(&lines[0], templates).is_some() {
            return false;
        }
        lines.push(line.into());
        true
    }

    fn convert_paragraph_to_table(&mut self, line: &str) -> bool {
        let Some(BuildKind::Paragraph { lines }) = self.open_leaf() else { return false };
        let Some(header_line) = lines.last().cloned() else { return false };
        let Some(header) = split_table_row(&header_line) else { return false };
        let Some((aligns, attrs)) = parse_table_separator(line) else { return false };
        if header.len() != aligns.len() { return false; }
        lines.pop();
        let whole = lines.is_empty();
        let header_no = self.cur_line.saturating_sub(1);
        if self.record_trace {
            self.note_line(line, SyntaxScope::Punct);
            let base = self.recorded_cs(header_no);
            for p in table_pipe_offsets(&header_line) {
                self.syntax.push(SyntaxRange { line: header_no, start: base + p, end: base + p + 1, scope: SyntaxScope::Punct });
            }
        }
        let table = BuildKind::Table { attrs, caption: None, head: vec![draft_inline_table_row(header, &aligns)], aligns, rows: Vec::new(),
            trim_leading_body_pipe: header_line.trim_start().starts_with('|') };
        if whole { *self.last_leaf().unwrap() = table; } else {
            let idx = self.open_node(table);
            self.nodes[idx].start_line = header_no;
        }
        true
    }

    fn append_table_row(&mut self, line: &str) -> bool {
        let templates = &self.options.templates;
        let Some(BuildKind::Table { attrs, aligns, rows, trim_leading_body_pipe, caption, .. }) = self.open_leaf() else { return false };
        if caption.is_none() && let Some(cap) = table_caption_line(line) {
            let (text, cattrs) = strip_trailing_attr(cap);
            attrs.merge(&cattrs);
            *caption = Some(text);
            self.note_marker(line, 1, SyntaxScope::Punct);
            return true;
        }
        if let Some(token) = line_token(line, templates) && token.kind.is_marker() { rows.push(DraftTableEntry::Token(token)); return true; }
        if line.trim().is_empty() || (starts_block(line) && !line.contains('|')) { return false; }
        if let Some(a) = parse_attr_line(line) {
            attrs.merge(&a);
            self.note_line(line, SyntaxScope::Attr);
            return true;
        }
        let mut row = split_table_body_row(line, *trim_leading_body_pipe);
        row.resize(aligns.len(), String::new());
        rows.push(DraftTableEntry::Row(draft_inline_table_row(row, aligns)));
        for p in table_pipe_offsets(line) { self.note_syntax(self.cur_offset + p, self.cur_offset + p + 1, SyntaxScope::Punct); }
        true
    }

    fn append_definition_marker(&mut self, line: &str) -> bool {
        let Some(BuildKind::DefinitionList { item }) = self.open_leaf() else { return false };
        let Some(definition) = def_marker(line) else { return false };
        item.definitions.push(definition);
        self.note_marker(line, 1, SyntaxScope::Punct);
        true
    }

    // Dialect: definition lists are a leaf block. Glued term lines (the open
    // paragraph) plus glued single-line `: definition` lines; no block
    // continuations, always tight. A blank line ends the run.
    fn convert_paragraph_to_definition_list(&mut self, line: &str) -> bool {
        let Some(definition) = def_marker(line) else { return false };
        let Some(leaf @ BuildKind::Paragraph { .. }) = self.open_leaf() else { return false };
        let BuildKind::Paragraph { lines } = leaf else { unreachable!() };
        if parse_attr_line(&lines[0]).is_some() { return false; }
        let terms = lines.iter().map(|line| line.trim()).filter(|line| !line.is_empty()).map(str::to_string).collect();
        *leaf = BuildKind::DefinitionList { item: DraftDefinitionItem { terms, definitions: vec![definition] } };
        self.note_marker(line, 1, SyntaxScope::Punct);
        true
    }

    fn open_footnote(&mut self, line: &str) -> bool {
        if !self.can_nest() { return false; }
        let Some((label, first)) = footnote_start(line) else { return false };
        self.note_marker(line, "[^]:".len() + label.len(), SyntaxScope::Link);
        self.open_container(BuildKind::Footnote { label });
        self.leaf_open = false;
        if !first.is_empty() {
            self.cur_offset += line.len() - first.len();
            self.append_leaf(&first);
        }
        true
    }

    fn open_fenced_div(&mut self, line: &str) -> bool {
        if !self.can_nest() { return false; }
        let Some((fence_len, attrs)) = fenced_div_start(line) else { return false };
        let info = &line.trim_start()[fence_len..];
        self.note_marker(line, fence_len, SyntaxScope::Punct);
        let info_start = self.lead(line) + fence_len + info.len() - info.trim_start().len();
        self.note_syntax(info_start, info_start + info.trim().len(), SyntaxScope::Attr);
        self.open_container(BuildKind::Div { attrs, fence_len, close_line: None });
        true
    }

    /// A `:::` line closes its fenced div even when a list or other container is still open inside it (innermost matching div wins), but never while an open leaf (e.g. a code fence) owns the line: this runs after the leaf feeders in `feed_line`.
    fn feed_closing_div(&mut self, line: &str) -> bool {
        let Some(depth) = self.stack.iter().rposition(|&idx| {
            matches!(&self.nodes[idx].kind,
                BuildKind::Div { fence_len, .. } if fenced_div_close(line, *fence_len))
        }) else { return false; };
        self.note_line(line, SyntaxScope::Punct);
        if let BuildKind::Div { close_line, .. } = &mut self.nodes[self.stack[depth]].kind { *close_line = Some(self.cur_line); }
        self.stack.truncate(depth);
        self.leaf_open = false;
        true
    }

    /// A line that is exactly one subset container open tag carrying `markdown="1"` opens a markdown container: the attribute is consumed, interior lines parse as ordinary Markdown (per-element and non-inheriting: nested raw HTML stays raw unless it opts in itself), and a lone `</tag>` line closes it. The tag survives as raw HTML around the parsed content. A tag closed on its own line stays part of an ordinary raw block.
    fn open_html_container(&mut self, line: &str) -> bool {
        if !self.can_nest() { return false; }
        let Some((tag, open)) = markdown_open_tag(line.trim()) else { return false };
        self.note_line(line, SyntaxScope::Punct);
        self.open_container(BuildKind::HtmlContainer { tag, close_line: None, resume: None });
        self.open_raw_line(&open);
        true
    }

    /// Add a line of raw HTML that later lines can't continue.
    fn open_raw_line(&mut self, line: &str) { self.open_node(BuildKind::HtmlBlock { end: HtmlBlockEnd::BlankLine, raw: format!("{line}\n"), closed: true }); }

    /// `</tag>` closes the innermost markdown container. A container opened at a raw HTML suspension point (`<td markdown="1">`) accepts trailing raw content on the close line (`</td></tr>`) and resumes the suspended balanced block, the closer itself rejoining the raw text.
    fn feed_closing_html_container(&mut self, line: &str) -> bool {
        let Some(depth) = self.stack.iter().rposition(|&idx| matches!(self.nodes[idx].kind, BuildKind::HtmlContainer { .. })) else { return false };
        let BuildKind::HtmlContainer { tag, resume, close_line, .. } = &mut self.nodes[self.stack[depth]].kind else { return false };
        let closer = format!("</{tag}>");
        let Some(rest) = line.trim_start().strip_prefix(&closer) else { return false };
        if resume.is_none() && !rest.trim().is_empty() { return false; }
        *close_line = Some(self.cur_line);
        let resume = resume.clone();
        self.note_marker(line, closer.len(), SyntaxScope::Punct);
        self.stack.truncate(depth + 1);
        if resume.is_none() { self.open_raw_line(&closer); }
        self.stack.truncate(depth);
        self.leaf_open = false;
        if let Some((tag, mut depth)) = resume {
            let raw = format!("{closer}{rest}\n");
            update_html_tag_depth(&raw, &tag, &mut depth);
            self.leaf_open = depth > 0;
            self.open_node(BuildKind::HtmlBlock { end: HtmlBlockEnd::BalancedTag { tag, depth }, raw, closed: depth == 0 });
        }
        true
    }

    /// Record `Unclosed` events for constructs whose explicit closer never arrived: the containers still on the stack when input ran out, plus the leaf still open under the stack tip. A leaf terminated earlier by a container close is legal CommonMark and not reported.
    fn trace_unclosed(&self, trace: &mut Trace) {
        for &idx in self.stack.iter().skip(1) {
            let line = self.nodes[idx].start_line;
            if let BuildKind::Div { fence_len, .. } = &self.nodes[idx].kind { trace.unclosed(line, "fenced div", &":".repeat(*fence_len)); }
            if let BuildKind::HtmlContainer { tag, resume, .. } = &self.nodes[idx].kind {
                trace.unclosed(line, "markdown container", &format!("</{tag}>"));
                if let Some((rtag, _)) = resume { trace.unclosed(line, "raw HTML block", &format!("</{rtag}>")); }
            }
        }
        if let Some(idx) = self.last_child() {
            let line = self.nodes[idx].start_line;
            match &self.nodes[idx].kind {
                BuildKind::FencedCode { ch, len, closed: false, .. } => { trace.unclosed(line, "fenced code block", &ch.to_string().repeat(*len)); }
                BuildKind::Math { close, closed: false, .. } => { trace.unclosed(line, "math block", close); }
                BuildKind::HtmlBlock { end: HtmlBlockEnd::Comment, closed: false, .. } => { trace.unclosed(line, "raw HTML block", "-->"); }
                BuildKind::HtmlBlock { end: HtmlBlockEnd::BalancedTag { tag, .. }, closed: false, .. } => {
                    trace.unclosed(line, "raw HTML block", &format!("</{tag}>"));
                }
                _ => {}
            }
        }
    }

    fn open_atx_heading(&mut self, line: &str) -> bool {
        if indent(line) > 3 { return false; }
        let t = line.trim_start();
        let n = t.as_bytes().iter().take_while(|b| **b == b'#').count();
        if !(1..=6).contains(&n) || (t.len() > n && !t.as_bytes()[n].is_ascii_whitespace()) { return false; }
        let body = t[n..].trim().to_string();
        let (mut text, attrs) = strip_trailing_attr(&body);
        if let Some(pos) = closing_hashes(&text) { text = text[..pos].trim_end().to_string(); }
        self.note_marker(line, n, SyntaxScope::Punct);
        if let Some((open, aend)) = trailing_attr_span(line) { self.note_syntax(self.cur_offset + open, self.cur_offset + aend, SyntaxScope::Attr); }
        self.open_node(BuildKind::Heading { level: n as u8, attrs, text });
        true
    }

    fn open_indented_code(&mut self, line: &str) -> bool {
        if indent(line) < 4 { return false; }
        self.open_node(BuildKind::IndentedCode { text: indented_code_line(line) });
        true
    }

    fn feed_open_indented_code(&mut self, line: &str, next_nonblank: Option<&str>) -> bool {
        if !matches!(self.last_leaf(), Some(BuildKind::IndentedCode { .. })) { return false; }
        // Blank lines belong to the code only when more of it follows.
        let next = if line.trim().is_empty() { next_nonblank.and_then(|next| self.content_in(&self.stack[1..], next)) } else { Some(line.into()) };
        if next.is_none_or(|next| indent(&next) < 4) { return false; }
        if let Some(BuildKind::IndentedCode { text }) = self.last_leaf() { text.push_str(&indented_code_line(line)); }
        self.leaf_open = true;
        true
    }

    fn open_html_block(&mut self, line: &str) -> bool {
        let t = line.trim_start();
        let Some((end, closed)) = balanced_html_block_start(t).or_else(|| {
            let end = html_block_end(t)?;
            let closed = matches!(end, HtmlBlockEnd::Comment) && comment_end(t).is_some();
            Some((end, closed))
        }) else { return false; };
        self.open_node(BuildKind::HtmlBlock { end, raw: format!("{line}\n"), closed });
        true
    }

    fn feed_open_html_block(&mut self, line: &str) -> bool {
        let can_nest = self.can_nest();
        let Some(BuildKind::HtmlBlock { end, raw, closed: closed @ false }) = self.last_leaf() else { return false };
        if can_nest && let HtmlBlockEnd::BalancedTag { tag, depth } = end && let Some((prefix, (inner, open))) = split_markdown_open_tag(line.trim_end()) {
            for part in [prefix, &open] {
                update_html_tag_depth(part, tag, depth);
                raw.push_str(part);
            }
            raw.push('\n');
            *closed = true;
            let resume = Some((tag.clone(), *depth));
            self.open_container(BuildKind::HtmlContainer { tag: inner, close_line: None, resume });
            self.leaf_open = false;
            return true;
        }
        let ends_before = matches!(end, HtmlBlockEnd::BlankLine) && line.trim().is_empty();
        let closes = match end {
            HtmlBlockEnd::BlankLine => ends_before, HtmlBlockEnd::Comment => line.contains("-->") || line.contains("--!>"),
            HtmlBlockEnd::BalancedTag { tag, depth } => { update_html_tag_depth(line, tag, depth); *depth == 0 }
        };
        *closed = closes;
        if !ends_before {
            raw.push_str(line);
            raw.push('\n');
        }
        self.leaf_open = !closes;
        !ends_before
    }

    fn last_child(&self) -> Option<usize> { let parent = *self.stack.last()?; self.nodes[parent].children.last().copied() }

    fn last_leaf(&mut self) -> Option<&mut BuildKind> { let idx = self.last_child()?; Some(&mut self.nodes[idx].kind) }

    /// The leaf that the next line can continue.
    fn open_leaf(&mut self) -> Option<&mut BuildKind> { if self.leaf_open { self.last_leaf() } else { None } }

    fn refresh_leaf_open(&mut self) {
        self.leaf_open = self.leaf_open && self.last_child().is_some_and(|idx| {
            matches!(
                self.nodes[idx].kind, BuildKind::Paragraph { .. } | BuildKind::Table { .. } | BuildKind::DefinitionList { .. } | BuildKind::IndentedCode { .. }
                    | BuildKind::HtmlBlock { closed: false, .. } | BuildKind::FencedCode { closed: false, .. } | BuildKind::Math { closed: false, .. }
            )
        });
    }

    fn open_fenced_code(&mut self, line: &str) -> bool {
        let Some((ch, len, fence_indent, info)) = fence_start(line, '`').or_else(|| fence_start(line, '~')) else { return false };
        self.note_marker(line, len, SyntaxScope::Punct);
        let word = info.trim_start();
        let word_start = self.lead(line) + len + (info.len() - word.len());
        let word_len = word.find(|c: char| c.is_whitespace() || c == '{').unwrap_or(word.len());
        self.note_syntax(word_start, word_start + word_len, SyntaxScope::Label);
        if let Some(brace) = word.find('{') && let Some((_, n)) = parse_braced_attr(&word[brace..]) {
            self.note_syntax(word_start + brace, word_start + brace + n, SyntaxScope::Attr);
        }
        self.open_node(BuildKind::FencedCode { ch, len, fence_indent, info: info.to_string(), text: String::new(), closed: false });
        true
    }

    fn feed_open_fenced_code(&mut self, line: &str) -> bool {
        let Some(BuildKind::FencedCode { ch, len, fence_indent, text, closed: closed @ false, .. }) = self.last_leaf() else { return false };
        let closes = fence_close(line, *ch, *len);
        *closed = closes;
        if !closes {
            text.push_str(&strip_indent(line, *fence_indent));
            text.push('\n');
        }
        self.leaf_open = !closes;
        if closes { self.note_line(line, SyntaxScope::Punct); }
        true
    }

    fn open_math(&mut self, line: &str) -> bool {
        if !matches!(self.options.math, MathMode::Brackets | MathMode::Dollars) { return false; }
        let close = match line.trim() { "\\[" => "\\]", "$$" => "$$", _ => return false };
        self.open_node(BuildKind::Math { close, attrs: Attr::default(), tex: String::new(), closed: false });
        true
    }

    fn feed_open_math(&mut self, line: &str) -> bool {
        let Some(BuildKind::Math { close, attrs, tex, closed: closed @ false }) = self.last_leaf() else { return false };
        let (text, line_attrs) = strip_trailing_attr(line.trim());
        let closes = text == *close;
        *closed = closes;
        if closes { attrs.merge(&line_attrs); } else {
            tex.push_str(line);
            tex.push('\n');
        }
        self.leaf_open = !closes;
        if closes && let Some((start, end)) = trailing_attr_span(line) { self.note_syntax(self.cur_offset + start, self.cur_offset + end, SyntaxScope::Attr); }
        true
    }

    /// A blank line leaves the items around it waiting to see whether more content follows.
    fn mark_blank(&mut self) {
        let in_list = |idx: &usize| matches!(self.nodes[*idx].kind, BuildKind::ListItem { .. } | BuildKind::List { .. });
        self.pending_blank_items = self.stack.iter().rev().copied().take_while(in_list).collect();
    }

    fn mark_content(&mut self) { self.loosen(self.stack.last().copied()); }

    fn current_is_list(&self) -> bool { self.stack.last().is_some_and(|&idx| matches!(self.nodes[idx].kind, BuildKind::List { .. })) }

    fn item_has_content(&self, idx: usize) -> bool {
        self.nodes[idx].children.iter().any(|child| match &self.nodes[*child].kind {
            BuildKind::Paragraph { lines, .. } => lines.iter().any(|line| !line.trim().is_empty()), BuildKind::IndentedCode { text } => !text.is_empty(),
            BuildKind::HtmlBlock { raw, .. } => !raw.is_empty(), _ => true
        })
    }

    fn list_matches(&self, idx: usize, marker: Marker) -> bool {
        let BuildKind::List { ordered, kind, last_num, .. } = self.nodes[idx].kind else { return false };
        ordered == marker.ordered && kind == marker.kind && (!ordered || marker.start == last_num || marker.start == last_num + 1)
    }

    fn at_root_after_complete_block(&self) -> bool { self.stack.len() == 1 && !self.nodes[0].children.is_empty() }

    fn can_nest(&self) -> bool { self.stack.len() <= self.options.max_block_depth }

    fn finish(mut self, parser: &mut Parser<'_>, end: usize) -> Vec<Draft> { self.finish_children(0, None, end, &mut Vec::new(), parser) }

    /// Sanitize one raw HTML chunk when building a semantic document (`Warnings` level); trace-only parses never consume the sanitized HTML or warnings.
    fn sanitize_raw(raw: String, start_line: usize, parser: &mut Parser<'_>) -> String {
        if parser.trace.level != TraceLevel::Warnings { return raw; }
        let (raw, unclosed) = sanitize_raw_html(&raw, start_line);
        for line in unclosed { parser.trace.unclosed(line, "comment", "-->"); }
        raw
    }

    /// The children of node `idx`, each with the line where it ends: the next sibling's start, or `end` for the last.
    fn take_children(&mut self, idx: usize, end: usize) -> Vec<(usize, usize)> {
        let children = mem::take(&mut self.nodes[idx].children);
        let ends = children.iter().skip(1).map(|&next| self.nodes[next].start_line).chain([end]).collect::<Vec<_>>();
        children.into_iter().zip(ends).collect()
    }

    /// Drafts for the children of node `idx`, whose lines strip `strip` and whose content ends at line `end`. Each span runs from the child's start to the next sibling's (or `end`), cut after a closing fence or `</tag>` line and back over blank lines.
    fn finish_children(&mut self, idx: usize, strip: Option<Strip>, end: usize, strips: &mut Vec<Strip>, parser: &mut Parser<'_>) -> Vec<Draft> {
        let outer = parser.trace.prefix.len();
        if let Some(strip) = strip {
            strips.push(strip);
            match strip { Strip::Quote => parser.trace.prefix.push_str("> "), Strip::Indent(n) => { for _ in 0..n { parser.trace.prefix.push(' '); } } }
        }
        let mut out = Vec::new();
        for (child, mut end) in self.take_children(idx, end) {
            let node = &self.nodes[child];
            let close = match &node.kind { BuildKind::Div { close_line, .. } | BuildKind::HtmlContainer { close_line, .. } => *close_line, _ => None };
            if let Some(line) = close { end = end.min(line + 1); }
            let blanks = (node.start_line..end).rev().take_while(|&line| is_blank_in(strips, parser.source.line(line))).count();
            if let Some(draft) = self.finish_node(child, end - blanks, strips, parser) { out.push(draft); }
        }
        if strip.is_some() { strips.pop(); }
        parser.trace.prefix.truncate(outer);
        // The document's own blocks come from several builders, so `parse_blocks` enforces and binds them together.
        if idx == 0 { out } else { enforce_ordered_lists(&mut out); bind_ials(out, &mut parser.trace) }
    }

    fn take_kind(&mut self, idx: usize) -> BuildKind { mem::replace(&mut self.nodes[idx].kind, BuildKind::Root) }

    /// The draft for node `idx`, whose content ends at line `end`. A paragraph holding only link reference definitions has none.
    fn finish_node(&mut self, idx: usize, end: usize, strips: &mut Vec<Strip>, parser: &mut Parser<'_>) -> Option<Draft> {
        let start = self.nodes[idx].start_line;
        let kind = self.take_kind(idx);
        let details = parser.trace.level >= TraceLevel::Blocks && parser.trace.span_mode != SpanMode::None;
        let mut fence = None;
        let block = match kind {
            BuildKind::Root | BuildKind::ListItem { .. } => unreachable!("`finish` takes the root and the List arm takes its items"),
            BuildKind::BlockQuote => {
                DraftBlock::BlockQuote { attrs: Attr::default(), children: self.finish_children(idx, Some(Strip::Quote), end, strips, parser) }
            }
            BuildKind::List { ordered, start, .. } => {
                let mut tight = true;
                let mut items = Vec::new();
                for (item, end) in self.take_children(idx, end) {
                    let line = self.nodes[item].start_line;
                    let BuildKind::ListItem { attrs, checked, content_indent, loose, num, raw_first } = self.take_kind(item) else { continue };
                    tight &= !loose;
                    items.push(DraftListItem { attrs, checked, num, raw_first, line,
                        blocks: self.finish_children(item, Some(Strip::Indent(content_indent)), end, strips, parser) });
                }
                if tight { for item in &mut items { merge_adjacent_paragraphs(&mut item.blocks); } }
                DraftBlock::List { attrs: Attr::default(), ordered, start, tight, items }
            }
            BuildKind::Footnote { label } => {
                parser.footnote_defs.insert(label.clone());
                DraftBlock::Footnote { label, children: self.finish_children(idx, Some(Strip::Indent(4)), end, strips, parser) }
            }
            BuildKind::DefinitionList { item } => {
                parser.trace.region(RegionKind::ProseLines, start, end);
                DraftBlock::DefinitionList { attrs: Attr::default(), items: vec![item] }
            }
            BuildKind::HtmlContainer { .. } => DraftBlock::HtmlContainer { children: self.finish_children(idx, None, end, strips, parser) },
            BuildKind::Div { attrs, close_line, .. } => {
                if details { fence = Some(DraftFence { start, end: close_line, info: None, info_has_attrs: false }); }
                DraftBlock::Div { attrs, children: self.finish_children(idx, None, close_line.unwrap_or(end), strips, parser) }
            }
            BuildKind::FencedCode { info, text, .. } => {
                let trimmed = info.trim();
                let (block, info_has_attrs) = if let Some((name, n)) = raw_attr(trimmed) && n == trimmed.len() {
                    (DraftBlock::Raw { format: name.to_string(), text }, false)
                } else if let Some(lang) = script_fence_lang(trimmed) { (DraftBlock::Script { lang: lang.to_string(), text }, false) }
                else { let (lang, attrs, has_attrs) = parse_fence_info(&info); (DraftBlock::CodeBlock { attrs, lang, text }, has_attrs) };
                if details { fence = Some(DraftFence { start, end: None, info: Some(trimmed.to_string()), info_has_attrs }); }
                block
            }
            BuildKind::Math { tex, attrs, .. } => DraftBlock::Math { attrs, tex: tex.trim_end().to_string() },
            BuildKind::Paragraph { lines } => finish_paragraph(&lines, start, parser)?,
            BuildKind::Heading { level, attrs, text } => {
                parser.trace.region(RegionKind::ProseLines, start, start + 1);
                DraftBlock::Heading { level, attrs, text }
            }
            BuildKind::ThematicBreak => DraftBlock::ThematicBreak { attrs: Attr::default() },
            BuildKind::IndentedCode { text } => DraftBlock::CodeBlock { attrs: Attr::default(), lang: None, text },
            BuildKind::HtmlBlock { raw, .. } => {
                parser.trace.region(RegionKind::Html, start, end);
                DraftBlock::Html { raw: Self::sanitize_raw(raw, start, parser) }
            }
            BuildKind::Table { attrs, aligns, head, rows, caption, .. } => {
                parser.trace.region(RegionKind::ProseCells, start, end);
                DraftBlock::Table { attrs, aligns, head, rows, caption }
            }
        };
        Some(Draft { start, end, fence, block })
    }
}

fn finish_paragraph(lines: &[String], start_line: usize, parser: &mut Parser<'_>) -> Option<DraftBlock> {
    let mut i = 0;
    while let Some((label, link_ref, next)) = parse_link_ref_at(lines, i, parser.options.max_link_paren_depth) {
        parser.add_link_def(label, link_ref);
        for n in i..next { parser.trace.line_syntax(start_line + n, SyntaxScope::Link); }
        i = next;
    }
    if i >= lines.len() { return None; }
    // Trailing colon-marked IAL lines (`{: ...}`) glued under the paragraph bind to it;
    // that is the only paragraph attribute position (no same-line trailing lists).
    let ials: Vec<_> = lines[i + 1..].iter().rev().map_while(|line| parse_attr_line(line.trim())).collect();
    let end = lines.len() - ials.len();
    let mut attrs = Attr::default();
    for ial in ials.iter().rev() { attrs.merge(ial); }
    for n in end..lines.len() { parser.trace.line_syntax(start_line + n, SyntaxScope::Attr); }
    let joined = lines[i..end].iter().map(|line| line.trim_start()).collect::<Vec<_>>().join("\n").trim_end().to_string();
    let token = if attrs.is_empty() { line_token(&joined, &parser.options.templates) } else { None };
    if token.as_ref().is_none_or(|t| t.form != TemplateForm::Block) { parser.trace.region(RegionKind::Prose, start_line + i, start_line + end); }
    Some(token.map_or(DraftBlock::Paragraph { attrs, text: joined }, DraftBlock::TemplateToken))
}

fn line_at<S: AsRef<str>>(lines: &[S], i: usize) -> Option<&str> { lines.get(i).map(AsRef::as_ref) }

fn parse_link_ref_at<S: AsRef<str>>(lines: &[S], i: usize, max_parens: usize) -> Option<(String, LinkRef, usize)> {
    let line = line_at(lines, i)?;
    if indent(line) > 3 { return None; }
    let t = line.trim_start();
    if !t.starts_with('[') || t.starts_with("[^") { return None; }
    let (label, mut rest, mut next) = scan_link_ref_label(lines, i)?;
    if label.trim().is_empty() { return None; }
    if rest.is_empty() {
        rest = line_at(lines, next)?.trim_start().to_string();
        next += 1;
    }
    let (raw_url, used) = parse_link_destination(&rest, max_parens)?;
    let raw_tail = &rest[used..];
    if !raw_tail.is_empty() && !raw_tail.starts_with(char::is_whitespace) { return None; }
    let url = decode_entities(&unescape_backslash_punctuation(raw_url));
    let tail = raw_tail.trim_start();
    let titled = |src: &str, next| {
        let (title, tail, next) = scan_link_ref_title(src, lines, next)?;
        Some((Some(title), parse_link_ref_attrs(&tail)?, next))
    };
    let (title, attrs, next) = if starts_definition_title(tail) { titled(tail, next)? }
    else if !tail.is_empty() { (None, parse_link_ref_attrs(tail)?, next) } else {
        // A title on its own line is optional: if it isn't valid, it starts a paragraph instead.
        line_at(lines, next).filter(|line| starts_definition_title(line)).and_then(|line| titled(line, next + 1)).unwrap_or((None, Attr::default(), next))
    };
    Some((label, LinkRef { url, title, attrs }, next))
}

fn parse_link_ref_attrs(tail: &str) -> Option<Attr> {
    let tail = tail.trim();
    if tail.is_empty() { return Some(Attr::default()); }
    let (attrs, used) = parse_braced_attr(tail)?;
    tail[used..].trim().is_empty().then_some(attrs)
}

fn scan_link_ref_label<S: AsRef<str>>(lines: &[S], i: usize) -> Option<(String, String, usize)> {
    let mut line = line_at(lines, i)?.trim_start();
    let mut label = String::new();
    line = line.strip_prefix('[')?;
    let mut next = i + 1;
    loop {
        let mut escaped = false;
        for (off, ch) in line.char_indices() {
            if escaped {
                label.push(ch);
                escaped = false;
                if !valid_link_label(&label, true) { return None; }
                continue;
            }
            match ch {
                '\\' => {
                    label.push(ch);
                    escaped = true;
                }
                '[' => return None,
                ']' => {
                    let rest = line[off + 1..].strip_prefix(':')?;
                    if !valid_link_label(&label, false) { return None; }
                    return Some((label, rest.trim_start().to_string(), next));
                }
                _ => label.push(ch),
            }
            if !valid_link_label(&label, true) { return None; }
        }
        line = line_at(lines, next)?.trim_start();
        if line.is_empty() { return None; }
        label.push('\n');
        next += 1;
    }
}

fn starts_definition_title(s: &str) -> bool { matches!(s.trim_start().chars().next(), Some('"') | Some('\'') | Some('(')) }

/// Scan a quoted title that may continue over later lines, starting at `lines[next]`. Returns the title, the rest of its last line and the line after it.
fn scan_link_ref_title<S: AsRef<str>>(src: &str, lines: &[S], mut next: usize) -> Option<(String, String, usize)> {
    let mut rest = src.trim_start();
    let open = rest.chars().next()?;
    let close = match open { '"' => '"', '\'' => '\'', '(' => ')', _ => return None };
    rest = &rest[open.len_utf8()..];
    let mut title = String::new();
    loop {
        let mut chars = rest.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            if ch == close { return Some((decode_entities(&title), rest[i + ch.len_utf8()..].to_string(), next)); }
            let escaped = if ch == '\\' { chars.next_if(|(_, c)| c.is_ascii_punctuation()) } else { None };
            title.push(escaped.map_or(ch, |(_, c)| c));
        }
        rest = line_at(lines, next)?.trim_end();
        if rest.is_empty() { return None; }
        title.push('\n');
        next += 1;
    }
}

fn footnote_start(line: &str) -> Option<(String, String)> {
    if indent(line) > 3 { return None; }
    let t = line.trim_start();
    if !t.starts_with("[^") { return None; }
    let pos = t.find("]:")?;
    let label = &t[2..pos];
    if label.is_empty() || label.contains(char::is_whitespace) { return None; }
    Some((label.to_string(), t[pos + 2..].trim_start().to_string()))
}

fn closing_hashes(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = bytes.len();
    while i > 0 && bytes[i - 1] == b'#' { i -= 1; }
    if i < bytes.len() && (i == 0 || bytes[i - 1].is_ascii_whitespace()) { Some(i) } else { None }
}

fn fence_start(line: &str, ch: char) -> Option<(char, usize, usize, &str)> {
    let ind = indent(line);
    if ind > 3 { return None; }
    let t = line.trim_start();
    let b = if ch == '`' { b'`' } else { b'~' };
    let n = t.as_bytes().iter().take_while(|x| **x == b).count();
    let info = &t[n..];
    if n >= 3 { if ch == '`' && info.contains('`') { return None; } Some((ch, n, ind, info)) } else { None }
}

fn fence_close(line: &str, ch: char, len: usize) -> bool {
    if indent(line) > 3 { return false; }
    let t = line.trim_start();
    let b = if ch == '`' { b'`' } else { b'~' };
    let n = t.as_bytes().iter().take_while(|x| **x == b).count();
    n == len && t[n..].trim().is_empty()
}

fn fenced_div_start(line: &str) -> Option<(usize, Attr)> {
    if indent(line) > 3 { return None; }
    let t = line.trim_start();
    let n = t.as_bytes().iter().take_while(|b| **b == b':').count();
    if n < 3 { return None; }
    let rest0 = t[n..].trim();
    if rest0.is_empty() || rest0.chars().all(|c| c == ':') { return None; }
    let rest = rest0.trim_end_matches(':').trim();
    let mut attrs = Attr::default();
    if rest.starts_with('{') { if let Some((a, _)) = parse_braced_attr(rest) { attrs = a; } } else {
        let class = rest.split_whitespace().next().unwrap_or(rest);
        attrs.push_class(class.trim_matches(':'));
        if let Some(brace) = rest.find('{') && let Some((a, _)) = parse_braced_attr(&rest[brace..]) { attrs.merge(&a); }
    }
    Some((n, attrs))
}

fn fenced_div_close(line: &str, fence_len: usize) -> bool {
    if indent(line) > 3 { return false; }
    let t = line.trim();
    t.len() == fence_len && t.chars().all(|c| c == ':')
}

pub(crate) struct OpenTag { tag: String, pub end: usize, self_closing: bool, markdown: Option<Range<usize>> }

enum HtmlBlockEnd { BlankLine, Comment, BalancedTag { tag: String, depth: usize } }

fn html_block_end(line: &str) -> Option<HtmlBlockEnd> {
    if !line.starts_with('<') { return None; }
    if line.to_ascii_lowercase().starts_with("<!--") { return Some(HtmlBlockEnd::Comment); }
    is_md_block_html_tag(&html_tag_name(line)?).then_some(HtmlBlockEnd::BlankLine)
}

fn html_block_interrupts_paragraph(line: &str) -> bool {
    if !line.starts_with('<') { return false; }
    if line.to_ascii_lowercase().starts_with("<!--") { return true; }
    html_tag_name(line).is_some_and(|tag| is_md_block_html_tag(&tag))
}

fn html_tag_name(line: &str) -> Option<String> {
    let rest = line.strip_prefix("</").or_else(|| line.strip_prefix('<'))?;
    let end = tag_name_end(rest)?;
    let next = rest[end..].chars().next().unwrap_or('>');
    if next.is_whitespace() || next == '>' || next == '/' { Some(rest[..end].to_ascii_lowercase()) } else { None }
}

/// Subset tags that render as blocks. These open HTML blocks eagerly (with trailing content on the line) and interrupt paragraphs, like CommonMark's type-6 condition; other subset tags need a complete tag line.
fn is_md_block_html_tag(tag: &str) -> bool {
    matches!(
        tag, "blockquote" | "caption" | "dd" | "div" | "dl" | "dt" | "figcaption" | "figure" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "hr" | "li" | "ol"
            | "p" | "pre" | "section" | "table" | "tbody" | "td" | "template" | "tfoot" | "th" | "thead" | "tr" | "ul"
    )
}

pub(crate) fn is_md_phrasing_html_tag(tag: &str) -> bool {
    matches!(
        tag, "a" | "abbr" | "b" | "br" | "code" | "del" | "em" | "i" | "img" | "input" | "ins" | "kbd" | "mark" | "s" | "span" | "strong" | "sub" | "sup" | "u"
    )
}

/// The `md` raw-HTML subset: the vocabulary pure `md` can emit (minus the internal `script` carrier), the conventional phrasing tags (`u`, `kbd`, `b`, `i`, `ins`, `s`), and custom elements (any name containing `-`). Author-written tags outside this set are literal text.
pub(crate) fn is_md_html_tag(tag: &str) -> bool { tag.contains('-') || is_md_block_html_tag(tag) || is_md_phrasing_html_tag(tag) }

fn container_tag(line: &str) -> Option<OpenTag> {
    let open = parse_open_tag(line)?;
    (!open.self_closing && is_balanced_html_container_tag(&open.tag)).then_some(open)
}

/// A standalone container opener opts into Markdown with a consumed markdown="1" attribute.
fn markdown_open_tag(candidate: &str) -> Option<(String, String)> {
    let open = container_tag(candidate)?;
    if open.end != candidate.len() { return None; }
    let span = open.markdown?;
    Some((open.tag, format!("{}{}", &candidate[..span.start], &candidate[span.end..])))
}

/// Split a raw-block line whose end is an open tag carrying `markdown="1"`:
/// the raw prefix and the parsed tag. The tag must be the line's last
/// `<`-initiated construct and run to the end of the line.
fn split_markdown_open_tag(line: &str) -> Option<(&str, (String, String))> {
    let at = line.rfind('<')?;
    let parsed = markdown_open_tag(&line[at..])?;
    Some((&line[..at], parsed))
}

fn balanced_html_block_start(line: &str) -> Option<(HtmlBlockEnd, bool)> {
    let open = container_tag(line)?;
    let mut depth = 0;
    update_html_tag_depth(line, &open.tag, &mut depth);
    Some((HtmlBlockEnd::BalancedTag { tag: open.tag, depth }, depth == 0))
}

/// Subset container elements that open bareline balanced blocks: the containers `md` can emit, plus custom elements.
fn is_balanced_html_container_tag(tag: &str) -> bool {
    tag.contains('-') || matches!(
        tag, "blockquote" | "caption" | "dd" | "div" | "dl" | "dt" | "figcaption" | "figure" | "li" | "ol" | "pre" | "section" | "table" | "tbody" | "td"
            | "template" | "tfoot" | "th" | "thead" | "tr" | "ul"
    )
}

pub(crate) fn is_void_html_tag(tag: &str) -> bool {
    matches!(tag, "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta" | "param" | "source" | "track" | "wbr")
}

/// Byte length of an HTML5 comment starting at `s` (`<!--...-->`, `<!--...--!>`, `<!-->`, `<!--->`).
pub(crate) fn comment_end(s: &str) -> Option<usize> {
    let rest = s.strip_prefix("<!--")?;
    if rest.starts_with('>') { return Some(5); }
    if rest.starts_with("->") { return Some(6); }
    let a = rest.find("-->").map(|e| 4 + e + 3);
    let b = rest.find("--!>").map(|e| 4 + e + 4);
    match (a, b) { (Some(x), Some(y)) => Some(x.min(y)), (x, y) => x.or(y) }
}

/// Parse a closing tag of a subset element starting at `s`, returning `(lowercase_tag, bytes_consumed)`.
pub(crate) fn parse_close_tag(s: &str) -> Option<(String, usize)> {
    let rest = s.strip_prefix("</")?;
    let name_end = tag_name_end(rest)?;
    let tag = rest[..name_end].to_ascii_lowercase();
    if !is_md_html_tag(&tag) { return None; }
    let after = &rest[name_end..];
    let ws = after.len() - after.trim_start().len();
    after[ws..].starts_with('>').then(|| (tag, 2 + name_end + ws + 1))
}

/// Advance the balanced-block scan across `line`, tracking `tag`'s nesting `depth`. Comments hide their content, and tags outside the `md` subset are read as text (matching `sanitize_raw_html`'s escapes), so a `</div>` inside a rejected tag's attributes still counts.
fn update_html_tag_depth(line: &str, tag: &str, depth: &mut usize) {
    let mut i = 0;
    while i < line.len() {
        let Some(rel) = line[i..].find('<') else { break };
        i += rel;
        let rest = &line[i..];
        if rest.starts_with("<!--") { i += comment_end(rest).unwrap_or(rest.len()); continue; }
        if let Some((name, len)) = parse_close_tag(rest) {
            if name == tag { *depth = depth.saturating_sub(1); }
            i += len;
        } else if let Some(open) = parse_open_tag(rest) {
            if open.tag == tag && !open.self_closing && !is_void_html_tag(tag) { *depth += 1; }
            i += open.end;
        } else { i += 1; }
    }
}

/// One pass over a finished raw HTML block, applying the dialect's raw-region rules before template tokens are scanned (so token offsets index the final text):
///
/// - Tags outside the `md` subset (`is_md_html_tag`) become literal text: the `<` is escaped to `&lt;`, leaving the tag visible. This is what keeps raw-text elements (`<style>`, `<script>`, ...), and every other rejected element, inert even inside an accepted balanced block.
/// - Bogus-comment openers become literal text too: `</` and `<!` not opening a real closing tag or comment, and any `<?`, are escaped to `&lt;`. An HTML parser would turn each into a comment that silently swallows text through the next `>`.
/// - An unclosed `<!--` gets `-->` appended at block end plus a warning, since an HTML parser would otherwise read everything after it - to the end of the document - as comment text.
///
/// `start_line` is the block's 0-based source line, for warning line numbers.
fn sanitize_raw_html(raw: &str, start_line: usize) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(raw.len());
    let mut warnings: Vec<usize> = Vec::new();
    let mut line = start_line;
    let mut unterminated_comment = false;
    let mut i = 0;
    let emit = |out: &mut String, line: &mut usize, s: &str| {
        *line += s.matches('\n').count();
        out.push_str(s);
    };
    while i < raw.len() {
        let Some(rel) = raw[i..].find('<') else { emit(&mut out, &mut line, &raw[i..]); break; };
        emit(&mut out, &mut line, &raw[i..i + rel]);
        i += rel;
        let cur = &raw[i..];
        let rest = &cur[1..];
        // An unterminated comment would read the rest of the document as its
        // content at the reparse: append its closer at block end. Warn unless
        // the comment opens the block itself, where the builder's "unclosed
        // raw HTML block" warning already reports it.
        let span = if cur.starts_with("<!--") {
            match comment_end(cur) {
                Some(len) => Some(len),
                None => {
                    if i > 0 { warnings.push(line); }
                    unterminated_comment = true;
                    Some(cur.len())
                }
            }
        } else if rest.starts_with(['!', '?']) {
            None // bogus comment opener: escape
        } else if rest.starts_with('/') { parse_close_tag(cur).map(|(_, len)| len) }
        else if let Some(open) = parse_open_tag(cur) { Some(open.end) }
        else if html_tag_name(cur).is_some_and(|tag| is_md_html_tag(&tag)) {
            Some(1) // malformed/unclosed subset open tag: pass `<` through, still scan the rest
        } else if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            None // rejected element or invalid tag-name boundary: escape
        } else {
            Some(1) // `<` before a non-tag: already literal text to a parser
        };
        match span {
            Some(n) => {
                emit(&mut out, &mut line, &cur[..n]);
                i += n;
            }
            None => {
                out.push_str("&lt;");
                i += 1;
            }
        }
    }
    if unterminated_comment { out.push_str("-->\n"); }
    (out, warnings)
}

pub(crate) fn parse_open_tag(line: &str) -> Option<OpenTag> {
    let rest = line.strip_prefix('<')?;
    let name_end = tag_name_end(rest)?;
    let tag = rest[..name_end].to_ascii_lowercase();
    if !is_md_html_tag(&tag) { return None; }
    let mut markdown = None;
    let mut i = 1 + name_end;
    loop {
        let start = i;
        let attr = line[i..].trim_start();
        i = line.len() - attr.len();
        if attr.starts_with("/>") || attr.starts_with('>') {
            let end = i + if attr.starts_with('/') { 2 } else { 1 };
            let self_closing = line[..end - 1].trim_end().ends_with('/');
            return Some(OpenTag { tag, end, self_closing, markdown });
        }
        if start == i || !attr.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | ':')) { return None; }
        let len = attr.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')))?;
        i += len;
        if let Some(rest) = attr[len..].trim_start().strip_prefix('=') {
            let value = line.len() - rest.trim_start().len();
            i = parse_html_attr_value(line, value)?;
            if attr[..len].eq_ignore_ascii_case("markdown") && matches!(&line[value..i], "1" | "'1'" | "\"1\"") { markdown = Some(start..i); }
        }
    }
}

pub(crate) fn tag_name_end(s: &str) -> Option<usize> {
    let first = s.chars().next()?;
    if !first.is_ascii_alphabetic() { return None; }
    let mut end = first.len_utf8();
    while end < s.len() {
        let ch = s[end..].chars().next()?;
        if ch.is_ascii_alphanumeric() || ch == '-' { end += ch.len_utf8(); } else { break; }
    }
    Some(end)
}

fn parse_html_attr_value(raw: &str, i: usize) -> Option<usize> {
    let first = raw[i..].chars().next()?;
    if first == '\'' || first == '"' {
        let rest = &raw[i + first.len_utf8()..];
        let close = rest.find(first)?;
        return Some(i + first.len_utf8() + close + first.len_utf8());
    }
    let mut end = i;
    while end < raw.len() {
        let ch = raw[end..].chars().next()?;
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | '=' | '<' | '>' | '`') { break; }
        end += ch.len_utf8();
    }
    (end > i).then_some(end)
}

/// `line` without its quote marker, if it has one.
fn quoted(line: &str) -> Option<String> {
    let first = Line::new(line).first_nonspace();
    if first.column > 3 || !line[first.byte..].starts_with('>') { return None; }
    let marker_end_byte = first.byte + 1;
    let marker_end_col = first.column + 1;
    let content_col = if line[marker_end_byte..].chars().next().map(|c| c == ' ' || c == '\t').unwrap_or(false) { marker_end_col + 1 } else { marker_end_col };
    Some(Line::new(line).strip_from(marker_end_byte, marker_end_col, content_col))
}

#[derive(Clone, Copy)]
struct Marker { ordered: bool, kind: char, start: usize, marker_end: usize, marker_end_col: usize, content_indent: usize }

fn list_marker(line: &str) -> Option<Marker> {
    let ind = indent(line);
    if ind > 3 { return None; }
    let byte_start = byte_at_column(line, ind)?;
    let t = &line[byte_start..];
    let bytes = t.as_bytes();
    if !bytes.is_empty() && matches!(bytes[0], b'-' | b'+' | b'*') && (bytes.len() == 1 || bytes[1].is_ascii_whitespace()) {
        let marker_end = byte_start + 1;
        let marker_end_col = ind + 1;
        let content_indent = list_content_indent(line, marker_end, marker_end_col);
        return Some(Marker { ordered: false, kind: bytes[0] as char, start: 1, marker_end, marker_end_col, content_indent });
    }
    let mut n = 0;
    while n < bytes.len() && bytes[n].is_ascii_digit() && n < 9 { n += 1; }
    if n > 0 && n < bytes.len() && bytes[n] == b'.' && (n + 1 == bytes.len() || bytes[n + 1].is_ascii_whitespace()) {
        let start = t[..n].parse::<usize>().unwrap_or(1);
        let marker_end = byte_start + n + 1;
        let marker_end_col = ind + n + 1;
        let content_indent = list_content_indent(line, marker_end, marker_end_col);
        return Some(Marker { ordered: true, kind: bytes[n] as char, start, marker_end, marker_end_col, content_indent });
    }
    None
}

/// Take a leading attribute list and checkbox off an item's first line.
fn prepare_list_item(first: &mut String) -> (Attr, Option<bool>) {
    let mut attrs = Attr::default();
    let line = first.trim_start();
    if let Some((parsed, end)) = parse_span_ial(line) {
        attrs = parsed;
        *first = line[end..].trim_start().to_string();
    }
    let line = first.trim_start();
    let checked = match line.get(..4) { Some("[ ] ") => Some(false), Some("[x] " | "[X] ") => Some(true), _ => None };
    if checked.is_some() { *first = line[4..].to_string(); }
    (attrs, checked)
}

fn def_marker_rest(line: &str) -> Option<(usize, usize)> {
    let first = Line::new(line).first_nonspace();
    if first.blank || first.column > 3 { return None; }
    let rest = line[first.byte..].strip_prefix(':')?;
    matches!(rest.as_bytes().first(), Some(b' ' | b'\t')).then_some((first.byte + 1, first.column + 1))
}

fn def_marker(line: &str) -> Option<String> { let (byte, col) = def_marker_rest(line)?; Some(Line::new(line).strip_from(byte, col, col + 3)) }

fn split_table_row(line: &str) -> Option<Vec<String>> { if !line.contains('|') { return None; } Some(split_table_cells(line)) }

fn split_table_body_row(line: &str, trim_leading_pipe: bool) -> Vec<String> {
    if line.contains('|') {
        let mut cells = raw_table_cells(line);
        if trim_leading_pipe && cells.first().map(|s| s.is_empty()).unwrap_or(false) { cells.remove(0); }
        cells
    } else { vec![line.trim().to_string()] }
}

fn split_table_cells(line: &str) -> Vec<String> {
    let mut cells = raw_table_cells(line);
    if cells.first().map(|s| s.is_empty()).unwrap_or(false) { cells.remove(0); }
    if cells.last().map(|s| s.is_empty()).unwrap_or(false) { cells.pop(); }
    cells
}

/// Byte offsets of the unescaped `|` cell boundaries in a table row line.
fn table_pipe_offsets(line: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut esc = false;
    for (i, ch) in line.char_indices() { if esc { esc = false; continue; } match ch { '\\' => esc = true, '|' => out.push(i), _ => {} } }
    out
}

fn raw_table_cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let mut start = 0;
    table_pipe_offsets(line).into_iter().chain([line.len()]).map(|end| line[mem::replace(&mut start, end + 1)..end].trim().replace("\\|", "|")).collect()
}

fn parse_table_separator(line: &str) -> Option<(Vec<Align>, Attr)> {
    let cells = split_table_row(line)?;
    let mut aligns = Vec::new();
    let mut widths = Vec::new();
    for cell in cells {
        let c = cell.trim();
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let dashes = c.trim_matches(':');
        if dashes.is_empty() || !dashes.chars().all(|x| x == '-') { return None; }
        widths.push(dashes.len());
        aligns.push(match (left, right) { (true, true) => Align::Center, (true, false) => Align::Left, (false, true) => Align::Right, _ => Align::None });
    }
    let mut attrs = Attr::default();
    if widths.windows(2).any(|w| w[0] != w[1]) { attrs.set_pair("colwidths", widths.iter().map(|w| format!("{w}fr")).collect::<Vec<_>>().join(" ")); }
    Some((aligns, attrs))
}

pub(crate) fn paragraph_interrupts(line: &str) -> bool { starts_block(line) || list_interrupts_paragraph(line) || def_marker_rest(line).is_some() }

fn list_interrupts_paragraph(line: &str) -> bool {
    let Some(marker) = list_marker(line) else { return false };
    let content = strip_marker_content(line, marker);
    !content.trim().is_empty() && (!marker.ordered || marker.start == 1)
}
fn starts_block(line: &str) -> bool {
    if indent(line) > 3 { return false; }
    let t = line.trim_start();
    if t.is_empty() { return false; }
    t.starts_with('#') || t.starts_with('>') || t.starts_with("```") || t.starts_with("~~~") || t.starts_with(":::") || html_block_interrupts_paragraph(t)
        || thematic_line(line)
}
fn thematic_line(line: &str) -> bool { line == "---" }

fn indent(line: &str) -> usize { Line::new(line).indent() }
fn byte_at_column(line: &str, target: usize) -> Option<usize> { Line::new(line).byte_at_column(target) }

fn list_content_indent(line: &str, marker_end: usize, marker_end_col: usize) -> usize {
    let first = Line::new(line).first_nonspace_from(marker_end, marker_end_col);
    if first.blank { return marker_end_col + 1; }
    let col = first.column;
    let padding = col.saturating_sub(marker_end_col);
    if (1..=4).contains(&padding) { col } else { marker_end_col + 1 }
}

fn strip_marker_content(line: &str, marker: Marker) -> String { strip_from_column(&line[marker.marker_end..], marker.marker_end_col, marker.content_indent) }

fn strip_indent(line: &str, n: usize) -> String { Line::new(line).strip_indent(n) }

fn indented_code_line(line: &str) -> String {
    let mut out = strip_indent(line, 4);
    out.push('\n');
    out
}

fn strip_from_column(line: &str, col: usize, n: usize) -> String { Line::new(line).strip_from(0, col, n) }
