use crate::ast::{
    Align, Attr, Block, DefinitionItem, DefinitionTerm, Document, Footnote, Inline, ListItem, Panel, TableCellData, TableEntry, TableRow, TableRowData,
};
use crate::attrs::{
    normalize_label, parse_attr_line, parse_braced_attr, parse_fence_info, parse_span_ial, raw_attr, script_fence_lang, strip_trailing_attr, trailing_attr_span,
};
use crate::entity::{decode_entities, decode_escaped};
use crate::fill::Field;
use crate::inline::{InlineContext, LinkRef, lone_image, parse_inlines, parse_link_destination, trailing_attr};
use crate::line::Line;
use crate::scan::find_unescaped;
use crate::template::{TemplateScan, TemplateToken, TokenKind, line_token};
use crate::{Diagnostic, MathMode, Options, TemplateDelimiter, TemplateForm, frontmatter};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::{mem, ops::Range};

pub fn parse_document<'a>(src: &'a str, options: &Options, slices: Option<&mut Vec<&'a str>>, fields: Vec<Field>) -> Document {
    let source = Source::new(src, options.frontmatter);
    let mut parser = Parser::new(&source, options, TraceLevel::Warnings, SpanMode::None);
    if !fields.is_empty() {
        parser.trace.content_starts.resize(source.lines.len(), 0);
        for mut field in fields {
            let line = source.line_at(field.at).min(source.lines.len().saturating_sub(1));
            field.at -= source.starts[line];
            parser.trace.fields.entry(line).or_default().push_back(field);
        }
    }
    let drafts = parser.parse_blocks();
    if let Some(slices) = slices {
        slices.extend(drafts.iter().filter(|d| !matches!(d.block, DraftBlock::Footnote { .. })).map(|d| &src[source.bytes(d.start, d.end)]));
    }
    let ctx = InlineContext::new(options, &parser.link_defs, &parser.footnote_defs);
    let mut pending = VecDeque::new();
    let mut blocks = Vec::with_capacity(drafts.len());
    let mut finish = |draft| finalize_block(draft, &ctx, &mut pending);
    let mut drafts = drafts.into_iter().peekable();
    // Fields with no prose, such as those in a raw table, precede their containing block.
    for (line, fields) in parser.trace.fields {
        if fields.is_empty() { continue; }
        while let Some(d) = drafts.next_if(|d| d.end <= line) { blocks.extend(finish(d)); }
        blocks.push(Block::Plain { children: fields.into_iter().map(|f| crate::inline::field_span(f.name, vec![])).collect() });
    }
    blocks.extend(drafts.filter_map(finish));
    let mut footnotes = Vec::new();
    while let Some((label, body)) = pending.pop_front() {
        let blocks = finalize_blocks(body, &ctx, &mut pending);
        footnotes.push(Footnote { label, blocks });
    }
    footnotes.extend(ctx.notes.into_inner());
    parser.trace.diagnostics.sort_by_key(|d| d.line);
    Document { blocks, footnotes, diagnostics: parser.trace.diagnostics, frontmatter: source.frontmatter.replace("\r\n", "\n").replace('\r', "\n") }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpanMode { None, TopLevel, All }

pub(crate) fn parse_source<'a>(src: &'a str, options: &Options, level: TraceLevel, spans: SpanMode) -> Parsed<'a> {
    debug_assert!(level != TraceLevel::Warnings);
    let source = Source::new(src, options.frontmatter);
    let mut parser = Parser::new(&source, options, level, spans);
    let blocks = parser.parse_blocks();
    if spans != SpanMode::None || !options.templates.is_empty() { draft_spans(blocks, 0, false, &mut parser.trace); }
    if spans != SpanMode::None { parser.trace.spans.sort_by_key(|s| (s.start, s.depth)); }
    Parsed { link_defs: parser.link_defs, footnote_defs: parser.footnote_defs, trace: parser.trace, source }
}

/// Everything parse post-passes need: the event trace and the link/footnote tables for building an `InlineContext` over trace regions.
pub(crate) struct Parsed<'a> { pub trace: Trace, pub link_defs: HashMap<String, LinkRef>, pub footnote_defs: HashSet<String>, pub source: Source<'a> }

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
    /// Per line, the byte offset where container syntax ends (`Full` or preview; empty otherwise). Unparsed lines start at byte 0.
    pub content_starts: Vec<usize>, fields: BTreeMap<usize, VecDeque<Field>>, level: TraceLevel, span_mode: SpanMode,
}

impl Trace {
    fn new(level: TraceLevel, span_mode: SpanMode, lines: usize) -> Self {
        Self { fields: BTreeMap::new(), diagnostics: Vec::new(), regions: Vec::new(), syntax: Vec::new(), spans: Vec::new(), standalone: Vec::new(), groups: 0,
            content_starts: if level == TraceLevel::Full { vec![0; lines] } else { Vec::new() }, level, span_mode }
    }
    fn prose(&mut self, line: usize, start: usize, text: String) -> Prose {
        let len = text.trim_start().len();
        if self.level == TraceLevel::Full && len > 0 { self.regions.push(Region::Inline { line, start, end: start + len }); }
        let mut fields = Vec::new();
        self.fields_at(line, start, len, text.len() - len, &mut fields);
        Prose { text, fields }
    }

    /// Attach fields in a container prefix to the start of its prose.
    fn fields_at(&mut self, line: usize, start: usize, len: usize, offset: usize, dest: &mut Vec<Field>) {
        let Some(fields) = self.fields.get_mut(&line) else { return };
        while let Some(mut field) = fields.pop_front_if(|f| f.at <= start + len) {
            field.at = offset + field.at.saturating_sub(start);
            dest.push(field);
        }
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

/// Physical lines and original byte boundaries. Parsing starts after the optional header.
pub(crate) struct Source<'a> { pub lines: Vec<&'a str>, pub starts: Vec<usize>, pub frontmatter: &'a str }

impl<'a> Source<'a> {
    fn new(src: &'a str, frontmatter: bool) -> Self {
        let starts = crate::line::line_offsets(src);
        let lines = starts.windows(2).map(|p| src[p[0]..p[1]].trim_end_matches(['\r', '\n'])).collect();
        let extent = if frontmatter { frontmatter::extent(src).unwrap_or(0) } else { 0 };
        Self { lines, starts, frontmatter: &src[..extent] }
    }

    pub fn bytes(&self, start: usize, end: usize) -> Range<usize> { self.starts[start]..self.starts[end] }
    pub fn line_at(&self, byte: usize) -> usize { self.starts.partition_point(|&start| start <= byte) - 1 }
    pub fn line_end(&self, i: usize) -> usize { self.starts[i] + self.lines[i].len() }
}

struct Parser<'a> {
    lines: &'a [&'a str], i: usize, options: &'a Options, link_defs: HashMap<String, LinkRef>, footnote_defs: HashSet<String>, trace: Trace, stack: Vec<Frame>,
    open_leaf: Option<OpenLeaf>
}

