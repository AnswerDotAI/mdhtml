use crate::ast::{
    Align, Attr, Block, DefinitionItem, DefinitionTerm, Document, Footnote, Inline, ListItem, Panel, TableCellData, TableEntry, TableRow, TableRowData,
};
use crate::attrs::{
    normalize_label, parse_attr_line, parse_braced_attr, parse_fence_info, parse_span_ial, raw_attr, script_fence_lang, strip_trailing_attr, trailing_attr_span,
};
use crate::entity::{decode_entities, unescape_backslash_punctuation};
use crate::inline::{InlineContext, LinkRef, lone_image, parse_inlines, parse_link_destination, trailing_attr};
use crate::line::Line;
use crate::scan::find_unescaped;
use crate::template::{TemplateToken, TokenKind, line_token, token_at};
use crate::{Diagnostic, MathMode, Options, TemplateDelimiter, TemplateForm, frontmatter};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::{mem, ops::Range};

pub fn parse_document(src: &str, options: &Options, ranges: Option<&mut Vec<Range<usize>>>) -> Document {
    let source = Source::new(src, options.frontmatter);
    let mut parser = Parser::new(&source, options, TraceLevel::Warnings, SpanMode::None);
    let mut blocks = parser.parse_blocks();
    let ctx = InlineContext::new(options, &parser.link_defs, &parser.footnote_defs);
    let mut footnotes = Vec::new();
    take_footnotes(&mut blocks, &mut footnotes);
    if let Some(ranges) = ranges { ranges.extend(blocks.iter().map(|draft| draft.start..draft.end)); }
    parser.trace.diagnostics.sort_by_key(|d| d.line);
    let mut doc = Document { blocks: finalize_blocks(blocks, &ctx), footnotes: finalize_footnotes(footnotes, &ctx), diagnostics: parser.trace.diagnostics,
        frontmatter: source.frontmatter };
    doc.footnotes.extend(ctx.notes.into_inner());
    doc
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpanMode { None, TopLevel, All }

pub(crate) fn parse_source(src: &str, options: &Options, level: TraceLevel, spans: SpanMode) -> Parsed {
    debug_assert!(level != TraceLevel::Warnings);
    let source = Source::new(src, options.frontmatter);
    let mut parser = Parser::new(&source, options, level, spans);
    let blocks = parser.parse_blocks();
    if spans != SpanMode::None || !options.templates.is_empty() {
        draft_spans(blocks, 0, false, &mut parser.trace);
        // Link reference spans interleave with the drafts' spans; a
        // stable sort keeps each parent ahead of a child on its start line.
        parser.trace.spans.sort_by_key(|span| span.start);
    }
    Parsed { link_defs: parser.link_defs, footnote_defs: parser.footnote_defs, trace: parser.trace, frontmatter_len: source.frontmatter_len }
}

/// Everything parse post-passes need: the event trace and the link/footnote tables for building an `InlineContext` over trace regions.
pub(crate) struct Parsed {
    pub trace: Trace, pub link_defs: HashMap<String, LinkRef>, pub footnote_defs: HashSet<String>,
    /// The normalized source's recognized frontmatter extent, before line blanking.
    pub frontmatter_len: usize,
}

/// What a parse records besides its blocks. `Warnings`, for building a document, sanitizes raw HTML. `Spans` leaves it as written, and `Full` also records editable regions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TraceLevel { Warnings, Spans, Full }

/// The highlight bucket a recorded syntax range maps to.
#[derive(Clone, Copy)]
pub(crate) enum SyntaxScope { Punct, Label, Attr, Link }

/// A paragraph spans its content lines. Other prose fields are individual inline parses on one line.
pub(crate) enum Region {
    Paragraph { start: usize, end: usize, prefix: String }, Inline { line: usize, start: usize, end: usize }, Html { start: usize, end: usize }
}

pub(crate) struct Standalone { pub line: usize, pub group: usize, pub depth: usize, pub form: &'static str, pub token: TemplateToken }

/// A block-syntax byte range within one line, classified by the code that consumed it (`Full` level only).
pub(crate) struct SyntaxRange { pub line: usize, pub start: usize, pub end: usize, pub scope: SyntaxScope }

pub(crate) struct Trace {
    diagnostics: Vec<Diagnostic>, pub regions: Vec<Region>, pub syntax: Vec<SyntaxRange>,
    /// Block spans in source order, each with its depth.
    pub spans: Vec<BlockSpan>, pub standalone: Vec<Standalone>, pub groups: usize,
    /// Per line, the byte offset where container syntax ends (`Full` level only; empty otherwise). Unparsed lines start at byte 0.
    pub content_starts: Vec<usize>, level: TraceLevel, span_mode: SpanMode, prefix: String,
}

impl Trace {
    fn new(level: TraceLevel, span_mode: SpanMode, lines: usize) -> Self {
        Self { diagnostics: Vec::new(), regions: Vec::new(), syntax: Vec::new(), spans: Vec::new(), standalone: Vec::new(), groups: 0,
            content_starts: if level == TraceLevel::Full { vec![0; lines] } else { Vec::new() }, prefix: String::new(), level, span_mode }
    }
    fn next_group(&mut self) -> usize {
        let group = self.groups;
        self.groups += 1;
        group
    }

    fn unclosed(&mut self, line: usize, what: &'static str, expected: &str) {
        self.diagnostics.push(Diagnostic::warning("unclosed", format!("unclosed {what} (expected '{expected}')")).with_line(line + 1));
    }

    /// Record the span of a link reference, which no draft carries (a no-op when spans aren't requested).
    fn link_ref(&mut self, start: usize, end: usize) {
        if self.span_mode != SpanMode::None { self.spans.push(BlockSpan { start, end, depth: 0, attrs: None, data: BlockData::LinkRef }); }
    }

    /// Record one whole line as syntax (`Full` level only): the end is `usize::MAX`, clamped to the line length by consumers. Used at finalize time, when the consuming code no longer holds the raw line.
    fn line_syntax(&mut self, line: usize, scope: SyntaxScope) {
        if self.level == TraceLevel::Full { self.syntax.push(SyntaxRange { line, start: self.content_starts[line], end: usize::MAX, scope }); }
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

struct Parser<'a> {
    source: &'a Source<'a>, i: usize, options: &'a Options, link_defs: HashMap<String, LinkRef>, footnote_defs: HashSet<String>, trace: Trace,
    nodes: Vec<BuildNode>, stack: Vec<usize>, leaf_open: bool
}

struct DraftFootnote { label: String, blocks: Vec<Draft> }

#[derive(Clone)]
struct DraftListItem { attrs: Attr, checked: Option<bool>, blocks: Vec<Draft> }

#[derive(Clone)]
struct DraftDefinitionItem { terms: Vec<(String, Attr)>, definitions: Vec<String> }

type DraftTableRow = TableRowData<String>;
type DraftTableCell = TableCellData<String>;

// The top-left cell covering a column of the previous row.
#[derive(Clone, Copy)]
struct Origin { row: usize, cell: usize, width: usize }

#[derive(Default)]
struct PipeGrid { sections: usize, aligns: Vec<Align>, head: Vec<DraftTableRow>, rows: Vec<DraftTableEntry>, above: Vec<Option<Origin>> }

impl PipeGrid {
    fn push_row(&mut self, trace: &mut Trace, line: usize, text: &str) -> bool {
        let Self { aligns, head, rows, above, .. } = self;
        let text = text.trim();
        let raw = table_cells(text);
        let mut spare = aligns.len().saturating_sub(raw.len());
        let full = trace.level == TraceLevel::Full;
        let base = if full { trace.content_starts[line] } else { 0 };
        let initial = trace.syntax.len();
        let mut mark = |at: usize, len: usize, scope| {
            if full { trace.syntax.push(SyntaxRange { line, start: base + at, end: base + at + len, scope }); }
        };
        if full {
            if text.starts_with('|') { mark(0, 1, SyntaxScope::Punct); }
            for &(at, field) in &raw { if at + field.len() < text.len() { mark(at + field.len(), 1, SyntaxScope::Punct); } }
        }
        // Expand a leading colspan to the same slots as repeated pipes. Don't displace authored fields.
        let mut fields = raw;
        if spare > 0 && text.contains("{:") {
            for (at, field) in mem::take(&mut fields) {
                let trimmed = field.trim_start();
                if let Some((attrs, end)) = parse_span_ial(trimmed) && attrs.classes.is_empty() && attrs.id.is_none() && attrs.pairs.len() == 1
                    && let Some(width) = attrs.pair("colspan").and_then(|n| n.parse::<usize>().ok()) && (2..=spare + 1).contains(&width) {
                        let start = at + field.len() - trimmed.len();
                        mark(start, end, SyntaxScope::Attr);
                        fields.push((start + end, if end == trimmed.len() { " " } else { &trimmed[end..] }));
                        fields.resize(fields.len() + width - 1, (0, ""));
                        spare -= width - 1;
                    } else { fields.push((at, field)); }
            }
        }
        if head.is_empty() && fields.len() != aligns.len() { trace.syntax.truncate(initial); return false; }
        if trace.level == TraceLevel::Warnings && fields.iter().skip(aligns.len()).any(|(_, cell)| !cell.trim().is_empty()) {
            trace.diagnostics.push(Diagnostic::warning("extra-cells", r"discarded extra table cells; write \| for a literal pipe").with_line(line + 1));
        }
        fields.resize(aligns.len(), (0, " "));
        let up = |&(at, s): &(usize, &str)| s == "^" && at > 0 && at + 1 < text.len() && text.as_bytes()[at - 1] == b'|';
        let mut cells = Vec::new();
        let mut col = 0;
        let row = rows.len();
        while col < fields.len() {
            let (at, field) = fields[col];
            if let Some(origin) = above[col] && fields[col..col + origin.width].iter().all(up) && let DraftTableEntry::Row(owner) = &mut rows[origin.row] {
                owner.cells[origin.cell].attrs.set_pair("rowspan", (row + 1 - origin.row).to_string());
                for &(p, _) in &fields[col..col + origin.width] { mark(p, 1, SyntaxScope::Punct); }
                col += origin.width;
                continue;
            }
            let width = 1 + fields[col + 1..].iter().take_while(|(_, s)| s.is_empty()).count();
            if !head.is_empty() {
                above[col] = Some(Origin { row, cell: cells.len(), width });
                above[col + 1..col + width].fill(None);
            }
            let mut attrs = Attr::default();
            if width > 1 { attrs.set_pair("colspan", width.to_string()); }
            if full && !field.trim().is_empty() {
                let start = base + at + field.len() - field.trim_start().len();
                trace.regions.push(Region::Inline { line, start, end: start + field.trim().len() });
            }
            cells.push(DraftTableCell { attrs, header: head.is_empty(), align: aligns[col], content: field.trim().replace("\\|", "|") });
            col += width;
        }
        let built = DraftTableRow { attrs: Attr::default(), cells };
        if head.is_empty() { head.push(built); }
        else { rows.push(DraftTableEntry::Row(built)); }
        true
    }
}

/// A draft block and its source span. Each pass that reshapes drafts keeps `start`/`end` covering the block's source lines.
#[derive(Clone)]
struct Draft { start: usize, end: usize, block: DraftBlock }

#[derive(Clone)]
enum DraftTableEntry { Row(DraftTableRow), Token(usize, TemplateToken) }

#[derive(Clone)]
enum DraftBlock {
    /// `own_line` is false for the text after a list marker or footnote label, where an image is inline.
    Paragraph { attrs: Attr, text: String, own_line: bool },
    /// An attribute line that no block has taken yet. `bind_ials` leaves none.
    AttrLine { attrs: Attr, text: String },
    Heading { level: u8, attrs: Attr, text: String },
    BlockQuote { attrs: Attr, children: Vec<Draft> },
    List { attrs: Attr, ordered: bool, start: usize, items: Vec<DraftListItem> },
    DefinitionList { attrs: Attr, items: Vec<DraftDefinitionItem> },
    CodeBlock { attrs: Attr, fence: Option<Fence>, info: String, lang: Option<String>, text: String },
    Html { raw: String },
    ThematicBreak { attrs: Attr },
    Table { attrs: Attr, head: Vec<DraftTableRow>, rows: Vec<DraftTableEntry>, caption: Option<String> },
    Div { attrs: Attr, fence: Fence, children: Vec<Draft> },
    Math { attrs: Attr, tex: String },
    Raw { fence: Fence, format: String, text: String },
    TemplateToken(TemplateToken),
    Script { fence: Fence, info: String, lang: String, text: String },
    /// Even a duplicate (no label) separates neighbouring blocks until attributes have bound.
    Footnote { label: Option<String>, children: Vec<Draft> },
    HtmlContainer { tag: String, attrs: Attr, children: Vec<Draft> },
}

impl DraftBlock {
    fn attrs_mut(&mut self) -> Option<&mut Attr> {
        match self {
            DraftBlock::Paragraph { attrs, .. } | DraftBlock::AttrLine { attrs, .. } | DraftBlock::Heading { attrs, .. } | DraftBlock::BlockQuote { attrs, .. }
            | DraftBlock::List { attrs, .. } | DraftBlock::DefinitionList { attrs, .. } | DraftBlock::CodeBlock { attrs, .. }
            | DraftBlock::ThematicBreak { attrs, .. } | DraftBlock::Table { attrs, .. } | DraftBlock::Div { attrs, .. }
            | DraftBlock::Math { attrs, .. } => Some(attrs), DraftBlock::Html { .. } | DraftBlock::TemplateToken(_) | DraftBlock::Raw { .. }
            | DraftBlock::Script { .. } | DraftBlock::Footnote { .. } | DraftBlock::HtmlContainer { .. } => None
        }
    }

    /// The block lists nested directly in this block: a container's children, or each list item's blocks.
    fn children_mut(&mut self) -> Vec<&mut Vec<Draft>> {
        match self {
            DraftBlock::BlockQuote { children, .. } | DraftBlock::Div { children, .. } | DraftBlock::Footnote { children, .. }
            | DraftBlock::HtmlContainer { children, .. } => vec![children],
            DraftBlock::List { items, .. } => items.iter_mut().map(|item| &mut item.blocks).collect(), _ => Vec::new()
        }
    }
}

fn finalize_footnotes(items: Vec<DraftFootnote>, ctx: &InlineContext<'_>) -> Vec<Footnote> {
    items.into_iter().map(|item| Footnote { label: item.label, blocks: finalize_blocks(item.blocks, ctx) }).collect()
}

fn finalize_blocks(blocks: Vec<Draft>, ctx: &InlineContext<'_>) -> Vec<Block> { blocks.into_iter().map(|draft| finalize_block(draft.block, ctx)).collect() }

fn finalize_block(block: DraftBlock, ctx: &InlineContext<'_>) -> Block {
    match block {
        DraftBlock::Paragraph { attrs, text, own_line } => finalize_paragraph(attrs, &text, own_line, ctx),
        DraftBlock::Heading { level, attrs, text } => Block::Heading { level, attrs, children: parse_inlines(&text, ctx), number: None },
        DraftBlock::BlockQuote { attrs, children } => Block::BlockQuote { attrs, children: finalize_blocks(children, ctx) },
        DraftBlock::List { attrs, ordered, start, items } => Block::List { attrs, ordered, start,
            items: items.into_iter().map(|item| ListItem { attrs: item.attrs, checked: item.checked, blocks: finalize_blocks(item.blocks, ctx) }).collect() },
        DraftBlock::DefinitionList { attrs, items } => Block::DefinitionList { attrs, items: items.into_iter().map(|item| DefinitionItem {
                    terms: item.terms.into_iter().map(|(text, attrs)| DefinitionTerm { attrs, inlines: parse_inlines(&text, ctx) }).collect(),
                    definitions: item.definitions.into_iter().map(|def| Block::prose(parse_inlines(&def, ctx))).collect() }).collect() },
        DraftBlock::CodeBlock { attrs, lang, text, .. } => Block::CodeBlock { attrs, lang, text },
        DraftBlock::Raw { format, text, .. } => Block::Raw { format, text },
        DraftBlock::Script { lang, text, .. } => Block::Script { lang, text },
        DraftBlock::TemplateToken(token) => Block::Operation(token.into()),
        DraftBlock::Html { raw } => Block::Html { raw },
        DraftBlock::ThematicBreak { attrs } => Block::ThematicBreak { attrs },
        DraftBlock::Table { attrs, head, rows, caption } => {
            let caption = caption.map(|text| parse_inlines(&text, ctx)).unwrap_or_default();
            let entries = rows.into_iter().map(|entry| match entry {
                DraftTableEntry::Row(row) => TableEntry::Row(finalize_table_row(row, ctx)),
                DraftTableEntry::Token(_, token) => TableEntry::Operation(token.into()),
            }).collect();
            Block::Table { attrs, head: head.into_iter().map(|row| TableEntry::Row(finalize_table_row(row, ctx))).collect(), rows: entries, foot: Vec::new(),
                caption, number: None }
        }
        DraftBlock::Div { mut attrs, children, .. } => {
            let mut children = finalize_blocks(children, ctx);
            if let Some(mut panel) = Panel::from_attrs(&attrs) {
                if matches!(children.first(), Some(Block::Heading { .. })) {
                    let Block::Heading { attrs, children, .. } = children.remove(0) else { unreachable!() };
                    panel.title = Some(crate::ast::PanelTitle { attrs, children });
                }
                panel.body = children;
                Block::Panel(panel)
            } else if attrs.has_class("bibliography") {
                crate::ast::bibliography_block(attrs, children)
            } else if attrs.has_class("list-table") && let Some(rows) = list_table_rows(&mut children) {
                attrs.classes.retain(|c| c != "list-table");
                Block::Table { attrs, head: Vec::new(), rows, foot: Vec::new(), caption: Vec::new(), number: None }
            } else { Block::Div { attrs, children } }
        }
        DraftBlock::Math { attrs, tex, .. } => Block::Math { attrs, tex, number: None },
        DraftBlock::HtmlContainer { tag, attrs, children } => {
            let children = finalize_blocks(children, ctx);
            match tag.as_str() {
                "div" => Block::Div { attrs, children }, "blockquote" => Block::BlockQuote { attrs, children }, _ => Block::Element { tag, attrs, children }
            }
        }
        DraftBlock::Footnote { .. } | DraftBlock::AttrLine { .. } => { unreachable!("footnotes move out and attribute lines bind before finalize_block") }
    }
}

fn list_table_rows(blocks: &mut [Block]) -> Option<Vec<TableEntry>> {
    // Blank lines split a run of rows or cells into separate lists.
    fn bullets(blocks: &mut [Block]) -> Option<Vec<&mut ListItem>> {
        let mut out = Vec::new();
        for block in blocks {
            let Block::List { attrs, ordered: false, items, .. } = block else { return None };
            if !attrs.is_empty() || items.iter().any(|i| i.checked.is_some()) { return None; }
            out.extend(items);
        }
        (!out.is_empty()).then_some(out)
    }

    // Keep the original div intact unless every row has cells.
    let mut groups = Vec::new();
    for group in blocks.split_inclusive_mut(|block| matches!(block, Block::Operation(_))) {
        let (rows, marker) = match group {
            [rows @ .., Block::Operation(op)] => { if !matches!(op.action.as_str(), "section" | "inverted" | "end") { return None; } (rows, Some(op)) }
            rows => (rows, None),
        };
        let mut grid = Vec::new();
        if !rows.is_empty() { for row in bullets(rows)? { grid.push((&mut row.attrs, bullets(&mut row.blocks)?)); } }
        groups.push((grid, marker));
    }
    if groups.iter().all(|(grid, _)| grid.is_empty()) { return None; }

    let mut entries = Vec::new();
    for (grid, marker) in groups {
        let count = grid.len();
        for (i, (attrs, items)) in grid.into_iter().enumerate() {
            let cells = items.into_iter().map(|cell| TableCellData::new(mem::take(&mut cell.attrs), mem::take(&mut cell.blocks), false, count - i)).collect();
            entries.push(TableEntry::Row(TableRow { attrs: mem::take(attrs), cells }));
        }
        if let Some(op) = marker { entries.push(TableEntry::Operation(op.clone())); }
    }
    Some(entries)
}

fn finalize_paragraph(mut attrs: Attr, text: &str, own_line: bool, ctx: &InlineContext<'_>) -> Block {
    let (mut children, draft) = crate::inline::paragraph_inlines(text, ctx);
    if !own_line {
        let children = if attrs.is_empty() { children } else { vec![Inline::Span { attrs, children }] };
        return Block::Plain { children };
    }
    if ctx.options.implicit_figures && let [Inline::Image { attrs: own, .. }] = children.as_mut_slice() && let Some(draft) = draft {
        ctx.notes.borrow_mut().extend(draft.notes);
        if let Some(id) = own.id.take() { attrs.id.get_or_insert(id); }
        for class in mem::take(&mut own.classes) { attrs.push_class(class); }
        let body = vec![Block::Paragraph { attrs: Attr::default(), children }];
        return Block::Figure { attrs, caption: draft.caption, body, number: None };
    }
    Block::Paragraph { attrs, children }
}

fn finalize_table_row(row: DraftTableRow, ctx: &InlineContext<'_>) -> TableRow {
    TableRow { attrs: row.attrs, cells: row.cells.into_iter()
            .map(|cell| TableCellData { attrs: cell.attrs, header: cell.header, align: cell.align, content: Block::prose(parse_inlines(&cell.content, ctx)) })
            .collect() }
}

impl<'a> Parser<'a> {
    fn new(source: &'a Source<'a>, options: &'a Options, level: TraceLevel, spans: SpanMode) -> Self {
        let trace = Trace::new(level, spans, source.len());
        let root = BuildNode { kind: BuildKind::Root, children: Vec::new(), start_line: 0, numbering: Numbering::new() };
        Self { source, i: 0, options, link_defs: HashMap::new(), footnote_defs: HashSet::new(), trace, nodes: vec![root], stack: vec![0], leaf_open: false }
    }

    fn parse_blocks(&mut self) -> Vec<Draft> {
        let mut blocks: Vec<Draft> = Vec::new();
        while self.i < self.source.len() {
            if is_sep_line(self.line()) {
                self.i += 1;
            } else if let Some((label, lr, next)) = parse_link_ref_at(&self.source.lines, self.i, self.options.max_link_paren_depth) {
                self.add_link_def(label, lr);
                self.trace.link_ref(self.i, next);
                self.i = next;
            } else { blocks.extend(self.container_block()); }
        }
        bind_ials(blocks, &mut self.trace)
    }

    fn add_link_def(&mut self, label: String, link_ref: LinkRef) { self.link_defs.entry(normalize_label(&label)).or_insert(link_ref); }

    fn line(&self) -> &'a str { self.source.line(self.i) }

    fn container_block(&mut self) -> Vec<Draft> {
        let mut nonblank = self.i + 1;
        while self.i < self.source.len() {
            let line = self.line();
            if nonblank <= self.i { nonblank = self.i + 1; }
            while nonblank < self.source.len() && self.source.line(nonblank).trim().is_empty() { nonblank += 1; }
            let next_nonblank = self.source.get(nonblank);
            if !self.feed_line(line, next_nonblank) { break; }
            self.i += 1;
        }
        self.trace_unclosed();
        let blocks = self.finish_children(0, None, self.i, &mut Vec::new());
        self.nodes.truncate(1);
        self.stack.truncate(1);
        self.leaf_open = false;
        blocks
    }
}

/// Append the spans of `blocks` and everything nested in them to the trace, parents before children. A heading that opens a panel is its title.
fn draft_spans(blocks: Vec<Draft>, depth: usize, in_panel: bool, trace: &mut Trace) {
    let group = trace.next_group();
    for (i, Draft { start, end, mut block }) in blocks.into_iter().enumerate() {
        if trace.level == TraceLevel::Full {
            if let DraftBlock::TemplateToken(token) = block { trace.standalone.push(Standalone { line: start, group, depth, form: "block", token }); continue; }
            if let DraftBlock::Table { rows, .. } = &mut block {
                let group = trace.next_group();
                for row in mem::take(rows) {
                    if let DraftTableEntry::Token(line, token) = row {
                        trace.standalone.push(Standalone { line, group, depth: depth + 1, form: "row", token });
                    }
                }
            }
        }
        let children: Vec<_> = if trace.span_mode != SpanMode::TopLevel { block.children_mut().into_iter().map(mem::take).collect() } else { Vec::new() };
        let mut panel = false;
        if trace.span_mode != SpanMode::None {
            let attrs = block.attrs_mut().map(mem::take);
            let data = match block {
                DraftBlock::Paragraph { .. } | DraftBlock::AttrLine { .. } => BlockData::Paragraph,
                DraftBlock::Heading { level, text, .. } if in_panel && i == 0 => BlockData::PanelTitle { level, text },
                DraftBlock::Heading { level, text, .. } => BlockData::Heading { level, text }, DraftBlock::BlockQuote { .. } => BlockData::BlockQuote,
                DraftBlock::List { .. } => BlockData::List, DraftBlock::DefinitionList { .. } => BlockData::DefinitionList,
                DraftBlock::CodeBlock { fence, info, lang, text, .. } => BlockData::Code { fence, info, lang, text },
                DraftBlock::Script { fence, info, lang, text } => BlockData::Code { fence: Some(fence), info, lang: Some(lang), text },
                DraftBlock::Html { .. } => BlockData::Html, DraftBlock::ThematicBreak { .. } => BlockData::ThematicBreak,
                DraftBlock::Table { caption, .. } => BlockData::Table { caption },
                DraftBlock::Div { fence, .. } if attrs.as_ref().and_then(Panel::from_attrs).is_some() => BlockData::Panel { fence },
                DraftBlock::Div { fence, .. } => BlockData::Div { fence }, DraftBlock::Math { tex, .. } => BlockData::Math { tex },
                DraftBlock::Raw { fence, format, text } => BlockData::Raw { fence, format, text },
                DraftBlock::TemplateToken(token) => BlockData::Template(token), DraftBlock::Footnote { .. } => BlockData::Footnote,
                DraftBlock::HtmlContainer { .. } => BlockData::HtmlContainer
            };
            panel = matches!(data, BlockData::Panel { .. });
            trace.spans.push(BlockSpan { start, end, depth, attrs, data });
        }
        for children in children { draft_spans(children, depth + 1, panel, trace); }
    }
}

/// Move the footnote definitions in `blocks`, at any depth, into `out` in parse order.
fn take_footnotes(blocks: &mut Vec<Draft>, out: &mut Vec<DraftFootnote>) {
    for mut draft in mem::take(blocks) {
        for children in draft.block.children_mut() { take_footnotes(children, out); }
        if let DraftBlock::Footnote { label, children } = draft.block {
            if let Some(label) = label { out.push(DraftFootnote { label, blocks: children }); }
        } else { blocks.push(draft); }
    }
}

/// A block's source location and what its kind says about it. `start` and `end` are half-open 0-based line indices into the source.
#[derive(Clone, Debug)]
pub struct BlockSpan {
    pub start: usize, pub end: usize,
    /// Containers around the block: 0 at top level, plus one for each enclosing block quote, list, div, footnote, or markdown container.
    pub depth: usize,
    /// Parsed attributes, for a block that can carry them.
    pub attrs: Option<Attr>, pub data: BlockData,
}

/// The lines of a fence's markers, attached attribute lists excluded. An unclosed fence has no `end`.
#[derive(Clone, Copy, Debug)]
pub struct Fence { pub start: usize, pub end: Option<usize> }

/// A block's kind, with the fields that only it has.
#[derive(Clone, Debug)]
pub enum BlockData {
    Paragraph,
    /// `text` has its trailing attributes removed.
    Heading { level: u8, text: String },
    /// The heading that opens a panel.
    PanelTitle { level: u8, text: String },
    BlockQuote,
    List,
    DefinitionList,
    /// Indented code has no `fence`, and an empty `info`.
    Code { fence: Option<Fence>, info: String, lang: Option<String>, text: String },
    Html,
    ThematicBreak,
    Table { caption: Option<String> },
    Div { fence: Fence },
    Panel { fence: Fence },
    Math { tex: String },
    Raw { fence: Fence, format: String, text: String },
    /// A token on a line of its own. One whose form is `Auto` is also an inline node.
    Template(TemplateToken),
    Footnote,
    HtmlContainer,
    LinkRef,
}

impl BlockData {
    /// The kind's name, as Python's `blocks` reports it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Paragraph => "paragraph", Self::Heading { .. } => "heading", Self::PanelTitle { .. } => "panel_title", Self::BlockQuote => "block_quote",
            Self::List => "list", Self::DefinitionList => "definition_list", Self::Code { .. } => "code_block", Self::Html => "html_block",
            Self::ThematicBreak => "thematic_break", Self::Table { .. } => "table", Self::Div { .. } => "div", Self::Panel { .. } => "panel",
            Self::Math { .. } => "math_block", Self::Raw { .. } => "raw_block", Self::Template(_) => "template_token", Self::Footnote => "footnote_def",
            Self::HtmlContainer => "html_container", Self::LinkRef => "link_ref"
        }
    }
}

/// A glued `: caption` line for the table it directly follows: one colon (not a fenced-div `:::`), then whitespace, then non-empty caption text.
fn table_caption_line(line: &str) -> Option<&str> {
    let (byte, _) = def_marker_rest(line)?;
    let cap = line[byte..].trim_start();
    (!cap.is_empty()).then_some(cap)
}

fn is_sep_line(line: &str) -> bool { let t = line.trim(); t.is_empty() || t == "^" }

pub fn parse_block_spans(src: &str, options: &Options) -> Vec<BlockSpan> {
    parse_source(src, options, TraceLevel::Spans, if options.nested_spans { SpanMode::All } else { SpanMode::TopLevel }).trace.spans
}

/// Whether the lines of `text` read as one paragraph.
pub(crate) fn one_paragraph(text: &str, options: &Options) -> bool {
    let source = Source::new(text, options.frontmatter);
    // Wrapping reparses the paragraph without its enclosing containers. Don't create a line that could close one.
    if source.lines.iter().any(|line| fenced_div_close(line).is_some() || parse_close_tag(line.trim_start()).is_some()) { return false; }
    let blocks = Parser::new(&source, options, TraceLevel::Warnings, SpanMode::None).parse_blocks();
    let lines = |text: &str| text.matches('\n').count();
    matches!(&blocks[..], [Draft { block: DraftBlock::Paragraph { text: read, .. }, .. }] if lines(read) == lines(text))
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
    while let Some(mut draft) = drafts.next() {
        let DraftBlock::AttrLine { attrs, text } = &mut draft.block else { blocks.push(draft); continue; };
        while let Some(Draft { block: DraftBlock::AttrLine { attrs: more, text: line }, end, .. }) =
            drafts.next_if(|next| next.start == draft.end && matches!(next.block, DraftBlock::AttrLine { .. })) {
                attrs.merge(&more);
                text.push('\n');
                text.push_str(&line);
                draft.end = end;
            }
        let target = if let Some(previous) = blocks.last_mut() && previous.end == draft.start && previous.block.attrs_mut().is_some() {
            Some(previous)
        } else if let Some(next) = drafts.peek_mut() && next.start == draft.end && next.block.attrs_mut().is_some() { Some(next) }
        else { None };
        if let Some(target) = target {
            target.block.attrs_mut().unwrap().merge(attrs);
            target.start = target.start.min(draft.start);
            target.end = target.end.max(draft.end);
            for line in draft.start..draft.end { trace.line_syntax(line, SyntaxScope::Attr); }
        } else {
            if trace.level == TraceLevel::Full {
                for (line, literal) in (draft.start..draft.end).zip(text.lines()) {
                    let start = trace.content_starts[line];
                    trace.regions.push(Region::Inline { line, start, end: start + literal.len() });
                }
            }
            blocks.push(Draft { block: DraftBlock::Paragraph { attrs: Attr::default(), text: mem::take(text), own_line: true }, ..draft });
        }
    }
    merge_def_lists(blocks, false)
}

/// How far a container's numbered lists have got. A number that repeats the last one or follows it continues the list, even after other blocks. A bulleted list ends that, and so does a heading at or above the level of the section where the list opened.
#[derive(Clone, Copy)]
struct Numbering { last: Option<usize>, opened: u8, section: u8 }

impl Numbering {
    fn new() -> Self { Self { last: None, opened: 0, section: u8::MAX } }

    fn continues(&self, marker: Marker) -> bool { !marker.ordered || self.last.is_some_and(|last| marker.start == last || marker.start == last + 1) }

    fn item(&mut self, marker: Marker) {
        if !self.continues(marker) { self.opened = self.section; }
        self.last = marker.ordered.then_some(marker.start);
    }

    fn heading(&mut self, level: u8) {
        if level <= self.opened { self.last = None; }
        self.section = level;
    }
}

struct BuildNode { kind: BuildKind, children: Vec<usize>, start_line: usize, numbering: Numbering }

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
    HtmlContainer { tag: String, attrs: Attr, close_line: Option<usize> }, Root, BlockQuote, List { ordered: bool, start: usize, kind: char },
    ListItem { attrs: Attr, checked: Option<bool>, content_indent: usize }, Footnote { label: String }, DefinitionList { item: DraftDefinitionItem },
    AttrLine { attrs: Attr, text: String }, TemplateToken(TemplateToken), Div { attrs: Attr, fence_len: usize, close_line: Option<usize> },
    FencedCode { ch: char, len: usize, fence_indent: usize, info: String, text: String, close_line: Option<usize> },
    Math { close: &'static str, attrs: Attr, tex: String, closed: bool }, Paragraph { lines: Vec<String>, own_line: bool },
    Heading { level: u8, attrs: Attr, text: String }, ThematicBreak, IndentedCode { text: String }, HtmlBlock { end: HtmlBlockEnd, raw: String, closed: bool },
    Table { grid: PipeGrid, attrs: Attr, caption: Option<String> }
}

impl<'a> Parser<'a> {
    /// Container stripping can expand a tab. Only the non-indented suffix is byte-identical to its source.
    fn offset(&self, line: usize, suffix: &str) -> usize { self.source.line(line).len() - suffix.trim_start().len() }
    fn lead(&self, suffix: &str) -> usize { self.offset(self.i, suffix) }

    fn note_content(&mut self, content: &str) { if self.trace.level == TraceLevel::Full { self.trace.content_starts[self.i] = self.lead(content); } }

    fn note_inline(&mut self, line: usize, suffix: &str, len: usize) {
        if self.trace.level == TraceLevel::Full && len > 0 {
            let start = self.offset(line, suffix);
            self.trace.regions.push(Region::Inline { line, start, end: start + len });
        }
    }

    fn note_syntax(&mut self, start: usize, end: usize, scope: SyntaxScope) {
        if self.trace.level == TraceLevel::Full && start < end { self.trace.syntax.push(SyntaxRange { line: self.i, start, end, scope }); }
    }
    fn note_marker(&mut self, line: &str, len: usize, scope: SyntaxScope) {
        let start = self.lead(line);
        self.note_syntax(start, start + len, scope);
    }
    fn note_line(&mut self, line: &str, scope: SyntaxScope) { self.note_marker(line, line.trim().len(), scope); }

    fn take_attrs(&mut self, line: usize, text: &str) -> (String, Attr) {
        let text = text.trim_start();
        if self.trace.level == TraceLevel::Full && let Some((start, end)) = trailing_attr_span(text) {
            let offset = self.offset(line, text);
            self.trace.syntax.push(SyntaxRange { line, start: offset + start, end: offset + end, scope: SyntaxScope::Attr });
        }
        strip_trailing_attr(text)
    }

    fn term(&mut self, line: usize, suffix: &str) -> (String, Attr) {
        let (text, attrs) = self.take_attrs(line, suffix);
        self.note_inline(line, suffix, text.len());
        (text, attrs)
    }

    fn note_definition(&mut self, line: &str, definition: &str) {
        self.note_marker(line, 1, SyntaxScope::Punct);
        self.note_inline(self.i, definition, definition.trim_start().len());
    }

    fn feed_line(&mut self, line: &str, next_nonblank: Option<&str>) -> bool {
        let mut content = line.to_string();
        self.match_containers(&mut content);
        self.note_content(&content);
        if self.feed_open_fenced_code(&content) || self.feed_open_math(&content) { return true; }
        let html_has_closer = matches!(self.open_leaf(), Some(BuildKind::HtmlBlock { end: HtmlBlockEnd::BalancedTag { .. } | HtmlBlockEnd::Comment, .. }));
        if !html_has_closer && (self.feed_closing_div(&content) || self.feed_closing_html_container(&content)) { return true; }
        if self.feed_open_html_block(&content) || self.feed_open_indented_code(&content, next_nonblank) { return true; }
        self.close_finished_list(&content);
        if self.at_root_after_complete_block() && !self.leaf_open { return false; }
        if content.trim().is_empty() {
            if self.stack.len() == 1 { return false; }
            self.leaf_open = false;
            return true;
        }
        if !self.open_starters(&mut content) { return false; }
        self.note_content(&content);
        if content.trim().is_empty() { self.leaf_open = false; return true; }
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
            if !self.enter(idx, content) { break; }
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

    fn close_finished_list(&mut self, content: &str) {
        let Some((&idx, outer)) = self.stack.split_last() else { return };
        let list = &self.nodes[idx];
        let BuildKind::List { kind, start, .. } = list.kind else { return };
        // Each list is one uninterrupted run. A repeated number starts a new run.
        if let Some(marker) = list_marker(content) && marker.kind == kind && (!marker.ordered || marker.start == start + list.children.len())
            && self.content_in(&outer[1..], self.source.line(self.i - 1)).is_none_or(|line| !line.trim().is_empty()) { return; }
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
            if let Some((label, first)) = footnote_start(content) {
                if matches!(self.open_leaf(), Some(BuildKind::Paragraph { .. } | BuildKind::Table { .. })) { break; }
                self.note_marker(content, "[^]:".len() + label.len(), SyntaxScope::Link);
                self.open_container(BuildKind::Footnote { label });
                *content = first;
                continue;
            }
            let Some(marker) = list_marker(content) else { break };
            if marker.start != 1 && !self.numbering().continues(marker) { break; }
            if matches!(self.open_leaf(), Some(BuildKind::Paragraph { .. })) && !list_interrupts_paragraph(content) { break; }
            // `close_finished_list` has closed any list that this item doesn't continue.
            if !self.current_is_list() {
                if self.at_root_after_complete_block() { return false; }
                self.open_container(BuildKind::List { ordered: marker.ordered, start: marker.start, kind: marker.kind });
            }
            self.open_list_item(marker, content);
        }
        true
    }

    /// The numbering of the innermost container that isn't itself a list.
    fn numbering(&mut self) -> &mut Numbering {
        let depth = self.stack.len() - 1 - usize::from(self.current_is_list());
        &mut self.nodes[self.stack[depth]].numbering
    }

    fn open_node(&mut self, kind: BuildKind) -> usize {
        let idx = self.nodes.len();
        self.nodes.push(BuildNode { kind, children: Vec::new(), start_line: self.i, numbering: Numbering::new() });
        self.nodes[*self.stack.last().unwrap()].children.push(idx);
        idx
    }

    fn open_container(&mut self, kind: BuildKind) {
        let idx = self.open_node(kind);
        self.stack.push(idx);
    }

    /// Open an item in the list at the stack's tip, leaving `content` as the item's first line.
    fn open_list_item(&mut self, marker: Marker, content: &mut String) {
        self.numbering().item(marker);
        *content = strip_marker_content(content, marker);
        let (attrs, checked) = prepare_list_item(content);
        self.open_container(BuildKind::ListItem { attrs, checked, content_indent: marker.content_indent });
    }

    fn append_leaf(&mut self, line: &str) {
        self.leaf_open = if self.append_table_row(line) || self.append_definition_marker(line) || self.convert_paragraph_to_table(line)
            || self.convert_paragraph_to_definition_list(line) || self.append_paragraph_continuation(line) || self.open_fenced_code(line) {
                true
            } else if self.open_math(line) { self.leaf_open }
        else if self.open_fenced_div(line) { false }
        else if self.open_indented_code(line) { true }
        else if self.open_html_container(line) { false }
        else if self.open_html_block(line) { true }
        else if self.open_atx_heading(line) || self.open_lone_line(line) { false }
        else if thematic_line(line) {
                self.note_line(line, SyntaxScope::Punct);
                self.open_node(BuildKind::ThematicBreak);
                false
            } else { self.open_node(BuildKind::Paragraph { lines: vec![line.into()], own_line: !self.after_marker() }); true };
    }

    /// Whether a list marker or footnote label comes before the content of the current line.
    fn after_marker(&self) -> bool {
        let container = &self.nodes[*self.stack.last().unwrap()];
        container.start_line == self.i && matches!(container.kind, BuildKind::ListItem { .. } | BuildKind::Footnote { .. })
    }

    fn append_paragraph_continuation(&mut self, line: &str) -> bool {
        if !matches!(self.open_leaf(), Some(BuildKind::Paragraph { .. })) || self.interrupts_paragraph(line) { return false; }
        let Some(BuildKind::Paragraph { lines, .. }) = self.open_leaf() else { unreachable!() };
        lines.push(line.into());
        true
    }

    /// Whether `line` ends the paragraph above it.
    fn interrupts_paragraph(&self, line: &str) -> bool {
        self.starts_block(line) || list_interrupts_paragraph(line) || def_marker_rest(line).is_some() || self.lone_line(line).is_some()
    }

    fn starts_block(&self, line: &str) -> bool {
        if indent(line) > 3 { return false; }
        let t = line.trim_start();
        t.starts_with(['#', '>']) || t.starts_with("```") || t.starts_with("~~~") || fenced_div_start(line).is_some() || html_block_start(t).is_some()
            || self.block_anchor(t).is_some() || thematic_line(line) || self.math_start(line).is_some() || self.is_image_block(line)
    }

    fn block_anchor(&self, line: &str) -> Option<OpenTag> {
        let open = parse_open_tag(line)?;
        if open.tag != "a" || open.self_closing { return None; }
        let body = line[open.end..].trim_start();
        let first = if body.is_empty() { parse_open_tag(self.next_line()?.trim_start())? } else { parse_open_tag(body)? };
        is_block_child(&first.tag).then_some(open)
    }

    /// The line after the current one, as this container holds it.
    fn next_line(&self) -> Option<String> { self.content_in(&self.stack[1..], self.source.get(self.i + 1)?) }

    /// Whether the current line is a definition list's term, because a definition follows it.
    fn is_term(&self) -> bool { self.next_line().is_some_and(|next| def_marker_rest(&next).is_some()) }

    /// Whether `line` is only an image. One beside a list marker or footnote label is that item's text.
    fn is_image_block(&self, line: &str) -> bool { indent(line) <= 3 && !self.after_marker() && lone_image(line, self.options) && !self.is_term() }

    /// The attribute line or template token that `line` is.
    fn lone_line(&self, line: &str) -> Option<BuildKind> {
        if indent(line) > 3 { return None; }
        if let Some(attrs) = parse_attr_line(line) { return Some(BuildKind::AttrLine { attrs, text: line.trim().into() }); }
        let token = line_token(line, &self.options.templates)?;
        // An auto token can be inline text in a term or a paragraph with attributes.
        if token.form == TemplateForm::Auto && self.next_line().is_some_and(|next| def_marker_rest(&next).is_some() || parse_attr_line(&next).is_some()) {
            return None;
        }
        Some(BuildKind::TemplateToken(token))
    }

    fn open_lone_line(&mut self, line: &str) -> bool {
        let kind = if self.is_image_block(line) {
            BuildKind::Paragraph { lines: vec![line.into()], own_line: true }
        } else if let Some(kind) = self.lone_line(line) { kind }
        else { return false; };
        self.open_node(kind);
        true
    }

    fn convert_paragraph_to_table(&mut self, line: &str) -> bool {
        if !self.leaf_open { return false; }
        let Some(idx) = self.last_child() else { return false };
        let BuildKind::Paragraph { lines, .. } = &mut self.nodes[idx].kind else { return false };
        let Some(header_line) = lines.last() else { return false };
        if !header_line.contains('|') { return false; }
        let Some((aligns, attrs)) = parse_table_separator(line) else { return false };
        let header_no = self.i - 1;
        let mut grid = PipeGrid { above: vec![None; aligns.len()], aligns, ..Default::default() };
        if !grid.push_row(&mut self.trace, header_no, header_line) { return false; }
        lines.pop();
        let whole = lines.is_empty();
        self.note_line(line, SyntaxScope::Punct);
        let table = BuildKind::Table { attrs, caption: None, grid };
        if whole { *self.last_leaf().unwrap() = table; } else {
            let idx = self.open_node(table);
            self.nodes[idx].start_line = header_no;
        }
        true
    }

    fn append_table_row(&mut self, line: &str) -> bool {
        if !self.leaf_open { return false; }
        let Some(idx) = self.last_child() else { return false; };
        let BuildKind::Table { caption, grid, .. } = &mut self.nodes[idx].kind else { return false; };
        if caption.is_none() && let Some(text) = table_caption_line(line) {
            self.note_marker(line, 1, SyntaxScope::Punct);
            let (text, own) = self.term(self.i, text);
            let Some(BuildKind::Table { attrs, caption, .. }) = self.last_leaf() else { unreachable!() };
            attrs.merge(&own);
            *caption = Some(text);
            return true;
        }
        let marker = line_token(line, &self.options.templates).filter(|t| t.kind.is_marker());
        if let Some(token) = marker {
            match token.kind { TokenKind::Close if grid.sections == 0 => return false, TokenKind::Close => grid.sections -= 1, _ => grid.sections += 1 }
            grid.above.fill(None);
            grid.rows.push(DraftTableEntry::Token(self.i, token));
            return true;
        }
        if line.trim().is_empty() || !line.contains('|') && self.starts_block(line) || parse_attr_line(line).is_some() { return false; }
        let BuildKind::Table { grid, .. } = &mut self.nodes[idx].kind else { unreachable!() };
        grid.push_row(&mut self.trace, self.i, line)
    }

    fn append_definition_marker(&mut self, line: &str) -> bool {
        if !matches!(self.open_leaf(), Some(BuildKind::DefinitionList { .. })) { return false; }
        let Some(definition) = def_marker(line) else { return false };
        self.note_definition(line, &definition);
        let Some(BuildKind::DefinitionList { item }) = self.last_leaf() else { unreachable!() };
        item.definitions.push(definition);
        true
    }

    // Dialect: definition lists are a leaf block. Glued term lines (the open
    // paragraph) plus glued single-line `: definition` lines; no block
    // continuations. A blank line ends the run.
    fn convert_paragraph_to_definition_list(&mut self, line: &str) -> bool {
        let Some(definition) = def_marker(line) else { return false };
        let Some(BuildKind::Paragraph { lines, .. }) = self.open_leaf() else { return false };
        let lines = mem::take(lines);
        let start = self.nodes[self.last_child().unwrap()].start_line;
        let terms = lines.iter().enumerate().map(|(i, line)| self.term(start + i, line)).collect();
        self.note_definition(line, &definition);
        *self.last_leaf().unwrap() = BuildKind::DefinitionList { item: DraftDefinitionItem { terms, definitions: vec![definition] } };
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

    /// A `:::` line closes its fenced div even when a list or other container is still open inside it (innermost matching div wins).
    fn feed_closing_div(&mut self, line: &str) -> bool {
        let Some(len) = fenced_div_close(line) else { return false };
        let Some(depth) = self.stack.iter().rposition(|&idx| matches!(self.nodes[idx].kind, BuildKind::Div { fence_len, .. } if fence_len == len)) else {
            return false;
        };
        self.note_line(line, SyntaxScope::Punct);
        if let BuildKind::Div { close_line, .. } = &mut self.nodes[self.stack[depth]].kind { *close_line = Some(self.i); }
        self.stack.truncate(depth);
        self.leaf_open = false;
        true
    }

    fn open_html_container(&mut self, line: &str) -> bool {
        if !self.can_nest() { return false; }
        let tag = line.trim();
        let Some(mut open) = container_tag(tag) else { return false };
        if open.end != tag.len() || open.tag == "table" || open.attrs.take_pair("markdown").as_deref() != Some("1") { return false; }
        self.note_line(line, SyntaxScope::Punct);
        self.open_container(BuildKind::HtmlContainer { tag: open.tag, attrs: open.attrs, close_line: None });
        true
    }

    fn feed_closing_html_container(&mut self, line: &str) -> bool {
        let tag = line.trim();
        let Some((name, end)) = parse_close_tag(tag) else { return false };
        if end != tag.len() { return false; }
        let Some(depth) = self.stack.iter().rposition(|&idx| matches!(self.nodes[idx].kind, BuildKind::HtmlContainer { .. })) else { return false };
        let BuildKind::HtmlContainer { tag, close_line, .. } = &mut self.nodes[self.stack[depth]].kind else { return false };
        if *tag != name { return false; }
        *close_line = Some(self.i);
        self.note_line(line, SyntaxScope::Punct);
        self.stack.truncate(depth);
        self.leaf_open = false;
        true
    }

    /// Warn for constructs whose explicit closer never arrived: the containers still on the stack when input ran out, plus the leaf still open under the stack tip. A leaf terminated earlier by a container close is legal CommonMark and not reported.
    fn trace_unclosed(&mut self) {
        for &idx in self.stack.iter().skip(1) {
            let line = self.nodes[idx].start_line;
            if let BuildKind::Div { fence_len, .. } = &self.nodes[idx].kind { self.trace.unclosed(line, "fenced div", &":".repeat(*fence_len)); }
            if let BuildKind::HtmlContainer { tag, .. } = &self.nodes[idx].kind { self.trace.unclosed(line, "markdown container", &format!("</{tag}>")); }
        }
        if let Some(idx) = self.last_child() {
            let line = self.nodes[idx].start_line;
            match &self.nodes[idx].kind {
                BuildKind::FencedCode { ch, len, close_line: None, .. } => { self.trace.unclosed(line, "fenced code block", &ch.to_string().repeat(*len)); }
                BuildKind::Math { close, closed: false, .. } => { self.trace.unclosed(line, "math block", close); }
                BuildKind::HtmlBlock { end: HtmlBlockEnd::Comment, closed: false, .. } => { self.trace.unclosed(line, "raw HTML block", "-->"); }
                BuildKind::HtmlBlock { end: HtmlBlockEnd::BalancedTag { tag, .. }, closed: false, .. } => {
                    self.trace.unclosed(line, "raw HTML block", &format!("</{tag}>"));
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
        let (mut text, attrs) = self.take_attrs(self.i, &t[n..]);
        if let Some(pos) = closing_hashes(&text) { text = text[..pos].trim_end().to_string(); }
        self.note_inline(self.i, &t[n..], text.len());
        self.note_marker(line, n, SyntaxScope::Punct);
        self.numbering().heading(n as u8);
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
        let (end, closed) = if let Some(open) = container_tag(t).or_else(|| self.block_anchor(t)) {
            let mut depth = 0;
            update_html_tag_depth(t, &open.tag, &mut depth);
            (HtmlBlockEnd::BalancedTag { tag: open.tag, depth }, depth == 0)
        } else if let Some(block) = html_block_start(t) { block }
        else { return false; };
        self.open_node(BuildKind::HtmlBlock { end, raw: format!("{line}\n"), closed });
        true
    }

    fn feed_open_html_block(&mut self, line: &str) -> bool {
        let Some(BuildKind::HtmlBlock { end, raw, closed: closed @ false }) = self.last_leaf() else { return false };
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
                    | BuildKind::HtmlBlock { closed: false, .. } | BuildKind::FencedCode { close_line: None, .. } | BuildKind::Math { closed: false, .. }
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
        self.open_node(BuildKind::FencedCode { ch, len, fence_indent, info: info.to_string(), text: String::new(), close_line: None });
        true
    }

    fn feed_open_fenced_code(&mut self, line: &str) -> bool {
        let cur_line = self.i;
        let Some(BuildKind::FencedCode { ch, len, fence_indent, text, close_line: close_line @ None, .. }) = self.last_leaf() else { return false };
        let closes = fence_close(line, *ch, *len);
        if closes { *close_line = Some(cur_line); } else {
            text.push_str(&strip_indent(line, *fence_indent));
            text.push('\n');
        }
        self.leaf_open = !closes;
        if closes { self.note_line(line, SyntaxScope::Punct); }
        true
    }

    /// The formula that `line` opens, which is closed already when all of it is on the line. One of those beside a list marker or footnote label is that item's text.
    fn math_start(&self, line: &str) -> Option<BuildKind> {
        if !matches!(self.options.math, MathMode::Brackets | MathMode::Dollars) || indent(line) > 3 { return None; }
        let (close, rest) = [("\\[", "\\]"), ("$$", "$$")].into_iter().find_map(|(open, close)| Some((close, line.trim().strip_prefix(open)?)))?;
        if rest.is_empty() { return Some(BuildKind::Math { close, attrs: Attr::default(), tex: String::new(), closed: false }); }
        let (tex, attrs) = math_end(rest, close).filter(|_| !self.after_marker())?;
        Some(BuildKind::Math { close, attrs, tex, closed: true })
    }

    fn open_math(&mut self, line: &str) -> bool {
        let Some(math) = self.math_start(line) else { return false };
        self.leaf_open = matches!(math, BuildKind::Math { closed: false, .. });
        self.open_node(math);
        self.take_attrs(self.i, line);
        true
    }

    fn feed_open_math(&mut self, line: &str) -> bool {
        let Some(BuildKind::Math { close, attrs, tex, closed: closed @ false }) = self.last_leaf() else { return false };
        *closed = if let Some((text, own)) = math_end(line, close) && text.is_empty() { *attrs = own; true } else {
            tex.push_str(line);
            tex.push('\n');
            false
        };
        self.leaf_open = !*closed;
        if !self.leaf_open { self.take_attrs(self.i, line); }
        true
    }

    fn current_is_list(&self) -> bool { self.stack.last().is_some_and(|&idx| matches!(self.nodes[idx].kind, BuildKind::List { .. })) }

    fn at_root_after_complete_block(&self) -> bool { self.stack.len() == 1 && !self.nodes[0].children.is_empty() }

    fn can_nest(&self) -> bool { self.stack.len() <= self.options.max_block_depth }

    /// Sanitize one raw HTML chunk when building a semantic document (`Warnings` level); trace-only parses never consume the sanitized HTML or warnings.
    fn sanitize_raw(&mut self, raw: String, start_line: usize) -> String {
        if self.trace.level != TraceLevel::Warnings { return raw; }
        let (raw, unclosed) = sanitize_raw_html(&raw, &self.options.templates);
        if let Some(line) = unclosed { self.trace.unclosed(start_line + line, "comment", "-->"); }
        raw
    }

    /// The children of node `idx`, each with the line where it ends: the next sibling's start, or `end` for the last.
    fn take_children(&mut self, idx: usize, end: usize) -> Vec<(usize, usize)> {
        let children = mem::take(&mut self.nodes[idx].children);
        let ends = children.iter().skip(1).map(|&next| self.nodes[next].start_line).chain([end]).collect::<Vec<_>>();
        children.into_iter().zip(ends).collect()
    }

    /// Drafts for the children of node `idx`, whose lines strip `strip` and whose content ends at line `end`. Each span runs from the child's start to the next sibling's (or `end`), cut after a closing fence or `</tag>` line and back over blank lines.
    fn finish_children(&mut self, idx: usize, strip: Option<Strip>, end: usize, strips: &mut Vec<Strip>) -> Vec<Draft> {
        let outer = self.trace.prefix.len();
        if let Some(strip) = strip {
            strips.push(strip);
            match strip { Strip::Quote => self.trace.prefix.push_str("> "), Strip::Indent(n) => { for _ in 0..n { self.trace.prefix.push(' '); } } }
        }
        let mut out = Vec::new();
        for (child, mut end) in self.take_children(idx, end) {
            let node = &self.nodes[child];
            let close = match &node.kind { BuildKind::Div { close_line, .. } | BuildKind::HtmlContainer { close_line, .. } => *close_line, _ => None };
            if let Some(line) = close { end = end.min(line + 1); }
            let blanks = (node.start_line..end).rev().take_while(|&line| is_blank_in(strips, self.source.line(line))).count();
            if let Some(draft) = self.finish_node(child, end - blanks, strips) { out.push(draft); }
        }
        if strip.is_some() { strips.pop(); }
        self.trace.prefix.truncate(outer);
        if idx == 0 { out } else { bind_ials(out, &mut self.trace) }
    }

    fn take_kind(&mut self, idx: usize) -> BuildKind { mem::replace(&mut self.nodes[idx].kind, BuildKind::Root) }

    /// The draft for node `idx`, whose content ends at line `end`. A paragraph holding only link reference definitions has none.
    fn finish_node(&mut self, idx: usize, end: usize, strips: &mut Vec<Strip>) -> Option<Draft> {
        let start = self.nodes[idx].start_line;
        let kind = self.take_kind(idx);
        let block = match kind {
            BuildKind::Root | BuildKind::ListItem { .. } => unreachable!("`finish_children` handles the root and the List arm takes its items"),
            BuildKind::BlockQuote => DraftBlock::BlockQuote { attrs: Attr::default(), children: self.finish_children(idx, Some(Strip::Quote), end, strips) },
            BuildKind::List { ordered, start, .. } => {
                let mut items = Vec::new();
                for (item, end) in self.take_children(idx, end) {
                    let BuildKind::ListItem { attrs, checked, content_indent } = self.take_kind(item) else { continue };
                    items.push(DraftListItem { attrs, checked, blocks: self.finish_children(item, Some(Strip::Indent(content_indent)), end, strips) });
                }
                DraftBlock::List { attrs: Attr::default(), ordered, start, items }
            }
            BuildKind::Footnote { label } => {
                let keep = crate::ast::define_footnote(&mut self.footnote_defs, &label, &mut self.trace.diagnostics);
                let children =
                    if keep || self.trace.level != TraceLevel::Warnings { self.finish_children(idx, Some(Strip::Indent(4)), end, strips) } else { Vec::new() };
                DraftBlock::Footnote { label: keep.then_some(label), children }
            }
            BuildKind::DefinitionList { item } => DraftBlock::DefinitionList { attrs: Attr::default(), items: vec![item] },
            BuildKind::HtmlContainer { tag, attrs, close_line } => {
                DraftBlock::HtmlContainer { tag, attrs, children: self.finish_children(idx, None, close_line.unwrap_or(end), strips) }
            }
            BuildKind::Div { attrs, close_line, .. } => {
                let children = self.finish_children(idx, None, close_line.unwrap_or(end), strips);
                DraftBlock::Div { attrs, fence: Fence { start, end: close_line }, children }
            }
            BuildKind::FencedCode { info, text, close_line, .. } => {
                let fence = Fence { start, end: close_line };
                let info = info.trim().to_string();
                if let Some((format, n)) = raw_attr(&info) && n == info.len() {
                    DraftBlock::Raw { fence, format: format.to_string(), text }
                } else if let Some(lang) = script_fence_lang(&info) { DraftBlock::Script { fence, lang: lang.to_string(), info, text } }
                else { let (lang, attrs) = parse_fence_info(&info); DraftBlock::CodeBlock { attrs, fence: Some(fence), info, lang, text } }
            }
            BuildKind::Math { tex, attrs, .. } => DraftBlock::Math { attrs, tex: tex.trim_end().to_string() },
            BuildKind::Paragraph { lines, own_line } => self.finish_paragraph(&lines, own_line, start)?,
            BuildKind::AttrLine { attrs, text } => DraftBlock::AttrLine { attrs, text },
            BuildKind::TemplateToken(token) => DraftBlock::TemplateToken(token),
            BuildKind::Heading { level, attrs, text } => DraftBlock::Heading { level, attrs, text },
            BuildKind::ThematicBreak => DraftBlock::ThematicBreak { attrs: Attr::default() },
            BuildKind::IndentedCode { text } => DraftBlock::CodeBlock { attrs: Attr::default(), fence: None, info: String::new(), lang: None, text },
            BuildKind::HtmlBlock { raw, .. } => {
                if self.trace.level == TraceLevel::Full { self.trace.regions.push(Region::Html { start, end }); }
                DraftBlock::Html { raw: self.sanitize_raw(raw, start) }
            }
            BuildKind::Table { attrs, caption, grid: PipeGrid { head, rows, .. } } => DraftBlock::Table { attrs, head, rows, caption },
        };
        Some(Draft { start, end, block })
    }

    fn finish_paragraph(&mut self, lines: &[String], own_line: bool, start_line: usize) -> Option<DraftBlock> {
        let mut i = 0;
        while let Some((label, link_ref, next)) = parse_link_ref_at(lines, i, self.options.max_link_paren_depth) {
            self.add_link_def(label, link_ref);
            for n in i..next { self.trace.line_syntax(start_line + n, SyntaxScope::Link); }
            i = next;
        }
        if i >= lines.len() { return None; }
        let text = lines[i..].iter().map(|line| line.trim_start()).collect::<Vec<_>>().join("\n").trim_end().to_string();
        if self.trace.level == TraceLevel::Full {
            self.trace.regions.push(Region::Paragraph { start: start_line + i, end: start_line + lines.len(), prefix: self.trace.prefix.clone() });
        }
        Some(DraftBlock::Paragraph { attrs: Attr::default(), text, own_line })
    }
}

fn line_at<S: AsRef<str>>(lines: &[S], i: usize) -> Option<&str> { lines.get(i).map(AsRef::as_ref) }

fn parse_link_ref_at<S: AsRef<str>>(lines: &[S], i: usize, max_parens: usize) -> Option<(String, LinkRef, usize)> {
    let line = line_at(lines, i)?;
    if indent(line) > 3 { return None; }
    let t = line.trim_start();
    if !t.starts_with('[') || t.starts_with("[^") { return None; }
    let (label, mut rest, mut next) = scan_link_ref_label(lines, i)?;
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
    let mut line = line_at(lines, i)?.trim_start().strip_prefix('[')?;
    let (mut label, mut next, mut len, mut has_nonspace) = (String::new(), i + 1, 0usize, false);
    loop {
        let mut escaped = false;
        for (off, ch) in line.char_indices() {
            if escaped { escaped = false; }
            else if ch == '\\' { escaped = true; }
            else if ch == '[' { return None; }
            else if ch == ']' {
                let rest = line[off + 1..].strip_prefix(':')?;
                return has_nonspace.then(|| (label, rest.trim_start().to_string(), next));
            }
            label.push(ch);
            has_nonspace |= !ch.is_whitespace();
            len += 1;
            if len > 999 { return None; }
        }
        line = line_at(lines, next)?.trim_start();
        if line.is_empty() { return None; }
        label.push('\n');
        len += 1;
        if len > 999 { return None; }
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
    let (class, braced) = rest.split_at(rest.find(|ch: char| ch.is_whitespace() || ch == '{').unwrap_or(rest.len()));
    let mut attrs = Attr::default();
    if !class.is_empty() { attrs.push_class(class); }
    let braced = braced.trim_start();
    if !braced.is_empty() { attrs.merge(&trailing_attr(braced).filter(|&(_, used)| used == braced.len())?.0); }
    Some((n, attrs))
}

fn fenced_div_close(line: &str) -> Option<usize> { let t = line.trim(); (t.len() >= 3 && t.bytes().all(|b| b == b':') && indent(line) <= 3).then_some(t.len()) }

pub(crate) struct OpenTag { pub tag: String, pub end: usize, pub self_closing: bool, pub attrs: Attr }

enum HtmlBlockEnd { BlankLine, Comment, BalancedTag { tag: String, depth: usize } }

fn html_block_start(line: &str) -> Option<(HtmlBlockEnd, bool)> {
    if !line.starts_with('<') { return None; }
    if line.starts_with("<!--") {
        let end = comment_end(line);
        // A comment followed by prose is inline, not the start of a raw HTML block.
        return end.is_none_or(|i| line[i..].trim().is_empty()).then_some((HtmlBlockEnd::Comment, end.is_some()));
    }
    is_md_block_html_tag(&html_tag_name(line)?).then_some((HtmlBlockEnd::BlankLine, false))
}

pub(crate) fn html_tag_name(line: &str) -> Option<String> {
    let rest = line.strip_prefix("</").or_else(|| line.strip_prefix('<'))?;
    let end = tag_name_end(rest)?;
    let next = rest[end..].chars().next().unwrap_or('>');
    if next.is_ascii_whitespace() || next == '>' || next == '/' { Some(rest[..end].to_ascii_lowercase()) } else { None }
}

pub(crate) fn is_block_child(tag: &str) -> bool {
    matches!(tag, "blockquote" | "div" | "dl" | "figure" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "hr" | "ol" | "p" | "pre" | "section" | "table" | "ul")
}

// Some tags start a raw HTML block on their own line but aren't block children of a link.
fn is_md_block_html_tag(tag: &str) -> bool {
    is_block_child(tag) || matches!(tag, "caption" | "dd" | "dt" | "figcaption" | "li" | "tbody" | "td" | "template" | "tfoot" | "th" | "thead" | "tr")
}

pub(crate) fn is_md_phrasing_html_tag(tag: &str) -> bool {
    matches!(
        tag, "a" | "abbr" | "b" | "br" | "code" | "del" | "em" | "i" | "img" | "input" | "ins" | "kbd" | "mark" | "s" | "span" | "strong" | "sub" | "sup" | "u"
    )
}

/// The `md` raw-HTML subset: the vocabulary pure `md` can emit (minus the internal `script` carrier), the conventional phrasing tags (`u`, `kbd`, `b`, `i`, `ins`, `s`), and custom elements (any name containing `-`). Author-written tags outside this set are literal text.
fn is_md_html_tag(tag: &str) -> bool { tag.contains('-') || is_md_block_html_tag(tag) || is_md_phrasing_html_tag(tag) }

fn container_tag(line: &str) -> Option<OpenTag> {
    let open = parse_open_tag(line)?;
    (!open.self_closing && is_balanced_html_container_tag(&open.tag)).then_some(open)
}

/// Subset container elements that open bareline balanced blocks: the containers `md` can emit, plus custom elements.
fn is_balanced_html_container_tag(tag: &str) -> bool {
    tag.contains('-') || is_md_block_html_tag(tag) && !matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "hr" | "p")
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
    let ws = after.len() - trim_html_ws(after).len();
    after[ws..].starts_with('>').then(|| (tag, 2 + name_end + ws + 1))
}

/// Advance the balanced-block scan across `line`, tracking `tag`'s nesting `depth`. Comments hide their content, and tags outside the `md` subset are read as text (matching `sanitize_raw_html`'s escapes), so a `</div>` inside a rejected tag's attributes still counts.
fn update_html_tag_depth(mut line: &str, tag: &str, depth: &mut usize) { while let Some(n) = balanced_tag_end(line, tag, depth) { line = &line[n..]; } }

fn balanced_tag_end(line: &str, tag: &str, depth: &mut usize) -> Option<usize> {
    let mut i = 0;
    while i < line.len() {
        let Some(rel) = line[i..].find('<') else { break };
        i += rel;
        let rest = &line[i..];
        if rest.starts_with("<!--") { i += comment_end(rest).unwrap_or(rest.len()); continue; }
        if let Some((name, len)) = parse_close_tag(rest) {
            i += len;
            if name == tag { *depth = depth.saturating_sub(1); if *depth == 0 { return Some(i); } }
        } else if let Some(open) = parse_open_tag(rest) {
            if open.tag == tag && !open.self_closing && !is_void_html_tag(tag) { *depth += 1; }
            i += open.end;
        } else { i += 1; }
    }
    None
}

pub(crate) fn inline_template(src: &str, open: OpenTag) -> (String, usize) {
    let mut depth = 1;
    let end = if open.self_closing { open.end } else { balanced_tag_end(&src[open.end..], &open.tag, &mut depth).map_or(src.len(), |n| open.end + n) };
    let (mut raw, _) = sanitize_raw_html(&src[..end], &[]);
    for _ in 0..depth { raw.push_str("</template>"); }
    (raw, end)
}

pub(crate) enum HtmlPart { Token(TemplateToken), Escape, Comment { closed: bool } }

/// Inspect the original source. Escaping a rejected tag before reading a field would change its name.
pub(crate) fn scan_raw_html(raw: &str, templates: &[TemplateDelimiter], mut emit: impl FnMut(Range<usize>, HtmlPart)) {
    let mut i = 0;
    while i < raw.len() {
        if templates.is_empty() {
            let Some(next) = raw[i..].find('<') else { break };
            i += next;
        }
        let cur = &raw[i..];
        if let Some(rest) = cur.strip_prefix('<') {
            if cur.starts_with("<!--") {
                let len = comment_end(cur);
                let end = i + len.unwrap_or(cur.len());
                emit(i..end, HtmlPart::Comment { closed: len.is_some() });
                i = end;
            } else if let Some((_, len)) = parse_close_tag(cur) { i += len; }
            else if let Some(open) = parse_open_tag(cur) { i += open.end; } else {
                if rest.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) { emit(i..i + 1, HtmlPart::Escape); }
                i += 1;
            }
        } else if let Some((token, end)) = token_at(raw, i, templates, false) {
            emit(i..end, HtmlPart::Token(token));
            i = end;
        } else { i += cur.chars().next().unwrap().len_utf8(); }
    }
}

fn sanitize_raw_html(raw: &str, templates: &[TemplateDelimiter]) -> (String, Option<usize>) {
    let mut out = String::with_capacity(raw.len());
    let mut at = 0;
    let mut unclosed = None;
    scan_raw_html(raw, templates, |range, part| {
        out.push_str(&raw[at..range.start]);
        match part {
            HtmlPart::Escape => out.push_str("&lt;"),
            HtmlPart::Token(t) => out.push_str(&crate::render_inlines(&[Inline::Operation(t.into())])),
            HtmlPart::Comment { closed } => {
                out.push_str(&raw[range.clone()]);
                if !closed {
                    out.push_str("-->\n");
                    // A comment opening the block already has an unclosed-block warning.
                    let before = &raw[..range.start];
                    if !before.trim().is_empty() { unclosed = Some(before.matches('\n').count()); }
                }
            }
        }
        at = range.end;
    });
    out.push_str(&raw[at..]);
    (out, unclosed)
}

fn trim_html_ws(s: &str) -> &str { s.trim_start_matches(|c: char| c.is_ascii_whitespace()) }

pub(crate) fn parse_open_tag(line: &str) -> Option<OpenTag> {
    let rest = line.strip_prefix('<')?;
    let name_end = tag_name_end(rest)?;
    let tag = rest[..name_end].to_ascii_lowercase();
    if !is_md_html_tag(&tag) { return None; }
    let mut attrs = Attr::default();
    let mut i = 1 + name_end;
    loop {
        let start = i;
        let attr = trim_html_ws(&line[i..]);
        i = line.len() - attr.len();
        if attr.starts_with("/>") || attr.starts_with('>') {
            let self_closing = attr.starts_with('/');
            let end = i + if self_closing { 2 } else { 1 };
            return Some(OpenTag { tag, end, self_closing, attrs });
        }
        if start == i || !attr.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | ':')) { return None; }
        let len = attr.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')))?;
        i += len;
        let mut value = "";
        if let Some(rest) = trim_html_ws(&attr[len..]).strip_prefix('=') { (i, value) = parse_html_attr_value(line, line.len() - trim_html_ws(rest).len())?; }
        attrs.set_pair(attr[..len].to_ascii_lowercase(), decode_entities(value));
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

fn parse_html_attr_value(raw: &str, i: usize) -> Option<(usize, &str)> {
    let first = raw[i..].chars().next()?;
    if first == '\'' || first == '"' {
        let rest = &raw[i + first.len_utf8()..];
        let close = rest.find(first)?;
        return Some((i + close + 2, &rest[..close]));
    }
    let mut end = i;
    while end < raw.len() {
        let ch = raw[end..].chars().next()?;
        if ch.is_ascii_whitespace() || matches!(ch, '"' | '\'' | '=' | '<' | '>' | '`') { break; }
        end += ch.len_utf8();
    }
    (end > i).then_some((end, &raw[i..end]))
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

/// Cell slices before unescaping. Each slice keeps its start offset within the trimmed line.
fn table_cells(line: &str) -> Vec<(usize, &str)> {
    let line = line.trim();
    let mut cells = Vec::new();
    let mut start = 0;
    let mut esc = false;
    for (i, ch) in line.char_indices() {
        if esc { esc = false; continue; }
        if ch == '\\' { esc = true; }
        if ch != '|' { continue; }
        if i > 0 { cells.push((start, &line[start..i])); }
        start = i + 1;
    }
    if start < line.len() { cells.push((start, &line[start..])); }
    cells
}

fn parse_table_separator(line: &str) -> Option<(Vec<Align>, Attr)> {
    if !line.contains('|') { return None; }
    let cells = table_cells(line);
    let mut aligns = Vec::new();
    let mut widths = Vec::new();
    for (_, cell) in cells {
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

fn list_interrupts_paragraph(line: &str) -> bool {
    let Some(marker) = list_marker(line) else { return false };
    let content = strip_marker_content(line, marker);
    !content.trim().is_empty() && (!marker.ordered || marker.start == 1)
}
/// The TeX and attributes of a formula's last line, if `close` ends it.
fn math_end(line: &str, close: &str) -> Option<(String, Attr)> {
    let (text, attrs) = strip_trailing_attr(line);
    let at = find_unescaped(&text, 0, close)?;
    (at + close.len() == text.len()).then(|| (text[..at].trim().into(), attrs))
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