struct DraftListItem { attrs: Attr, checked: Option<bool>, blocks: Vec<Draft> }

#[derive(Default)]
struct Prose { text: String, fields: Vec<Field> }

impl Prose { fn parse(self, ctx: &InlineContext<'_>) -> Vec<Inline> { parse_inlines(&self.text, ctx, self.fields) } }
struct DraftDefinitionItem { terms: Vec<(Prose, Attr)>, definitions: Vec<Prose> }

type DraftTableRow = TableRowData<Prose>;
type DraftTableCell = TableCellData<Prose>;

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
        let base = trace.content_starts.get(line).copied().unwrap_or_default();
        let initial = trace.syntax.len();
        let mark = |trace: &mut Trace, at: usize, len: usize, scope| {
            if full { trace.syntax.push(SyntaxRange { line, start: base + at, end: base + at + len, scope }); }
        };
        if full {
            if text.starts_with('|') { mark(trace, 0, 1, SyntaxScope::Punct); }
            for &(at, field) in &raw { if at + field.len() < text.len() { mark(trace, at + field.len(), 1, SyntaxScope::Punct); } }
        }
        // Expand a leading colspan to the same slots as repeated pipes. Don't displace authored fields.
        let mut fields = raw;
        if spare > 0 && text.contains("{:") {
            for (at, field) in mem::take(&mut fields) {
                let trimmed = field.trim_start();
                if let Some((attrs, end)) = parse_span_ial(trimmed) && attrs.classes.is_empty() && attrs.id.is_none() && attrs.pairs.len() == 1
                    && let Some(width) = attrs.pair("colspan").and_then(|n| n.parse::<usize>().ok()) && (2..=spare + 1).contains(&width) {
                        let start = at + field.len() - trimmed.len();
                        mark(trace, start, end, SyntaxScope::Attr);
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
                for &(p, _) in &fields[col..col + origin.width] { mark(trace, p, 1, SyntaxScope::Punct); }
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
            let start = base + at + field.len() - field.trim_start().len();
            let mut content = trace.prose(line, start, field.trim().into());
            if field.contains("\\|") { content.text = content.text.replace("\\|", "|"); }
            cells.push(DraftTableCell { attrs, header: head.is_empty(), align: aligns[col], content });
            col += width;
        }
        let built = DraftTableRow { attrs: Attr::default(), cells };
        if head.is_empty() { head.push(built); }
        else { rows.push(DraftTableEntry::Row(built)); }
        true
    }
}

/// A draft block and its source span. Each pass that reshapes drafts keeps `start`/`end` covering the block's source lines.
struct Draft { start: usize, end: usize, attrs: Option<Attr>, block: DraftBlock }

/// A container child before `bind_ials` attaches standalone attribute lines to neighbouring blocks.
enum Item { Block(Draft), AttrLine { start: usize, end: usize, attrs: Attr, text: String } }

enum DraftTableEntry { Row(DraftTableRow), Token(usize, TemplateToken) }

enum DraftBlock {
    /// `own_line` is false for the text after a list marker or footnote label, where an image is inline.
    Paragraph { text: Prose, own_line: bool },
    Heading { level: u8, text: Prose },
    BlockQuote { children: Vec<Draft> },
    List { ordered: bool, start: usize, items: Vec<DraftListItem> },
    DefinitionList { items: Vec<DraftDefinitionItem> },
    CodeBlock { fence: Option<Fence>, info: String, lang: Option<String>, text: String },
    Html { raw: String },
    ThematicBreak,
    Table { head: Vec<DraftTableRow>, rows: Vec<DraftTableEntry>, caption: Option<Prose> },
    Div { fence: Fence, children: Vec<Draft> },
    Math { tex: String },
    Raw { fence: Fence, format: String, text: String },
    TemplateToken(TemplateToken),
    Script { fence: Fence, info: String, lang: String, text: String },
    /// Even a duplicate (no label) separates neighbouring blocks until attributes have bound.
    Footnote { label: Option<String>, children: Vec<Draft> },
    HtmlContainer { tag: String, attrs: Attr, children: Vec<Draft> },
}

fn finalize_blocks(blocks: Vec<Draft>, ctx: &InlineContext<'_>, pending: &mut VecDeque<(String, Vec<Draft>)>) -> Vec<Block> {
    blocks.into_iter().filter_map(|d| finalize_block(d, ctx, pending)).collect()
}

fn finalize_block(draft: Draft, ctx: &InlineContext<'_>, pending: &mut VecDeque<(String, Vec<Draft>)>) -> Option<Block> {
    let attrs = draft.attrs.unwrap_or_default();
    Some(match draft.block {
        DraftBlock::Paragraph { text, own_line } => finalize_paragraph(attrs, text, own_line, ctx),
        DraftBlock::Heading { level, text } => Block::Heading { level, attrs, children: text.parse(ctx), number: None },
        DraftBlock::BlockQuote { children } => Block::BlockQuote { attrs, children: finalize_blocks(children, ctx, pending) },
        DraftBlock::List { ordered, start, items } => Block::List { attrs, ordered, start, items: items.into_iter()
                .map(|item| ListItem { attrs: item.attrs, checked: item.checked, blocks: finalize_blocks(item.blocks, ctx, pending) }).collect() },
        DraftBlock::DefinitionList { items } => Block::DefinitionList { attrs, items: items.into_iter().map(|item| DefinitionItem {
                    terms: item.terms.into_iter().map(|(text, attrs)| DefinitionTerm { attrs, inlines: text.parse(ctx) }).collect(),
                    definitions: item.definitions.into_iter().map(|def| Block::prose(def.parse(ctx))).collect() }).collect() },
        DraftBlock::CodeBlock { lang, text, .. } => Block::CodeBlock { attrs, lang, text },
        DraftBlock::Raw { format, text, .. } => Block::Raw { format, text },
        DraftBlock::Script { lang, text, .. } => Block::Script { lang, text },
        DraftBlock::TemplateToken(token) => Block::Operation(token.into()),
        DraftBlock::Html { raw } => Block::Html { raw },
        DraftBlock::ThematicBreak => Block::ThematicBreak { attrs },
        DraftBlock::Table { head, rows, caption } => {
            let caption = caption.map(|text| text.parse(ctx)).unwrap_or_default();
            let entries = rows.into_iter().map(|entry| match entry {
                DraftTableEntry::Row(row) => TableEntry::Row(finalize_table_row(row, ctx)),
                DraftTableEntry::Token(_, token) => TableEntry::Operation(token.into()),
            }).collect();
            Block::Table { attrs, head: head.into_iter().map(|row| TableEntry::Row(finalize_table_row(row, ctx))).collect(), rows: entries, foot: Vec::new(),
                caption, number: None }
        }
        DraftBlock::Div { children, .. } => finalize_div(attrs, finalize_blocks(children, ctx, pending)),
        DraftBlock::Math { tex } => Block::Math { attrs, tex, number: None },
        DraftBlock::HtmlContainer { tag, attrs, children } => {
            let children = finalize_blocks(children, ctx, pending);
            match tag.as_str() {
                "div" => Block::Div { attrs, children }, "blockquote" => Block::BlockQuote { attrs, children }, _ => Block::Element { tag, attrs, children }
            }
        }
        DraftBlock::Footnote { label, children } => { if let Some(label) = label { pending.push_back((label, children)); } return None; }
    })
}

fn finalize_div(mut attrs: Attr, mut children: Vec<Block>) -> Block {
    if let Some(mut panel) = Panel::from_attrs(&attrs) {
        let mut iter = children.into_iter().peekable();
        if let Some(Block::Heading { attrs, children, .. }) = iter.next_if(|b| matches!(b, Block::Heading { .. })) {
            panel.title = Some(crate::ast::PanelTitle { attrs, children });
        }
        panel.body = iter.collect();
        return Block::Panel(panel);
    }
    if attrs.has_class("bibliography") { return crate::ast::bibliography_block(attrs, children); }
    if attrs.has_class("list-table") && let Some(rows) = list_table_rows(&mut children) {
        attrs.classes.retain(|c| c != "list-table");
        return Block::Table { attrs, head: Vec::new(), rows, foot: Vec::new(), caption: Vec::new(), number: None };
    }
    Block::Div { attrs, children }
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

fn finalize_paragraph(mut attrs: Attr, text: Prose, own_line: bool, ctx: &InlineContext<'_>) -> Block {
    let (mut children, draft) = crate::inline::paragraph_inlines(&text.text, ctx, text.fields);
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
            .map(|cell| TableCellData { attrs: cell.attrs, header: cell.header, align: cell.align, content: Block::prose(cell.content.parse(ctx)) }).collect() }
}

/// Siblings share a template scope. Only span callers need the block metadata.
fn draft_spans(blocks: Vec<Draft>, depth: usize, mut want_title: bool, trace: &mut Trace) {
    let group = trace.next_group();
    for Draft { start, end, attrs, mut block } in blocks {
        let title = !matches!(block, DraftBlock::Footnote { .. }) && mem::take(&mut want_title);
        let panel = trace.span_mode != SpanMode::None && matches!(block, DraftBlock::Div { .. }) && attrs.as_ref().is_some_and(Panel::is_panel);
        if trace.span_mode != SpanMode::TopLevel {
            match &mut block {
                DraftBlock::BlockQuote { children }
                | DraftBlock::Div { children, .. }
                | DraftBlock::Footnote { children, .. }
                | DraftBlock::HtmlContainer { children, .. } => draft_spans(mem::take(children), depth + 1, panel, trace),
                DraftBlock::List { items, .. } => { for item in mem::take(items) { draft_spans(item.blocks, depth + 1, false, trace); } }
                DraftBlock::Table { rows, .. } if trace.level == TraceLevel::Full => {
                    let group = trace.next_group();
                    for row in mem::take(rows) {
                        if let DraftTableEntry::Token(line, token) = row {
                            trace.standalone.push(Standalone { line, group, depth: depth + 1, form: "row", token });
                        }
                    }
                }
                _ => {}
            }
        }
        if trace.level == TraceLevel::Full && let DraftBlock::TemplateToken(token) = block {
            trace.standalone.push(Standalone { line: start, group, depth, form: "block", token });
        } else if trace.span_mode != SpanMode::None { trace.spans.push(BlockSpan { start, end, depth, attrs, data: block.span_data(title, panel) }); }
    }
}

impl DraftBlock {
    fn span_data(self, title: bool, panel: bool) -> BlockData {
        match self {
            Self::Paragraph { .. } => BlockData::Paragraph, Self::Heading { level, text } if title => BlockData::PanelTitle { level, text: text.text },
            Self::Heading { level, text } => BlockData::Heading { level, text: text.text }, Self::BlockQuote { .. } => BlockData::BlockQuote,
            Self::List { .. } => BlockData::List, Self::DefinitionList { .. } => BlockData::DefinitionList,
            Self::CodeBlock { fence, info, lang, text } => BlockData::Code { fence, info, lang, text },
            Self::Script { fence, info, lang, text } => BlockData::Code { fence: Some(fence), info, lang: Some(lang), text },
            Self::Html { .. } => BlockData::Html, Self::ThematicBreak => BlockData::ThematicBreak,
            Self::Table { caption, .. } => BlockData::Table { caption: caption.map(|p| p.text) },
            Self::Div { fence, .. } if panel => BlockData::Panel { fence }, Self::Div { fence, .. } => BlockData::Div { fence },
            Self::Math { tex } => BlockData::Math { tex }, Self::Raw { fence, format, text } => BlockData::Raw { fence, format, text },
            Self::TemplateToken(token) => BlockData::Template(token), Self::Footnote { .. } => BlockData::Footnote,
            Self::HtmlContainer { .. } => BlockData::HtmlContainer
        }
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
    matches!(&blocks[..], [Draft { block: DraftBlock::Paragraph { text: read, .. }, .. }] if lines(&read.text) == lines(text))
}

/// Bind each attribute line to the block it touches, above it first and then below, and join neighbouring definition lists. A line that touches neither stays a paragraph.
fn bind_ials(items: Vec<Item>, trace: &mut Trace) -> Vec<Draft> {
    let mut blocks: Vec<Draft> = Vec::with_capacity(items.len());
    let mut items = items.into_iter().peekable();
    while let Some(item) = items.next() {
        let Item::AttrLine { start, mut end, mut attrs, mut text } = item else { if let Item::Block(draft) = item { blocks.push(draft); } continue; };
        while let Some(Item::AttrLine { attrs: more, text: line, end: next_end, .. }) =
            items.next_if(|next| matches!(next, Item::AttrLine { start: s, .. } if *s == end)) {
                attrs.merge(&more);
                text.push('\n');
                text.push_str(&line);
                end = next_end;
            }
        let target = if let Some(prev) = blocks.last_mut() && prev.end == start && prev.attrs.is_some() {
            Some(prev)
        } else if let Some(Item::Block(next)) = items.peek_mut() && next.start == end && next.attrs.is_some() { Some(next) }
        else { None };
        if let Some(target) = target {
            target.attrs.as_mut().unwrap().merge(&attrs);
            target.start = target.start.min(start);
            target.end = target.end.max(end);
            for line in start..end { trace.line_syntax(line, SyntaxScope::Attr); }
        } else {
            if trace.level == TraceLevel::Full {
                for (line, literal) in (start..end).zip(text.lines()) {
                    let col = trace.content_starts[line];
                    trace.regions.push(Region::Inline { line, start: col, end: col + literal.len() });
                }
            }
            blocks.push(Draft { start, end, attrs: Some(Attr::default()),
                block: DraftBlock::Paragraph { text: Prose { text, ..Default::default() }, own_line: true } });
        }
    }
    let mut out: Vec<Draft> = Vec::with_capacity(blocks.len());
    for mut draft in blocks {
        if let DraftBlock::DefinitionList { items } = &mut draft.block
            && let Some(Draft { end, attrs, block: DraftBlock::DefinitionList { items: last }, .. }) = out.last_mut() && *attrs == draft.attrs {
                last.append(items);
                *end = draft.end;
                continue;
            }
        out.push(draft);
    }
    out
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

enum OpenContainer {
    Root, BlockQuote, List { ordered: bool, start: usize, kind: char, items: Vec<DraftListItem> },
    ListItem { attrs: Attr, checked: Option<bool>, content_indent: usize }, Footnote { label: Option<String> }, Div { attrs: Attr, fence_len: usize },
    HtmlContainer { tag: String, attrs: Attr }
}

impl OpenContainer {
    fn strip(&self) -> Option<Strip> {
        match self {
            Self::BlockQuote => Some(Strip::Quote), Self::ListItem { content_indent, .. } => Some(Strip::Indent(*content_indent)),
            Self::Footnote { .. } => Some(Strip::Indent(4)), _ => None
        }
    }
}

struct Frame { kind: OpenContainer, start_line: usize, numbering: Numbering, children: Vec<Item> }

impl Frame {
    fn new(kind: OpenContainer, start_line: usize) -> Self { Self { kind, start_line, numbering: Numbering::new(), children: Vec::new() } }
}

struct OpenLeaf { start_line: usize, kind: Leaf }

enum Leaf {
    Paragraph { lines: Vec<String>, own_line: bool }, Table { grid: PipeGrid, attrs: Attr, caption: Option<Prose> },
    DefinitionList { item: DraftDefinitionItem }, IndentedCode { text: String },
    FencedCode { ch: char, len: usize, fence_indent: usize, info: String, text: String }, Math { close: &'static str, tex: String },
    HtmlBlock { end: HtmlBlockEnd, raw: String }
}

impl<'a> Parser<'a> {
    fn new(source: &'a Source<'a>, options: &'a Options, level: TraceLevel, spans: SpanMode) -> Self {
        let i = source.starts.partition_point(|&start| start < source.frontmatter.len());
        Self { lines: &source.lines, i, options, link_defs: HashMap::new(), footnote_defs: HashSet::new(), trace: Trace::new(level, spans, source.lines.len()),
            stack: vec![Frame::new(OpenContainer::Root, 0)], open_leaf: None }
    }

    fn parse_blocks(&mut self) -> Vec<Draft> {
        let mut nonblank = 0;
        while self.i < self.lines.len() {
            if self.stack.len() == 1 && self.open_leaf.is_none() {
                if is_sep_line(self.line()) { self.i += 1; continue; }
                if let Some((label, lr, next)) = parse_link_ref_at(self.lines, self.i, self.options.max_link_paren_depth) {
                    self.add_link_def(label, lr);
                    self.trace.link_ref(self.i, next);
                    self.i = next;
                    continue;
                }
            }
            if nonblank <= self.i { nonblank = self.i + 1; }
            while nonblank < self.lines.len() && self.lines[nonblank].trim().is_empty() { nonblank += 1; }
            if self.feed_line(self.line(), self.lines.get(nonblank).copied()) { self.i += 1; }
        }
        self.trace_unclosed();
        self.close_to(1, self.lines.len());
        let root = self.stack.pop().unwrap();
        bind_ials(root.children, &mut self.trace)
    }

    fn in_discarded_footnote(&self) -> bool { self.stack.iter().any(|f| matches!(f.kind, OpenContainer::Footnote { label: None })) }

    fn add_link_def(&mut self, label: String, link_ref: LinkRef) {
        if !self.in_discarded_footnote() { self.link_defs.entry(normalize_label(&label)).or_insert(link_ref); }
    }
    fn line(&self) -> &'a str { self.lines[self.i] }

    /// Container stripping can expand a tab. Only the non-indented suffix is byte-identical to its source.
    fn offset(&self, line: usize, suffix: &str) -> usize { self.lines[line].len() - suffix.trim_start().len() }
    fn lead(&self, suffix: &str) -> usize { self.offset(self.i, suffix) }

    fn note_content(&mut self, content: &str) { if !self.trace.content_starts.is_empty() { self.trace.content_starts[self.i] = self.lead(content); } }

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

    fn term(&mut self, line: usize, suffix: &str) -> (Prose, Attr) {
        let (text, attrs) = self.take_attrs(line, suffix);
        let start = self.offset(line, suffix);
        (self.trace.prose(line, start, text), attrs)
    }

    fn definition(&mut self, line: &str) -> Option<Prose> {
        let text = def_marker(line)?;
        self.note_marker(line, 1, SyntaxScope::Punct);
        Some(self.trace.prose(self.i, self.lead(&text), text))
    }

    fn feed_line(&mut self, line: &str, next_nonblank: Option<&str>) -> bool {
        let was_open = self.stack.len() > 1 || self.open_leaf.is_some();
        let mut content = line.to_string();
        self.match_containers(&mut content);
        self.note_content(&content);
        if self.feed_open_fenced_code(&content) || self.feed_open_math(&content) { return true; }
        let html_has_closer =
            matches!(self.open_leaf, Some(OpenLeaf { kind: Leaf::HtmlBlock { end: HtmlBlockEnd::BalancedTag { .. } | HtmlBlockEnd::Comment, .. }, .. }));
        if !html_has_closer && (self.feed_closing_div(&content) || self.feed_closing_html_container(&content)) { return true; }
        if self.feed_open_html_block(&content) || self.feed_open_indented_code(&content, next_nonblank) || self.feed_open_def_list(&content) { return true; }
        self.close_finished_list(&content);
        if was_open && self.stack.len() == 1 && self.open_leaf.is_none() { return false; }
        if content.trim().is_empty() { self.close_leaf(self.i); return true; }
        self.open_starters(&mut content);
        self.note_content(&content);
        if content.trim().is_empty() { self.close_leaf(self.i); return true; }
        self.append_leaf(&content);
        true
    }

    /// Close the containers that don't hold this line, and strip the syntax of those that do.
    fn match_containers(&mut self, content: &mut String) {
        let mut matched = 1;
        while let Some(frame) = self.stack.get(matched) {
            if frame.kind.strip().is_some_and(|s| !s.apply(content)) { break; }
            matched += 1;
        }
        if matched < self.stack.len() { self.close_to(matched, self.i); }
    }

    /// `line` as `self.stack[1..depth]` would leave it, if it's inside all of them.
    fn content_in(&self, depth: usize, line: &str) -> Option<String> {
        let mut content = line.to_string();
        self.stack[1..depth].iter().all(|f| f.kind.strip().is_none_or(|s| s.apply(&mut content))).then_some(content)
    }

    fn is_blank_here(&self, line: &str) -> bool {
        if self.stack.len() == 1 { return line.trim().is_empty(); }
        let mut content = line.to_string();
        for frame in &self.stack[1..] { if frame.kind.strip().is_some_and(|s| !s.apply(&mut content)) { break; } }
        content.trim().is_empty()
    }

    fn trim_blanks(&self, start: usize, end: usize) -> usize { end - (start..end).rev().take_while(|&line| self.is_blank_here(self.lines[line])).count() }

    fn current_prefix(&self) -> String {
        let mut out = String::new();
        for frame in &self.stack[1..] {
            match frame.kind.strip() { Some(Strip::Quote) => out.push_str("> "), Some(Strip::Indent(n)) => out.extend(std::iter::repeat_n(' ', n)), None => {} }
        }
        out
    }

    fn push_draft(&mut self, mut draft: Draft) {
        let children = &mut self.stack.last_mut().unwrap().children;
        if let DraftBlock::DefinitionList { items } = &mut draft.block
            && let Some(Item::Block(Draft { end, block: DraftBlock::DefinitionList { items: last }, .. })) = children.last_mut() && *end == draft.start {
                last.append(items);
                *end = draft.end;
                return;
            }
        children.push(Item::Block(draft));
    }

    fn push_fenced_code(&mut self, start: usize, close_line: Option<usize>, end: usize, info: String, text: String) {
        let fence = Fence { start, end: close_line };
        let info = info.trim().to_string();
        let (attrs, block) = if let Some((format, n)) = raw_attr(&info) && n == info.len() {
            (None, DraftBlock::Raw { fence, format: format.to_string(), text })
        } else if let Some(lang) = script_fence_lang(&info) { (None, DraftBlock::Script { fence, lang: lang.to_string(), info, text }) } else {
            let (lang, attrs) = parse_fence_info(&info);
            (Some(attrs), DraftBlock::CodeBlock { fence: Some(fence), info, lang, text })
        };
        self.push_draft(Draft { start, end, attrs, block });
    }

    fn push_html(&mut self, start: usize, end: usize, raw: String) {
        if self.trace.level == TraceLevel::Full { self.trace.regions.push(Region::Html { start, end }); }
        let raw = self.sanitize_raw(raw, start);
        self.push_draft(Draft { start, end, attrs: None, block: DraftBlock::Html { raw } });
    }

    fn close_leaf(&mut self, end: usize) {
        let Some(OpenLeaf { start_line: start, kind }) = self.open_leaf.take() else { return };
        let end = self.trim_blanks(start, end);
        let (start, attrs, block) = match kind {
            Leaf::Paragraph { lines, own_line } => {
                let Some((start, block)) = self.finish_paragraph(&lines, own_line, start) else { return };
                (start, Some(Attr::default()), block)
            }
            Leaf::Table { grid: PipeGrid { head, rows, .. }, attrs, caption } => (start, Some(attrs), DraftBlock::Table { head, rows, caption }),
            Leaf::DefinitionList { item } => (start, Some(Attr::default()), DraftBlock::DefinitionList { items: vec![item] }),
            Leaf::IndentedCode { text } => (start, Some(Attr::default()), DraftBlock::CodeBlock { fence: None, info: String::new(), lang: None, text }),
            Leaf::FencedCode { info, text, .. } => { self.push_fenced_code(start, None, end, info, text); return; }
            Leaf::Math { tex, .. } => (start, Some(Attr::default()), DraftBlock::Math { tex: tex.trim_end().into() }),
            Leaf::HtmlBlock { raw, .. } => { self.push_html(start, end, raw); return; }
        };
        self.push_draft(Draft { start, end, attrs, block });
    }

    fn close_frame(&mut self, end: usize, close_line: Option<usize>) {
        self.close_leaf(close_line.unwrap_or(end));
        let frame = self.stack.pop().unwrap();
        let start = frame.start_line;
        let end = match close_line { Some(line) => line + 1, None => self.trim_blanks(start, end) };
        let keep = !matches!(frame.kind, OpenContainer::Footnote { label: None }) || self.trace.level != TraceLevel::Warnings;
        let children = if keep { bind_ials(frame.children, &mut self.trace) } else { Vec::new() };
        let (attrs, block) = match frame.kind {
            OpenContainer::Root => unreachable!("root frame never closes via close_frame"),
            OpenContainer::ListItem { attrs, checked, .. } => {
                if let OpenContainer::List { items, .. } = &mut self.stack.last_mut().unwrap().kind {
                    items.push(DraftListItem { attrs, checked, blocks: children });
                }
                return;
            }
            OpenContainer::List { ordered, start: list_start, items, .. } => (Some(Attr::default()), DraftBlock::List { ordered, start: list_start, items }),
            OpenContainer::BlockQuote => (Some(Attr::default()), DraftBlock::BlockQuote { children }),
            OpenContainer::Footnote { label } => (None, DraftBlock::Footnote { label, children }),
            OpenContainer::Div { attrs, .. } => (Some(attrs), DraftBlock::Div { fence: Fence { start, end: close_line }, children }),
            OpenContainer::HtmlContainer { tag, attrs } => (None, DraftBlock::HtmlContainer { tag, attrs, children }),
        };
        self.push_draft(Draft { start, end, attrs, block });
    }

    fn close_to(&mut self, depth: usize, end: usize) { self.close_leaf(end); while self.stack.len() > depth { self.close_frame(end, None); } }

    fn close_finished_list(&mut self, content: &str) {
        let Some(Frame { kind: OpenContainer::List { kind, start, items, .. }, .. }) = self.stack.last() else { return };
        // Each list is one uninterrupted run. A repeated number starts a new run.
        if let Some(marker) = list_marker(content) && marker.kind == *kind && (!marker.ordered || marker.start == start + items.len())
            && self.content_in(self.stack.len() - 1, self.lines[self.i - 1]).is_none_or(|line| !line.trim().is_empty()) { return; }
        self.close_frame(self.i, None);
    }

    fn open_container(&mut self, kind: OpenContainer) {
        self.close_leaf(self.i);
        self.stack.push(Frame::new(kind, self.i));
    }

    fn open_starters(&mut self, content: &mut String) {
        while self.can_nest() && !thematic_line(content) {
            if let Some(inner) = quoted(content) {
                self.open_container(OpenContainer::BlockQuote);
                *content = inner;
                continue;
            }
            if let Some((label, first)) = footnote_start(content) {
                if matches!(self.open_leaf, Some(OpenLeaf { kind: Leaf::Paragraph { .. } | Leaf::Table { .. }, .. })) { break; }
                self.note_marker(content, "[^]:".len() + label.len(), SyntaxScope::Link);
                let kept = (!self.in_discarded_footnote() && crate::ast::define_footnote(&mut self.footnote_defs, &label, &mut self.trace.diagnostics))
                    .then_some(label);
                self.open_container(OpenContainer::Footnote { label: kept });
                *content = first;
                continue;
            }
            let Some(marker) = list_marker(content) else { break };
            if marker.start != 1 && !self.numbering().continues(marker) { break; }
            if matches!(self.open_leaf, Some(OpenLeaf { kind: Leaf::Paragraph { .. }, .. })) && !list_interrupts_paragraph(content) { break; }
            // `close_finished_list` has closed any list that this item doesn't continue.
            if !self.current_is_list() {
                self.open_container(OpenContainer::List { ordered: marker.ordered, start: marker.start, kind: marker.kind, items: Vec::new() });
            }
            self.open_list_item(marker, content);
        }
    }

    /// The numbering of the innermost container that isn't itself a list.
    fn numbering(&mut self) -> &mut Numbering { let depth = self.stack.len() - 1 - usize::from(self.current_is_list()); &mut self.stack[depth].numbering }

    /// Open an item in the list at the stack's tip, leaving `content` as the item's first line.
    fn open_list_item(&mut self, marker: Marker, content: &mut String) {
        self.numbering().item(marker);
        *content = strip_marker_content(content, marker);
        let (attrs, checked) = prepare_list_item(content);
        self.open_container(OpenContainer::ListItem { attrs, checked, content_indent: marker.content_indent });
    }

    fn append_leaf(&mut self, line: &str) {
        if self.append_table_row(line) || self.convert_paragraph_to_table(line) || self.convert_paragraph_to_definition_list(line)
            || self.append_paragraph_continuation(line) { return; }
        self.close_leaf(self.i);
        if self.open_fenced_code(line) || self.open_math(line) || self.open_fenced_div(line) || self.open_indented_code(line) || self.open_html_container(line)
            || self.open_html_block(line) || self.open_atx_heading(line) || self.open_lone_line(line) { return; }
        if thematic_line(line) {
            self.note_line(line, SyntaxScope::Punct);
            self.push_draft(Draft { start: self.i, end: self.i + 1, attrs: Some(Attr::default()), block: DraftBlock::ThematicBreak });
            return;
        }
        self.open_leaf = Some(OpenLeaf { start_line: self.i, kind: Leaf::Paragraph { lines: vec![line.into()], own_line: !self.after_marker() } });
    }

    /// Whether a list marker or footnote label comes before the content of the current line.
    fn after_marker(&self) -> bool {
        let frame = self.stack.last().unwrap();
        frame.start_line == self.i && matches!(frame.kind, OpenContainer::ListItem { .. } | OpenContainer::Footnote { .. })
    }

    fn append_paragraph_continuation(&mut self, line: &str) -> bool {
        if !matches!(self.open_leaf, Some(OpenLeaf { kind: Leaf::Paragraph { .. }, .. })) || self.interrupts_paragraph(line) { return false; }
        if let Some(OpenLeaf { kind: Leaf::Paragraph { lines, .. }, .. }) = &mut self.open_leaf { lines.push(line.into()); }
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
    fn next_line(&self) -> Option<String> { self.content_in(self.stack.len(), self.lines.get(self.i + 1)?) }

    /// Whether the current line is a definition list's term, because a definition follows it.
    fn is_term(&self) -> bool { self.next_line().is_some_and(|next| def_marker_rest(&next).is_some()) }

    /// Whether `line` is only an image. One beside a list marker or footnote label is that item's text.
    fn is_image_block(&self, line: &str) -> bool { indent(line) <= 3 && !self.after_marker() && lone_image(line, self.options) && !self.is_term() }

    /// The attribute line or template token that `line` is.
    fn lone_line(&self, line: &str) -> Option<Item> {
        if indent(line) > 3 { return None; }
        if let Some(attrs) = parse_attr_line(line) { return Some(Item::AttrLine { start: self.i, end: self.i + 1, attrs, text: line.trim().into() }); }
        let token = line_token(line, &self.options.templates)?;
        // An auto token can be inline text in a term or a paragraph with attributes.
        if token.form == TemplateForm::Auto && self.next_line().is_some_and(|next| def_marker_rest(&next).is_some() || parse_attr_line(&next).is_some()) {
            return None;
        }
        Some(Item::Block(Draft { start: self.i, end: self.i + 1, attrs: None, block: DraftBlock::TemplateToken(token) }))
    }

    fn open_lone_line(&mut self, line: &str) -> bool {
        if self.is_image_block(line) {
            if let Some((start, block)) = self.finish_paragraph(&[line.into()], true, self.i) {
                self.push_draft(Draft { start, end: self.i + 1, attrs: Some(Attr::default()), block });
            }
            return true;
        }
        let Some(item) = self.lone_line(line) else { return false };
        self.stack.last_mut().unwrap().children.push(item);
        true
    }

    fn convert_paragraph_to_table(&mut self, line: &str) -> bool {
        let Some(OpenLeaf { kind: Leaf::Paragraph { lines, .. }, .. }) = &mut self.open_leaf else { return false };
        let Some(header_line) = lines.last() else { return false };
        if !header_line.contains('|') { return false; }
        let Some((aligns, attrs)) = parse_table_separator(line) else { return false };
        let header_no = self.i - 1;
        let mut grid = PipeGrid { above: vec![None; aligns.len()], aligns, ..Default::default() };
        if !grid.push_row(&mut self.trace, header_no, header_line) { return false; }
        lines.pop();
        self.note_line(line, SyntaxScope::Punct);
        self.close_leaf(header_no);
        self.open_leaf = Some(OpenLeaf { start_line: header_no, kind: Leaf::Table { attrs, caption: None, grid } });
        true
    }

    fn append_table_row(&mut self, line: &str) -> bool {
        let Some(OpenLeaf { kind: Leaf::Table { caption, grid, .. }, .. }) = &mut self.open_leaf else { return false };
        if caption.is_none() && let Some(text) = table_caption_line(line) {
            self.note_marker(line, 1, SyntaxScope::Punct);
            let (text, own) = self.term(self.i, text);
            if let Some(OpenLeaf { kind: Leaf::Table { attrs, caption, .. }, .. }) = &mut self.open_leaf {
                attrs.merge(&own);
                *caption = Some(text);
            }
            return true;
        }
        if let Some(token) = line_token(line, &self.options.templates).filter(|t| t.kind.is_marker()) {
            match token.kind { TokenKind::Close if grid.sections == 0 => return false, TokenKind::Close => grid.sections -= 1, _ => grid.sections += 1 }
            grid.above.fill(None);
            grid.rows.push(DraftTableEntry::Token(self.i, token));
            return true;
        }
        if line.trim().is_empty() || !line.contains('|') && self.starts_block(line) || parse_attr_line(line).is_some() { return false; }
        let Some(OpenLeaf { kind: Leaf::Table { grid, .. }, .. }) = &mut self.open_leaf else { return false };
        grid.push_row(&mut self.trace, self.i, line)
    }

    fn feed_open_def_list(&mut self, line: &str) -> bool {
        if !matches!(self.open_leaf, Some(OpenLeaf { kind: Leaf::DefinitionList { .. }, .. })) { return false; }
        let Some(definition) = self.definition(line) else { self.close_leaf(self.i); return false; };
        if let Some(OpenLeaf { kind: Leaf::DefinitionList { item }, .. }) = &mut self.open_leaf { item.definitions.push(definition); }
        true
    }

    // Dialect: definition lists are a leaf block. Glued term lines (the open
    // paragraph) plus glued single-line `: definition` lines; no block
    // continuations. A blank line ends the run.
    fn convert_paragraph_to_definition_list(&mut self, line: &str) -> bool {
        if !matches!(self.open_leaf, Some(OpenLeaf { kind: Leaf::Paragraph { .. }, .. })) { return false; }
        let Some(definition) = self.definition(line) else { return false };
        let Some(OpenLeaf { start_line, kind: Leaf::Paragraph { lines, .. } }) = self.open_leaf.take() else { unreachable!() };
        let terms = lines.iter().enumerate().map(|(i, line)| self.term(start_line + i, line)).collect();
        self.open_leaf = Some(OpenLeaf { start_line, kind: Leaf::DefinitionList { item: DraftDefinitionItem { terms, definitions: vec![definition] } } });
        true
    }

    fn open_fenced_div(&mut self, line: &str) -> bool {
        if !self.can_nest() { return false; }
        let Some((fence_len, attrs)) = fenced_div_start(line) else { return false };
        let info = &line.trim_start()[fence_len..];
        self.note_marker(line, fence_len, SyntaxScope::Punct);
        let info_start = self.lead(line) + fence_len + info.len() - info.trim_start().len();
        self.note_syntax(info_start, info_start + info.trim().len(), SyntaxScope::Attr);
        self.open_container(OpenContainer::Div { attrs, fence_len });
        true
    }

    /// A `:::` line closes its fenced div even when a list or other container is still open inside it (innermost matching div wins).
    fn feed_closing_div(&mut self, line: &str) -> bool {
        let Some(len) = fenced_div_close(line) else { return false };
        let Some(depth) = self.stack.iter().rposition(|f| matches!(f.kind, OpenContainer::Div { fence_len, .. } if fence_len == len)) else { return false };
        self.note_line(line, SyntaxScope::Punct);
        self.close_to(depth + 1, self.i);
        self.close_frame(self.i + 1, Some(self.i));
        true
    }

    fn open_html_container(&mut self, line: &str) -> bool {
        if !self.can_nest() { return false; }
        let tag = line.trim();
        let Some(mut open) = container_tag(tag) else { return false };
        if open.end != tag.len() || open.tag == "table" || open.attrs.take_pair("markdown").as_deref() != Some("1") { return false; }
        self.note_line(line, SyntaxScope::Punct);
        self.open_container(OpenContainer::HtmlContainer { tag: open.tag, attrs: open.attrs });
        true
    }

    fn feed_closing_html_container(&mut self, line: &str) -> bool {
        let tag = line.trim();
        let Some((name, end)) = parse_close_tag(tag) else { return false };
        if end != tag.len() { return false; }
        let Some(depth) = self.stack.iter().rposition(|f| matches!(f.kind, OpenContainer::HtmlContainer { .. })) else { return false };
        if !matches!(&self.stack[depth].kind, OpenContainer::HtmlContainer { tag, .. } if *tag == name) { return false; }
        self.note_line(line, SyntaxScope::Punct);
        self.close_to(depth + 1, self.i);
        self.close_frame(self.i + 1, Some(self.i));
        true
    }

    /// Warn for constructs whose explicit closer never arrived: the containers still on the stack when input ran out, plus the leaf still open under the stack tip. A leaf terminated earlier by a container close is legal CommonMark and not reported.
    fn trace_unclosed(&mut self) {
        for frame in self.stack.iter().skip(1) {
            match &frame.kind {
                OpenContainer::Footnote { label: None } => return,
                OpenContainer::Div { fence_len, .. } => self.trace.unclosed(frame.start_line, "fenced div", &":".repeat(*fence_len)),
                OpenContainer::HtmlContainer { tag, .. } => self.trace.unclosed(frame.start_line, "markdown container", &format!("</{tag}>")), _ => {}
            }
        }
        if let Some(leaf) = &self.open_leaf {
            match &leaf.kind {
                Leaf::FencedCode { ch, len, .. } => self.trace.unclosed(leaf.start_line, "fenced code block", &ch.to_string().repeat(*len)),
                Leaf::Math { close, .. } => self.trace.unclosed(leaf.start_line, "math block", close),
                Leaf::HtmlBlock { end: HtmlBlockEnd::Comment, .. } => self.trace.unclosed(leaf.start_line, "raw HTML block", "-->"),
                Leaf::HtmlBlock { end: HtmlBlockEnd::BalancedTag { tag, .. }, .. } => {
                    self.trace.unclosed(leaf.start_line, "raw HTML block", &format!("</{tag}>"));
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
        let text = self.trace.prose(self.i, self.lead(&t[n..]), text);
        self.note_marker(line, n, SyntaxScope::Punct);
        self.numbering().heading(n as u8);
        self.push_draft(Draft { start: self.i, end: self.i + 1, attrs: Some(attrs), block: DraftBlock::Heading { level: n as u8, text } });
        true
    }

    fn open_indented_code(&mut self, line: &str) -> bool {
        if indent(line) < 4 { return false; }
        self.open_leaf = Some(OpenLeaf { start_line: self.i, kind: Leaf::IndentedCode { text: indented_code_line(line) } });
        true
    }

    fn feed_open_indented_code(&mut self, line: &str, next_nonblank: Option<&str>) -> bool {
        if !matches!(self.open_leaf, Some(OpenLeaf { kind: Leaf::IndentedCode { .. }, .. })) { return false; }
        // Blank lines belong to the code only when more of it follows.
        let next = if line.trim().is_empty() { next_nonblank.and_then(|next| self.content_in(self.stack.len(), next)) } else { Some(line.into()) };
        if next.is_none_or(|next| indent(&next) < 4) { self.close_leaf(self.i); return false; }
        if let Some(OpenLeaf { kind: Leaf::IndentedCode { text }, .. }) = &mut self.open_leaf { text.push_str(&indented_code_line(line)); }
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
        let raw = format!("{line}\n");
        if closed { self.push_html(self.i, self.i + 1, raw); }
        else { self.open_leaf = Some(OpenLeaf { start_line: self.i, kind: Leaf::HtmlBlock { end, raw } }); }
        true
    }

    fn feed_open_html_block(&mut self, line: &str) -> bool {
        let Some(OpenLeaf { kind: Leaf::HtmlBlock { end, raw }, .. }) = &mut self.open_leaf else { return false };
        let ends_before = matches!(end, HtmlBlockEnd::BlankLine) && line.trim().is_empty();
        let closes = match end {
            HtmlBlockEnd::BlankLine => ends_before, HtmlBlockEnd::Comment => line.contains("-->") || line.contains("--!>"),
            HtmlBlockEnd::BalancedTag { tag, depth } => { update_html_tag_depth(line, tag, depth); *depth == 0 }
        };
        if !ends_before {
            raw.push_str(line);
            raw.push('\n');
        }
        if closes { self.close_leaf(if ends_before { self.i } else { self.i + 1 }); }
        !ends_before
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
        self.open_leaf = Some(OpenLeaf { start_line: self.i, kind: Leaf::FencedCode { ch, len, fence_indent, info: info.to_string(), text: String::new() } });
        true
    }

    fn feed_open_fenced_code(&mut self, line: &str) -> bool {
        let Some(OpenLeaf { kind: Leaf::FencedCode { ch, len, fence_indent, text, .. }, .. }) = &mut self.open_leaf else { return false };
        if fence_close(line, *ch, *len) {
            let Some(OpenLeaf { start_line, kind: Leaf::FencedCode { info, text, .. } }) = self.open_leaf.take() else { unreachable!() };
            self.note_line(line, SyntaxScope::Punct);
            self.push_fenced_code(start_line, Some(self.i), self.i + 1, info, text);
        } else {
            text.push_str(&strip_indent(line, *fence_indent));
            text.push('\n');
        }
        true
    }

    /// The formula that `line` opens: `Ok((tex, attrs))` when closed on the same line, `Err(close)` when multi-line. A closed formula beside a list marker or footnote label stays inline text.
    fn math_start(&self, line: &str) -> Option<Result<(String, Attr), &'static str>> {
        if !matches!(self.options.math, MathMode::Brackets | MathMode::Dollars) || indent(line) > 3 { return None; }
        let (close, rest) = [("\\[", "\\]"), ("$$", "$$")].into_iter().find_map(|(open, close)| Some((close, line.trim().strip_prefix(open)?)))?;
        if rest.is_empty() { return Some(Err(close)); }
        math_end(rest, close).filter(|_| !self.after_marker()).map(Ok)
    }

    fn open_math(&mut self, line: &str) -> bool {
        let Some(math) = self.math_start(line) else { return false };
        self.take_attrs(self.i, line);
        match math {
            Ok((tex, attrs)) => self.push_draft(Draft { start: self.i, end: self.i + 1, attrs: Some(attrs), block: DraftBlock::Math { tex } }),
            Err(close) => self.open_leaf = Some(OpenLeaf { start_line: self.i, kind: Leaf::Math { close, tex: String::new() } }),
        }
        true
    }

    fn feed_open_math(&mut self, line: &str) -> bool {
        let Some(OpenLeaf { kind: Leaf::Math { close, tex }, .. }) = &mut self.open_leaf else { return false };
        if let Some((text, attrs)) = math_end(line, close) && text.is_empty() {
            let Some(OpenLeaf { start_line, kind: Leaf::Math { tex, .. } }) = self.open_leaf.take() else { unreachable!() };
            self.take_attrs(self.i, line);
            self.push_draft(Draft { start: start_line, end: self.i + 1, attrs: Some(attrs), block: DraftBlock::Math { tex: tex.trim_end().into() } });
        } else {
            tex.push_str(line);
            tex.push('\n');
        }
        true
    }

    fn current_is_list(&self) -> bool { self.stack.last().is_some_and(|f| matches!(f.kind, OpenContainer::List { .. })) }

    fn can_nest(&self) -> bool { self.stack.len() <= self.options.max_block_depth }

    /// Sanitize one raw HTML chunk when building a semantic document (`Warnings` level); trace-only parses never consume the sanitized HTML or warnings.
    fn sanitize_raw(&mut self, raw: String, start_line: usize) -> String {
        if self.trace.level != TraceLevel::Warnings || self.in_discarded_footnote() { return raw; }
        let (raw, unclosed) = sanitize_raw_html(&raw, &self.options.templates);
        if let Some(line) = unclosed { self.trace.unclosed(start_line + line, "comment", "-->"); }
        raw
    }

    fn finish_paragraph(&mut self, lines: &[String], own_line: bool, start_line: usize) -> Option<(usize, DraftBlock)> {
        let mut i = 0;
        while let Some((label, link_ref, next)) = parse_link_ref_at(lines, i, self.options.max_link_paren_depth) {
            self.add_link_def(label, link_ref);
            for n in i..next { self.trace.line_syntax(start_line + n, SyntaxScope::Link); }
            i = next;
        }
        if i >= lines.len() { return None; }
        let mut prose = Prose::default();
        for (j, line) in lines[i..].iter().enumerate() {
            if j > 0 { prose.text.push('\n'); }
            let line = line.trim_start();
            let n = start_line + i + j;
            let start = self.offset(n, line);
            self.trace.fields_at(n, start, line.len(), prose.text.len(), &mut prose.fields);
            prose.text.push_str(line);
        }
        prose.text.truncate(prose.text.trim_end().len());
        if self.trace.level == TraceLevel::Full {
            let prefix = self.current_prefix();
            self.trace.regions.push(Region::Paragraph { start: start_line + i, end: start_line + lines.len(), prefix });
        }
        Some((start_line + i, DraftBlock::Paragraph { text: prose, own_line }))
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
    let (url, used) = parse_link_destination(&rest, max_parens)?;
    let raw_tail = &rest[used..];
    if !raw_tail.is_empty() && !raw_tail.starts_with(char::is_whitespace) { return None; }
    let url = decode_escaped(&rest[url]);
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
            if ch == close { return Some((decode_escaped(&title), rest[i + ch.len_utf8()..].to_string(), next)); }
            title.push(ch);
            if ch == '\\' && let Some((_, esc)) = chars.next_if(|(_, c)| c.is_ascii_punctuation()) { title.push(esc); }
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
    let (mut i, mut tmpl) = (0, TemplateScan::new(raw, templates));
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
        } else if let Some((token, end)) = tmpl.token_at(i) {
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
