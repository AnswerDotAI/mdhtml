use crate::ast::{Attr, Inline, Reference};
use crate::attrs::{normalize_label, parse_braced_attr, parse_span_ial, raw_attr, scan_link_label, valid_link_label};
use crate::block::{OpenTag, comment_end, is_void_html_tag, parse_close_tag, parse_open_tag};
use crate::entity::{decode_entities as decode_html_entities, unescape_backslash_punctuation};
use crate::scan::{FailedScan, bounded_prefix, find_unescaped};
use crate::template::{TemplateToken, token_at};
use crate::{Block, Footnote, MathMode, Options};
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::mem;
use std::ops::Range;

const ESCAPED_AMP: char = '\u{E000}';

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkRef { pub url: String, pub title: Option<String>, pub attrs: Attr }

pub struct InlineContext<'a> {
    pub options: &'a Options, pub link_defs: &'a HashMap<String, LinkRef>, pub footnote_defs: &'a HashSet<String>, pub notes: RefCell<Vec<Footnote>>,
    /// Where the scan reports each construct, if anyone wants them.
    trace: Option<&'a RefCell<Trace>>,
}

impl<'a> InlineContext<'a> {
    pub(crate) fn new(options: &'a Options, link_defs: &'a HashMap<String, LinkRef>, footnote_defs: &'a HashSet<String>) -> Self {
        Self { options, link_defs, footnote_defs, notes: RefCell::default(), trace: None }
    }

    pub(crate) fn scratch(&self) -> Self { Self::new(self.options, self.link_defs, self.footnote_defs) }
}

/// One inline node: a construct, or a run of plain text. Ranges are byte offsets into the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineNode {
    /// The whole node, delimiters included.
    pub range: Range<usize>,
    /// What lies between the delimiters, where child nodes can be. `None` for a leaf.
    pub content: Option<Range<usize>>,
    /// How many constructs enclose the node.
    pub depth: usize, pub data: InlineData,
}

impl InlineNode {
    /// What follows a link's or image's label: `(url)`, `[id]`, or nothing.
    pub(crate) fn target(&self) -> Range<usize> { self.content.as_ref().map_or(self.range.end, |content| content.end + 1)..self.range.end }
}

/// An inline node's kind, with the fields that only it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineData {
    Text,
    Emph,
    Strong,
    Strike,
    Highlight,
    Superscript,
    Subscript,
    /// `url_range` is the destination's source range. A reference link has none: its URL comes from its definition.
    Link { url: String, title: Option<String>, url_range: Option<Range<usize>> },
    /// `url_range` is as for `Link`.
    Image { alt: String, url: String, title: Option<String>, url_range: Option<Range<usize>> },
    /// A bracketed span with attributes, `[text]{.c}`, braces included.
    Span,
    /// An inline footnote, `^[...]`.
    Footnote,
    Code { text: String },
    Math { delimiter: &'static str, tex: String },
    /// A code span with a raw-format attribute, `` `x`{=html} ``.
    Raw { format: String, text: String },
    /// An inline HTML tag.
    Html,
    Comment,
    Autolink { url: String },
    Xref { refs: Vec<Reference>, tokens: Option<String> },
    FootnoteRef { label: String },
    Attrs { id: Option<String> },
    Template(TemplateToken),
}

impl InlineData {
    /// The kind's name, as Python's `inlines` reports it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text => "text", Self::Emph => "emph", Self::Strong => "strong", Self::Strike => "strike", Self::Highlight => "highlight",
            Self::Superscript => "superscript", Self::Subscript => "subscript", Self::Link { .. } => "link", Self::Image { .. } => "image",
            Self::Span => "span", Self::Footnote => "footnote", Self::Code { .. } => "code", Self::Math { .. } => "math_inline",
            Self::Raw { .. } => "raw_inline", Self::Html => "html_inline", Self::Comment => "comment", Self::Autolink { .. } => "autolink",
            Self::Xref { .. } => "xref", Self::FootnoteRef { .. } => "footnote_ref", Self::Attrs { .. } => "attrs", Self::Template(_) => "template_token"
        }
    }

    /// What `item` is, for the kinds whose fields it holds in full. The only links it gets are autolinks.
    fn of(item: &Inline) -> Self {
        match item {
            Inline::Emph { .. } => Self::Emph, Inline::Strong { .. } => Self::Strong, Inline::Strike { .. } => Self::Strike,
            Inline::Highlight { .. } => Self::Highlight, Inline::Superscript { .. } => Self::Superscript, Inline::Subscript { .. } => Self::Subscript,
            Inline::Code { text, .. } => Self::Code { text: text.clone() },
            Inline::Raw { format, text } => Self::Raw { format: format.clone(), text: text.clone() },
            Inline::Link { url, .. } => Self::Autolink { url: url.clone() }, Inline::FootnoteRef { label } => Self::FootnoteRef { label: label.clone() },
            Inline::Html(tag) if tag.starts_with("<!--") => Self::Comment, Inline::Html(_) => Self::Html, _ => unreachable!()
        }
    }
}

struct Trace { text: Vec<bool>, nodes: Vec<(InlineNode, usize)>, wrapping: bool }

fn scan(src: &str, ctx: &InlineContext<'_>, wrapping: bool) -> Trace {
    let trace = RefCell::new(Trace { text: vec![true; src.len()], nodes: Vec::new(), wrapping });
    parse_inner(src, &InlineContext { trace: Some(&trace), ..ctx.scratch() });
    trace.into_inner()
}

pub(crate) fn wrap_points(src: &str, ctx: &InlineContext<'_>) -> Vec<bool> { scan(src, ctx, true).text }

/// Nodes in source order with the source parent start for template tokens (zero for the unit itself).
pub(crate) fn inline_nodes(src: &str, ctx: &InlineContext<'_>) -> impl Iterator<Item = (InlineNode, usize)> {
    let Trace { mut nodes, text: is_text, .. } = scan(src, ctx, false);
    let mut end = 0;
    for run in is_text.chunk_by(|a, b| a == b) {
        let start = end;
        end += run.len();
        if run[0] { nodes.push((InlineNode { range: start..end, content: None, depth: 0, data: InlineData::Text }, 0)); }
    }
    nodes.sort_by_key(|(node, _)| (node.range.start, Reverse(node.range.end)));
    let mut open: Vec<(usize, Option<usize>)> = Vec::new();
    nodes.into_iter().filter_map(move |(mut node, tag_start)| {
        while open.last().is_some_and(|&(end, _)| end <= node.range.start) { open.pop(); }
        let parent = open.last().map_or(Some(0), |&(_, content)| content)?;
        node.depth = open.len();
        open.push((node.range.end, node.content.as_ref().map(|inner| inner.start)));
        Some((node, parent.max(tag_start)))
    })
}

fn inline_url(src: &str, after: usize, max_parens: usize) -> Option<(Range<usize>, String, Option<String>, usize)> {
    if src.as_bytes().get(after) != Some(&b'(') { return None; }
    let mut i = after + 1 + skip_link_space(&src[after + 1..]);
    if src.as_bytes().get(i) == Some(&b')') { return Some((i..i, String::new(), None, i + 1)); }
    let (raw_url, consumed) = parse_link_destination(&src[i..], max_parens)?;
    let url_start = i + (raw_url.as_ptr() as usize - src[i..].as_ptr() as usize);
    let url_range = url_start..url_start + raw_url.len();
    i += consumed;
    let space = skip_link_space(&src[i..]);
    i += space;
    let title = if src.as_bytes().get(i) == Some(&b')') { None } else {
        if space == 0 { return None; }
        let (title, rest) = parse_link_title(&src[i..])?;
        i = src.len() - rest.len();
        i += skip_link_space(&src[i..]);
        if src.as_bytes().get(i) != Some(&b')') { return None; }
        Some(decode_entities(&unescape_backslash_punctuation(title))).filter(|x| !x.is_empty())
    };
    Some((url_range, decode_entities(&unescape_backslash_punctuation(raw_url)), title, i + 1))
}

/// The definition that `label` refers to, through the `[id]` or `[]` at `after` if there is one, and that second pair's length.
fn link_reference<'a>(src: &str, label: &str, after: usize, ctx: &InlineContext<'a>) -> Option<(&'a LinkRef, usize)> {
    if ctx.link_defs.is_empty() { return None; }
    let (id, used) = scan_link_label(&src[after..]).unwrap_or_default();
    let key = if id.is_empty() { if !valid_link_label(label) { return None; } label } else { id };
    Some((ctx.link_defs.get(&normalize_label(key))?, used))
}

pub fn parse_inlines(src: &str, ctx: &InlineContext<'_>) -> Vec<Inline> { live_inlines(parse_inner(src, ctx)) }

/// Whether an image, attributes included, is all of `src`.
pub(crate) fn lone_image(src: &str, options: &Options) -> bool {
    let src = src.trim();
    let (link_defs, footnote_defs) = Default::default();
    src.starts_with("![") && matches!(parse_inlines(src, &InlineContext::new(options, &link_defs, &footnote_defs))[..], [Inline::Image { .. }])
}

/// A paragraph's inlines, and what the alt text of an image that starts it holds.
pub(crate) fn paragraph_inlines(src: &str, ctx: &InlineContext<'_>) -> (Vec<Inline>, Option<ImageDraft>) {
    let mut nodes = parse_inner(src, ctx);
    let image = nodes.iter_mut().find(|node| node.alive).and_then(|node| node.image.take());
    (live_inlines(nodes), image)
}

fn caption_plain(items: &[Inline], notes: &[Footnote]) -> String {
    crate::render::plain_with(items, true, &|label| {
        let Some(note) = notes.iter().find(|note| note.label == label) else { return String::new(); };
        let [Block::Plain { children }] = note.blocks.as_slice() else { unreachable!() };
        caption_plain(children, notes)
    })
}

fn parse_inner(src: &str, ctx: &InlineContext<'_>) -> Vec<Node> {
    if src.is_empty() { return Vec::new(); }
    if plain_text_fast_path(src, ctx) { return vec![Node::new(Inline::Text(src.to_string()))]; }
    let mut scanner = InlineScanner { src, ctx, nodes: Vec::new(), delimiters: Vec::new(), brackets: Vec::new(), text: String::new(),
        next_note: ctx.notes.borrow().len() + 1, tags: Vec::new(), pairing: Pairing::default(), failed: FailedScan::default() };
    let mut i = 0;
    while i < src.len() { i = scanner.step(i); }
    scanner.flush_text();
    while let Some((at, open)) = scanner.tags.pop() { scanner.close_tag(at, open, src.len()); }
    while let Some(bracket) = scanner.brackets.pop() { scanner.add_notes(bracket.notes); }
    scanner.process_delimiters(0);
    scanner.nodes
}

fn plain_text_fast_path(src: &str, ctx: &InlineContext<'_>) -> bool {
    let options = ctx.options;
    let markup = src.contains(['\n', '`', '\\', '<', '*', '_', '&', '@', '~', '^']) || ["==", "](", "][", "]{"].iter().any(|s| src.contains(s))
        || match options.math {
            MathMode::Dollars => src.contains('$'), _ => false
        } || options.bare_autolinks && (src.contains("://") || src.contains("www.")) || options.templates.iter().any(|d| src.contains(&d.open));
    !markup && ctx.link_defs.is_empty()
}

fn forms_link(item: &Inline) -> bool {
    matches!(item, Inline::Link { .. } | Inline::Reference { .. } | Inline::FootnoteRef { .. }) || matches!(item, Inline::Element { tag, .. } if tag == "a")
}

#[derive(Default)]
struct Pairing { start: usize, next: usize, bottom: [[[usize; 3]; 2]; 4] }

struct InlineScanner<'a> {
    src: &'a str, ctx: &'a InlineContext<'a>, nodes: Vec<Node>, delimiters: Vec<Delimiter>, brackets: Vec<Bracket>, text: String, next_note: usize,
    tags: Vec<(usize, OpenTag)>, pairing: Pairing, failed: FailedScan
}

impl InlineScanner<'_> {
    /// Scan the construct or character at `i`, and return the offset after it.
    fn step(&mut self, i: usize) -> usize {
        let (src, ctx) = (self.src, self.ctx);
        let ch = next_char(src, i);
        let literal = self.tags.iter().any(|(_, open)| literal_body(&open.tag, &open.attrs));
        if !literal && ch != '`' && !ctx.options.templates.is_empty() && let Some((token, next)) = token_at(src, i, &ctx.options.templates, false) {
            self.flush_text();
            self.emit(i..next, None, || InlineData::Template(token.clone()));
            self.push_inline(Inline::Operation(token.into()));
            return next;
        }
        match ch {
            '<' => return self.angle(i, literal).unwrap_or_else(|| self.push_char(i, ch)),
            _ if literal => return self.push_char(i, ch),
            '`' => return self.push_code(i),
            '^' if starts(src, i, "^[") => return self.push_bracket(BracketKind::Note, i),
            '^' => { if let Some((item, next)) = script_at(src, i) { return self.push_span(i..next, Some(i + 1..next - 1), item); } }
            '[' => {
                if let Some((label, next)) = footnote_ref(src, i, ctx) && !self.in_anchor() {
                    return self.push_atom(i..next, None, Inline::FootnoteRef { label });
                }
                return self.push_bracket(BracketKind::Label, i);
            }
            '!' if starts(src, i, "![") && footnote_ref(src, i + 1, ctx).is_none() => return self.push_bracket(BracketKind::Image, i),
            ']' => { self.flush_text(); return self.resolve_bracket(i).unwrap_or_else(|| self.push_char(i, ch)); }
            '~' => {
                if let Some((item, next)) = script_at(src, i) { return self.push_span(i..next, Some(i + 1..next - 1), item); }
                let len = count_char_run(src, i, '~');
                if len == 1 { return self.push_char(i, ch); }
                return self.push_delimiter_run(i, ch, len);
            }
            '*' | '_' | '=' => {
                let len = count_char_run(src, i, ch);
                if len == 1 && ch == '=' { return self.push_char(i, ch); }
                return self.push_delimiter_run(i, ch, len);
            }
            '\\' | '$' => {
                if let Some((delimiter, tex, next)) = math_at(src, i, ctx.options.math, &mut self.failed) {
                    self.flush_text();
                    self.emit(i..next, None, || InlineData::Math { delimiter, tex: tex.into() });
                    self.push_inline(Inline::Math { attrs: Attr::default(), tex: tex.into() });
                    return self.attach_attrs(self.nodes.len() - 1, next).0;
                }
                if ch == '\\' {
                    if let Some(next) = src[i + 1..].chars().next() {
                        if next == '\n' {
                            self.flush_text();
                            self.push_inline(Inline::HardBreak);
                            return i + 2;
                        }
                        if is_escapable(next) {
                            if ctx.options.math == MathMode::On && matches!(next, '[' | ']' | '(' | ')') { self.text.push('\\'); }
                            self.text.push(if next == '&' { ESCAPED_AMP } else { next });
                            return i + 2;
                        }
                    }
                    return self.push_char(i, ch);
                }
            }
            '\n' => {
                self.text.truncate(self.text.trim_end_matches(' ').len());
                self.flush_text();
                self.push_inline(Inline::SoftBreak);
                return i + 1;
            }
            _ => {}
        }
        if ctx.options.bare_autolinks && !self.in_label() && let Some((item, next)) = bare_autolink(src, i) && !self.in_anchor() {
            return self.push_atom(i..next, None, item);
        }
        self.push_char(i, ch)
    }

    fn in_anchor(&self) -> bool { self.tags.iter().any(|(_, open)| open.tag == "a") }

    fn angle(&mut self, i: usize, literal: bool) -> Option<usize> {
        // Keep repeated opening angles without a closing '>' linear.
        let src = bounded_prefix(&self.src[i..], MAX_HTML_INLINE);
        if !literal && !self.in_anchor() && let Some((item, n)) = angle_link(src) { return Some(self.push_atom(i..i + n, None, item)); }
        if let Some(n) = comment_end(src) { return Some(self.push_atom(i..i + n, None, Inline::Html(src[..n].into()))); }
        self.flush_text();
        if let Some((tag, n)) = parse_close_tag(src) {
            let (first, open) = self.tags.pop_if(|(_, open)| open.tag == tag)?;
            self.emit(i..i + n, None, || InlineData::Html);
            self.close_tag(first, open, i);
            return Some(i + n);
        }
        let mut open = parse_open_tag(src)?;
        if open.tag == "template" {
            let (raw, n) = crate::block::inline_template(&self.src[i..], open);
            return Some(self.push_atom(i..i + n, None, Inline::Html(raw)));
        }
        open.end += i;
        let end = open.end;
        if open.self_closing || is_void_html_tag(&open.tag) { self.close_tag(self.nodes.len(), open, end); } else {
            if self.tags.len() >= self.ctx.options.max_block_depth { return None; }
            self.tags.push((self.nodes.len(), open));
        }
        self.emit(i..end, None, || InlineData::Html);
        Some(end)
    }

    fn close_tag(&mut self, first: usize, open: OpenTag, end: usize) {
        while let Some(bracket) = self.brackets.pop_if(|b| b.node >= first) { self.add_notes(bracket.notes); }
        let children = self.take_children(first, true);
        let item = html_inline(&open.tag, open.attrs, children, std::convert::identity, |c| crate::render::plain(&c));
        if let Some(trace) = self.ctx.trace && matches!(item, Inline::Code { .. } | Inline::Math { .. }) { trace.borrow_mut().text[open.end..end].fill(false); }
        self.push_inline(item);
    }

    fn take_children(&mut self, first: usize, format: bool) -> Vec<Inline> {
        if format { self.process_delimiters(first); }
        while self.delimiters.last().is_some_and(|d| d.node >= first) { self.delimiters.pop(); }
        if self.pairing.next > self.delimiters.len() { self.pairing = Pairing::default(); }
        live_inlines(self.nodes.drain(first..))
    }
    fn push_char(&mut self, i: usize, ch: char) -> usize { self.text.push(ch); i + ch.len_utf8() }

    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            let text = decode_entities(&mem::take(&mut self.text));
            self.push_inline(Inline::Text(text));
        }
    }

    fn push_inline(&mut self, item: Inline) {
        if forms_link(&item) { self.mark_link(); }
        self.nodes.push(Node::new(item));
    }

    /// Append `item`, parsed from `range`, and any attributes that follow it. Returns the offset after both.
    fn push_span(&mut self, range: Range<usize>, content: Option<Range<usize>>, item: Inline) -> usize {
        let end = self.push_atom(range, content, item);
        self.attach_attrs(self.nodes.len() - 1, end).0
    }

    /// Append `item`, parsed from `range`, leaving any attributes that follow it as text. Returns the offset after it.
    fn push_atom(&mut self, range: Range<usize>, content: Option<Range<usize>>, item: Inline) -> usize {
        let end = range.end;
        self.flush_text();
        self.emit(range, content, || InlineData::of(&item));
        self.push_inline(item);
        end
    }

    fn push_code(&mut self, i: usize) -> usize {
        let Some((text, next)) = code_span(self.src, i) else {
            let len = count_run(self.src.as_bytes(), i, b'`');
            self.text.push_str(&self.src[i..i + len]);
            return i + len;
        };
        let Some((format, n)) = raw_attr(&self.src[next..]) else { return self.push_span(i..next, None, Inline::Code { attrs: Attr::default(), text }); };
        self.push_atom(i..next + n, None, Inline::Raw { format: format.to_string(), text })
    }

    fn emit(&self, range: Range<usize>, content: Option<Range<usize>>, data: impl FnOnce() -> InlineData) {
        let Some(trace) = self.ctx.trace else { return; };
        let mut trace = trace.borrow_mut();
        let inner = content.clone().unwrap_or(range.end..range.end);
        trace.text[range.start..inner.start].fill(false);
        trace.text[inner.end..range.end].fill(false);
        if !trace.wrapping {
            let tag_start = self.tags.last().map_or(0, |(_, open)| open.end);
            trace.nodes.push((InlineNode { range, content, depth: 0, data: data() }, tag_start));
        }
    }

    fn push_delimiter_run(&mut self, start: usize, ch: char, len: usize) -> usize {
        self.flush_text();
        let before = prev_char(self.src, start);
        let after = self.src[start + len..].chars().next().unwrap_or('\0');
        let (can_open, can_close) = delimiter_run_flags(ch, before, after);
        self.delimiters.push(Delimiter { node: self.nodes.len(), pos: start, ch, len, can_open, can_close, active: true });
        self.push_inline(Inline::Text(ch.to_string().repeat(len)));
        let end = start + len;
        if can_close && after == '{' {
            // Resolve before scanning the suffix: only a matched closer can own attributes.
            let first = self.brackets.last().map_or(0, |b| b.node + 1).max(self.tags.last().map_or(0, |t| t.0));
            if let Some(node) = self.process_delimiters(first) { return self.attach_attrs(node, end).0; }
        }
        end
    }

    fn push_bracket(&mut self, kind: BracketKind, start: usize) -> usize {
        self.flush_text();
        let label_start = start + kind.marker().len();
        self.brackets.push(Bracket { node: self.nodes.len(), kind, label_start, contains_link: false, notes: Vec::new() });
        self.push_inline(Inline::Text(kind.marker().into()));
        label_start
    }

    /// Keep `notes` with the open bracket around them, which decides whether they show, or with the document when there is none.
    fn add_notes(&mut self, notes: Vec<Footnote>) {
        match self.brackets.last_mut() { Some(bracket) => bracket.notes.extend(notes), None => self.ctx.notes.borrow_mut().extend(notes) }
    }

    fn new_note_label(&mut self) -> String {
        loop {
            let label = format!("__note{}", self.next_note);
            self.next_note += 1;
            if !self.ctx.footnote_defs.contains(&label) && !self.ctx.notes.borrow().iter().any(|note| note.label == label) { return label; }
        }
    }

    /// Is the scan directly inside brackets that may yet become a link, image or span?
    fn in_label(&self) -> bool { self.brackets.last().is_some_and(|b| b.kind != BracketKind::Note) }

    fn mark_link(&mut self) {
        for b in self.brackets.iter_mut().rev() {
            if b.kind != BracketKind::Label || b.contains_link { break; }
            b.contains_link = true;
        }
    }

    /// Close the last open bracket at `close`. Returns the offset after the construct, or `None` when the brackets are only text.
    fn resolve_bracket(&mut self, close: usize) -> Option<usize> {
        let opener = self.brackets.pop_if(|b| self.tags.last().is_none_or(|(at, _)| b.node >= *at))?;
        let item = self.bracket_item(&opener, close);
        let Some((mut item, next, url_range)) = item else { self.add_notes(opener.notes); return None; };
        let reference = matches!(item, Inline::Reference { .. });
        if forms_link(&item) {
            if opener.contains_link || self.in_anchor() { self.add_notes(opener.notes); return None; }
            self.mark_link();
        }
        let children = self.take_children(opener.node + 1, !reference);
        let mut notes = opener.notes;
        match &mut item {
            Inline::Link { children: dst, .. } | Inline::Span { children: dst, .. } => *dst = children,
            Inline::Image { alt, .. } => {
                *alt = caption_plain(&children, &notes);
                self.nodes[opener.node].image = Some(ImageDraft { caption: children, notes: mem::take(&mut notes) });
            }
            Inline::FootnoteRef { label } => {
                *label = self.new_note_label();
                notes.push(Footnote { label: label.clone(), blocks: vec![Block::Plain { children }] });
            }
            // A reference's text shows as written.
            _ => notes.clear(),
        }
        self.add_notes(notes);
        // A reference's own items, before its attributes add tokens to them.
        let refs = if self.ctx.trace.is_some() && let Inline::Reference { items, .. } = &item { items.clone() } else { Vec::new() };
        self.nodes[opener.node].inline = item;
        let (end, tokens) = self.attach_attrs(opener.node, next);
        let content = (!reference).then_some(opener.label_start..close);
        // A direct link stays whole; a reference link can break in its label.
        if url_range.is_some() && let Some(trace) = self.ctx.trace {
            let mut trace = trace.borrow_mut();
            if trace.wrapping { trace.text[opener.label_start..close].fill(false); }
        }
        self.emit(opener.label_start - opener.kind.marker().len()..next, content, || match &self.nodes[opener.node].inline {
            Inline::Link { url, title, .. } => InlineData::Link { url: url.clone(), title: title.clone(), url_range },
            Inline::Image { alt, url, title, .. } => InlineData::Image { alt: alt.clone(), url: url.clone(), title: title.clone(), url_range },
            Inline::Span { .. } => InlineData::Span, Inline::FootnoteRef { .. } => InlineData::Footnote,
            _ => InlineData::Xref { refs, tokens: (!tokens.is_empty()).then(|| tokens.join(" ")) }
        });
        Some(end)
    }

    /// What the brackets from `opener` to `close` make with the source after them, not yet holding its content, and the offset after it all.
    fn bracket_item(&self, opener: &Bracket, close: usize) -> Option<(Inline, usize, Option<Range<usize>>)> {
        let (src, after) = (self.src, close + 1);
        if opener.kind == BracketKind::Note { return Some((Inline::FootnoteRef { label: String::new() }, after, None)); }
        let label = &src[opener.label_start..close];
        let image = opener.kind == BracketKind::Image;
        let target = |attrs, url, title| {
            if image { Inline::Image { attrs, alt: String::new(), url, title } } else { Inline::Link { attrs, children: Vec::new(), url, title } }
        };
        if let Some((url_range, url, title, next)) = inline_url(src, after, self.ctx.options.max_link_paren_depth) {
            return Some((target(Attr::default(), url, title), next, Some(url_range)));
        }
        if !image && !opener.contains_link && let Some(items) = ref_segs(label) {
            return Some((Inline::Reference { attrs: Attr::default(), items }, after, None));
        }
        if !image && let Some((attrs, n)) = parse_braced_attr(&src[after..]) {
            self.emit(after..after + n, None, || InlineData::Attrs { id: attrs.id.clone() });
            return Some((Inline::Span { attrs, children: Vec::new() }, after + n, None));
        }
        let (definition, used) = link_reference(src, label, after, self.ctx)?;
        Some((target(definition.attrs.clone(), definition.url.clone(), definition.title.clone()), after + used, None))
    }

    /// Merge the attribute lists at `i` into `node`. Returns the offset after them, and what each `ref` among them gives a reference.
    fn attach_attrs(&mut self, node: usize, i: usize) -> (usize, Vec<String>) {
        let item = &mut self.nodes[node].inline;
        let (mut next, mut id, mut tokens) = (i, None, Vec::new());
        while let Some((mut attr, n)) = trailing_attr(&self.src[next..]) {
            if let Inline::Reference { items, .. } = item && let Some(variant) = attr.take_pair("ref") {
                for item in items { item.tokens.extend(variant.split_whitespace().map(str::to_string)); }
                tokens.push(variant);
            }
            let Some(attrs) = item.attrs_mut() else { break };
            if attr.id.is_some() { id = attr.id.clone(); }
            attrs.merge(&attr);
            next += n;
        }
        if next > i { self.emit(i..next, None, || InlineData::Attrs { id }); }
        (next, tokens)
    }

    /// Pair up the delimiter runs from node `start` on.
    fn process_delimiters(&mut self, start: usize) -> Option<usize> {
        // cmark's openers_bottom: when no opener matches a closer, remember how far
        // the search went per (char, can_open, len % 3) so later closers of the same
        // kind never rescan below it. Keeps runs of unmatched closers linear.
        if start != self.pairing.start {
            let next = self.delimiters.partition_point(|run| run.node < start);
            self.pairing = Pairing { start, next, bottom: [[[next; 3]; 2]; 4] };
        }
        while self.pairing.next < self.delimiters.len() {
            let closer = self.pairing.next;
            self.pairing.next += 1;
            let run = &self.delimiters[closer];
            if !run.active || !run.can_close { continue; }
            let bottom = &mut self.pairing.bottom[delimiter_char_index(run.ch)][run.can_open as usize][run.len % 3];
            let Some(opener) = find_opener(&self.delimiters, closer, *bottom) else { *bottom = closer; continue; };
            let wrapped = delimiter_use_len(&self.delimiters[opener], run).and_then(|n| self.wrap(opener, closer, n));
            if wrapped.is_some() && self.delimiters[closer].len > 0 { self.pairing.next = closer; }
            else if self.pairing.next == self.delimiters.len() { return wrapped; }
        }
        None
    }

    /// Wrap what lies between two runs, using up `use_len` of each. Return the new node.
    fn wrap(&mut self, opener: usize, closer: usize, use_len: usize) -> Option<usize> {
        let first = self.delimiters[opener].node + 1;
        let between = &mut self.nodes[first..self.delimiters[closer].node];
        let target = between.iter().position(|node| node.alive).map(|at| first + at)?;
        let children = between.iter_mut().filter(|node| node.alive).map(|node| {
            node.alive = false;
            mem::replace(&mut node.inline, Inline::SoftBreak)
        }).collect();
        let attrs = Attr::default();
        let inline = match self.delimiters[closer].ch {
            '=' => Inline::Highlight { attrs, children }, '~' => Inline::Strike { attrs, children }, _ if use_len == 2 => Inline::Strong { attrs, children },
            _ => Inline::Emph { attrs, children }
        };
        self.nodes[target] = Node::new(inline);
        self.trim_run(opener, use_len);
        self.trim_run(closer, use_len);
        let (start, end) = (self.delimiters[opener].pos + self.delimiters[opener].len, self.delimiters[closer].pos);
        self.delimiters[closer].pos += use_len;
        self.emit(start..end + use_len, Some(start + use_len..end), || InlineData::of(&self.nodes[target].inline));
        for delimiter in &mut self.delimiters[opener + 1..closer] { delimiter.active = false; }
        Some(target)
    }

    fn trim_run(&mut self, idx: usize, use_len: usize) {
        let run = &mut self.delimiters[idx];
        let node = &mut self.nodes[run.node];
        run.len -= use_len;
        run.active = run.len > 0;
        node.alive = run.active;
        if let Inline::Text(text) = &mut node.inline { text.truncate(run.len); }
    }
}

pub(crate) fn trailing_attr(src: &str) -> Option<(Attr, usize)> { parse_span_ial(src).or_else(|| parse_braced_attr(src)) }

struct Node { inline: Inline, alive: bool, image: Option<ImageDraft> }

impl Node { fn new(inline: Inline) -> Self { Self { inline, alive: true, image: None } } }

pub(crate) struct ImageDraft { pub caption: Vec<Inline>, pub notes: Vec<Footnote> }

#[derive(Clone, Copy, PartialEq)]
enum BracketKind { Label, Image, Note }

impl BracketKind { fn marker(self) -> &'static str { match self { Self::Label => "[", Self::Image => "![", Self::Note => "^[" } } }

struct Bracket { node: usize, kind: BracketKind, label_start: usize, contains_link: bool, notes: Vec<Footnote> }

struct Delimiter {
    node: usize,
    pos: usize, // Start of the run's remaining delimiter bytes in `src`
    ch: char, len: usize, can_open: bool, can_close: bool, active: bool,
}

// Unicode 18.0.0 non-ASCII General Category Punctuation (P*) ranges, packed as
// `(start << 11) | (end - start)` (sorted, disjoint; max span is 46).
const UNICODE_PUNCT: [u32; 191] = [
    0x00050800, 0x00053800, 0x00055800, 0x0005b001, 0x0005d800, 0x0005f800, 0x001bf000, 0x001c3800, 0x002ad005, 0x002c4801, 0x002df000, 0x002e0000, 0x002e1800,
    0x002e3000, 0x002f9801, 0x00304801, 0x00306001, 0x0030d800, 0x0030e802, 0x00335003, 0x0036a000, 0x0038000d, 0x003fb802, 0x0041800e, 0x0042f000, 0x004b2001,
    0x004b8000, 0x004fe800, 0x0053b000, 0x00578000, 0x0063b800, 0x00642000, 0x006fa000, 0x00727800, 0x0072d001, 0x0078200e, 0x0078a000, 0x0079d003, 0x007c2800,
    0x007e8004, 0x007ec801, 0x00825005, 0x0087d800, 0x009b0008, 0x00a00000, 0x00b37000, 0x00b4d801, 0x00b75802, 0x00b9a801, 0x00bea002, 0x00bec002, 0x00c0000a,
    0x00ca2001, 0x00d0f001, 0x00d50006, 0x00d54005, 0x00da7001, 0x00dad006, 0x00dbe802, 0x00dfe003, 0x00e1d804, 0x00e3f001, 0x00e60007, 0x00e69800, 0x01008017,
    0x01018013, 0x0102280c, 0x0102980b, 0x0103e801, 0x01046801, 0x01184003, 0x01194801, 0x013b400d, 0x013e2801, 0x013f3009, 0x014c1815, 0x014ec003, 0x014fe001,
    0x0167c803, 0x0167f001, 0x016b8000, 0x0170002e, 0x0171801f, 0x0172900b, 0x01730003, 0x01800802, 0x01804009, 0x0180a00b, 0x01818000, 0x0181e800, 0x01850000,
    0x0187d800, 0x0527f001, 0x05306802, 0x05339800, 0x0533f000, 0x05379005, 0x0543a003, 0x05467001, 0x0547c002, 0x0547e000, 0x05497001, 0x054af800, 0x054e080c,
    0x054ef001, 0x0552e003, 0x0556f001, 0x05578001, 0x055f5800, 0x07e9f001, 0x07f08009, 0x07f18022, 0x07f2a00d, 0x07f31800, 0x07f34000, 0x07f35001, 0x07f80802,
    0x07f82805, 0x07f86003, 0x07f8d001, 0x07f8f801, 0x07f9d802, 0x07f9f800, 0x07fad800, 0x07fae800, 0x07faf806, 0x08080002, 0x081cf800, 0x081e8000, 0x082b7800,
    0x0842b800, 0x0848f800, 0x0849f800, 0x08528008, 0x0853f800, 0x08578006, 0x0859c806, 0x085cc803, 0x086b7000, 0x08756800, 0x08768000, 0x087aa804, 0x087c3003,
    0x08823806, 0x0885d801, 0x0885f003, 0x088a0003, 0x088ba001, 0x088e2803, 0x088e6800, 0x088ed800, 0x088ee802, 0x0891c005, 0x08954800, 0x089ea001, 0x089eb801,
    0x08a25804, 0x08a2d001, 0x08a2e800, 0x08a63000, 0x08ae0816, 0x08b20802, 0x08b3000c, 0x08b5c800, 0x08b9e002, 0x08c1d800, 0x08ca2002, 0x08cf1000, 0x08d1f807,
    0x08d4d002, 0x08d4f004, 0x08d80009, 0x08df0800, 0x08e20804, 0x08e38001, 0x08f7b801, 0x08fa180c, 0x08fff800, 0x09238004, 0x097f8801, 0x0b537001, 0x0b57a800,
    0x0b59b804, 0x0b5a2000, 0x0b6b6802, 0x0b74b803, 0x0b7f1000, 0x0de4f800, 0x0ed43804, 0x0f2ff800, 0x0f4af001,
];

// Spec "punctuation character": ASCII punctuation or Unicode general category P.
fn is_flanking_punct(ch: char) -> bool {
    if ch.is_ascii() { return ch.is_ascii_punctuation(); }
    let cp = ch as u32;
    let i = UNICODE_PUNCT.partition_point(|&e| (e >> 11) <= cp);
    if i == 0 { return false; }
    let e = UNICODE_PUNCT[i - 1];
    let start = e >> 11;
    cp - start <= (e & 0x7ff)
}

fn delimiter_run_flags(ch: char, before: char, after: char) -> (bool, bool) {
    let before_ws = before == '\0' || before.is_whitespace();
    let after_ws = after == '\0' || after.is_whitespace();
    let before_punct = is_flanking_punct(before);
    let after_punct = is_flanking_punct(after);
    let left = !after_ws && (!after_punct || before_ws || before_punct);
    let right = !before_ws && (!before_punct || after_ws || after_punct);
    match ch { '_' => (left && (!right || before_punct), right && (!left || after_punct)), _ => (left, right) }
}

/// Whether the `delimiter`s at `start` and at the end of `src` would pair, with `after` next.
pub(crate) fn delimiters_pair(src: &str, start: usize, delimiter: &str, after: char) -> bool {
    let ch = delimiter.chars().next().unwrap();
    let inner = &src[start + delimiter.len()..src.len() - delimiter.len()];
    let (outside, first) = (src[..start].trim_end_matches(ch), inner.trim_start_matches(ch));
    let last = inner.trim_end_matches(ch);
    // A run of `*` can hold one `*` and one `**`. Any other mixture reads as something else.
    let fits = |run: usize| run == 0 || ch == '*' && run + delimiter.len() == 3;
    let escaped = |text: &str| usize::from(text.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1);
    fits((start - outside.len()).saturating_sub(escaped(outside))) && fits((inner.len() - last.len()).saturating_sub(escaped(last)))
        && delimiter_run_flags(ch, outside.chars().next_back().unwrap_or('\0'), first.chars().next().unwrap_or('\0')).0
        && delimiter_run_flags(ch, last.chars().next_back().unwrap_or('\0'), after).1
}

fn delimiter_char_index(ch: char) -> usize { match ch { '*' => 0, '_' => 1, '~' => 2, _ => 3 } }

fn find_opener(delimiters: &[Delimiter], closer: usize, bottom: usize) -> Option<usize> {
    let ch = delimiters[closer].ch;
    let mut opener = closer;
    while opener > bottom {
        opener -= 1;
        let cand = &delimiters[opener];
        if !cand.active || cand.ch != ch || cand.len == 0 || !cand.can_open { continue; }
        if !matches!(ch, '~' | '=') && delimiter_mod_three_blocks(cand, &delimiters[closer]) { continue; }
        return Some(opener);
    }
    None
}

fn delimiter_mod_three_blocks(open: &Delimiter, close: &Delimiter) -> bool {
    (open.can_close || close.can_open) && (open.len + close.len).is_multiple_of(3) && !(open.len.is_multiple_of(3) && close.len.is_multiple_of(3))
}

fn delimiter_use_len(open: &Delimiter, close: &Delimiter) -> Option<usize> {
    if open.ch == '=' { (open.len == 2 && close.len == 2).then_some(2) }
    else if open.ch == '~' { (open.len == close.len && open.len <= 2).then_some(open.len) }
    else if open.len >= 2 && close.len >= 2 { Some(2) }
    else { Some(1) }
}

/// The scanner's text transform for a raw `src` slice: backslash escapes resolve (as the main loop does) and entities decode (as `flush_text` does), giving the exact form the slice takes inside a text node.
fn scan_decoded(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for ch in s.chars() {
        if esc {
            esc = false;
            if is_escapable(ch) { out.push(if ch == '&' { ESCAPED_AMP } else { ch }); } else {
                out.push('\\');
                out.push(ch);
            }
            continue;
        }
        if ch == '\\' { esc = true; } else { out.push(ch); }
    }
    if esc { out.push('\\'); }
    decode_entities(&out)
}
fn live_inlines(nodes: impl IntoIterator<Item = Node>) -> Vec<Inline> {
    coalesce(nodes.into_iter().filter(|node| node.alive).map(|node| node.inline).collect())
}

/// Cross-reference bracket group: `[@id]`, `[-@id]` (bare number), `[Prefix @id suffix]` (prefix and suffix text per item), or `[@a; @b]` groups.
///
/// The items of a bracket group as references, or None when the group is not a cross-reference.
pub fn ref_segs(label: &str) -> Option<Vec<Reference>> { label.split(';').map(ref_seg_info).collect() }

fn ref_seg_info(seg: &str) -> Option<Reference> {
    let seg = seg.trim();
    let at = seg.find('@')?;
    let before = &seg[..at];
    let (before, bare) = match before.strip_suffix('-') { Some(b) => (b, true), None => (before, false) };
    let prefix = before.trim_end();
    if !prefix.is_empty() && before.len() == prefix.len() { return None; } // prefix text needs trailing whitespace
    let rest = &seg[at + 1..];
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(rest.len());
    let (id, suffix) = rest.split_at(end);
    if !id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) { return None; }
    Some(Reference { target: id.to_string(), tokens: if bare { vec!["bare".into()] } else { Vec::new() }, prefix: prefix.to_string(), suffix: suffix.to_string()
    })
}

fn code_span(src: &str, i: usize) -> Option<(String, usize)> {
    let run = count_run(src.as_bytes(), i, b'`');
    let mut j = i + run;
    while j < src.len() {
        if next_char(src, j) == '`' {
            let close_run = count_run(src.as_bytes(), j, b'`');
            if close_run != run { j += close_run; continue; }
            let raw = &src[i + run..j];
            let mut txt = raw.replace(['\n', '\t'], " ");
            if txt.starts_with(' ') && txt.ends_with(' ') && txt.chars().any(|c| c != ' ') { txt = txt[1..txt.len() - 1].to_string(); }
            return Some((txt, j + run));
        }
        j += next_char(src, j).len_utf8();
    }
    None
}

const MAX_HTML_INLINE: usize = 1024;

fn autolink(url: String, text: String) -> Inline { Inline::Link { attrs: Attr::default(), children: vec![Inline::Text(text)], url, title: None } }

/// Where the scan of a bare URL from `i` stops: at whitespace, `<`, or a `]` whose `[` is not in the URL.
fn bare_url_scan_end(src: &str, i: usize) -> usize {
    let mut depth = 0usize;
    for (n, ch) in src[i..].char_indices() {
        match ch { '[' => depth += 1, ']' if depth == 0 => return i + n, ']' => depth -= 1, _ if ch.is_whitespace() || ch == '<' => return i + n, _ => {} }
    }
    src.len()
}

fn angle_link(src: &str) -> Option<(Inline, usize)> {
    let end = src.find('>')?;
    let inside = &src[1..end];
    let url = if is_scheme_url(inside) { inside.into() } else if is_email(inside) { format!("mailto:{inside}") } else { return None; };
    Some((autolink(url, inside.into()), end + 1))
}

fn bare_autolink(src: &str, i: usize) -> Option<(Inline, usize)> {
    if i > 0 && !is_boundary(prev_char(src, i)) { return None; }
    if let Some(scheme) = ["mailto:", "xmpp:"].into_iter().find(|s| starts_ignore_ascii_case(src, i, s)) {
        let start = i + scheme.len();
        let email = bare_email_prefix(bounded_autolink_word(src, start))?;
        let end = if scheme == "xmpp:" { trim_bare_url_end(src, i, bare_url_scan_end(src, start + email.len())) } else { start + email.len() };
        let url = if scheme == "xmpp:" { src[i..end].into() } else { format!("mailto:{email}") };
        return Some((autolink(url, src[i..end].into()), end));
    }
    if preceded_by_angle_opener(src, i) { return None; }
    if starts(src, i, "http://") || starts(src, i, "https://") || starts(src, i, "ftp://") || starts(src, i, "www.") {
        let end = trim_bare_url_end(src, i, bare_url_scan_end(src, i));
        if end == i { return None; }
        let text = &src[i..end];
        if !valid_bare_url_host(text) { return None; }
        let url = if text.starts_with("www.") { format!("http://{text}") } else { text.to_string() };
        return Some((autolink(url, text.into()), end));
    }
    let word = bounded_autolink_word(src, i);
    if word.contains('@') {
        let trimmed = bare_email_prefix(word)?;
        return Some((autolink(format!("mailto:{trimmed}"), trimmed.into()), i + trimmed.len()));
    }
    None
}

fn trim_bare_url_end(src: &str, start: usize, mut end: usize) -> usize {
    end = trim_trailing_url_punct(src, start, end);
    if let Some(entity_start) = trailing_entity_like(&src[start..end]) { end = start + entity_start; } else {
        while end > start && prev_char(src, end) == ';' { end -= 1; }
    }
    let slice = &src[start..end];
    let opens = slice.matches('(').count();
    let mut closes = slice.matches(')').count();
    while end > start && closes > opens && prev_char(src, end) == ')' {
        end -= 1;
        closes -= 1;
    }
    trim_trailing_url_punct(src, start, end)
}

fn trim_trailing_url_punct(src: &str, start: usize, mut end: usize) -> usize {
    while end > start {
        let ch = prev_char(src, end);
        if matches!(ch, '.' | ',' | ':' | '!' | '?' | '"' | '\'' | '*' | '~') { end -= ch.len_utf8(); } else { break; }
    }
    end
}

fn bounded_autolink_word(src: &str, i: usize) -> &str {
    let window = &bounded_prefix(src, i + 255)[i..];
    let limit = window.find(char::is_whitespace).unwrap_or(window.len());
    &window[..limit]
}

fn bare_email_prefix(word: &str) -> Option<&str> {
    let at = word.find('@')?;
    let local = &word[..at];
    if local.is_empty() || !local.chars().all(|ch| ch.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(ch)) { return None; }
    let domain = &word[at + 1..];
    let (mut end, mut best, mut labels) = (0, None, 0usize);
    while end < domain.len() {
        let rest = &domain[end..];
        if !rest.as_bytes()[0].is_ascii_alphanumeric() { break; }
        let len = rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')).count();
        let valid_len = rest[..len].trim_end_matches(['-', '_']).len();
        labels += 1;
        if labels >= 2 { best = Some(at + 1 + end + valid_len); }
        if valid_len < len { break; }
        end += len;
        if domain.as_bytes().get(end) == Some(&b'.') { end += 1; } else { break; }
    }
    let candidate = &word[..best?];
    (!word[candidate.len()..].starts_with(['-', '_'])).then_some(candidate)
}

fn valid_bare_url_host(text: &str) -> bool {
    let host_start = if text.starts_with("www.") { 0 } else if let Some(pos) = text.find("://") { pos + 3 } else { return true; };
    let host = text[host_start..].split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty() { return false; }
    let labels = host.split('.').collect::<Vec<_>>();
    if labels.iter().any(|label| label.is_empty()) { return false; }
    let checked = labels.iter().rev().take(2);
    !checked.clone().any(|label| label.contains('_')) && checked.clone().all(|label| !label.ends_with('-') && !label.ends_with('_'))
}

fn trailing_entity_like(s: &str) -> Option<usize> {
    let amp = s.rfind('&')?;
    let tail = &s[amp + 1..];
    (tail.ends_with(';') && tail.len() > 1 && tail[..tail.len() - 1].chars().all(|ch| ch.is_ascii_alphanumeric())).then_some(amp)
}

fn preceded_by_angle_opener(src: &str, i: usize) -> bool { src[..i].chars().rev().find(|ch| !ch.is_whitespace()).is_some_and(|ch| ch == '<') }

pub(crate) fn parse_link_destination(s: &str, max_parens: usize) -> Option<(&str, usize)> {
    if let Some(rest) = s.strip_prefix('<') {
        let mut esc = false;
        for (i, ch) in rest.char_indices() {
            if esc { esc = false; }
            else if ch == '\\' { esc = true; }
            else if matches!(ch, '\n' | '\r' | '<') { return None; }
            else if ch == '>' { return Some((&rest[..i], i + 2)); }
        }
        return None;
    }
    let (mut end, mut depth, mut esc) = (s.len(), 0usize, false);
    for (i, ch) in s.char_indices() {
        if esc { esc = false; }
        else if ch == '\\' { esc = true; }
        else if is_link_space(ch) { end = i; break; }
        else if ch == '(' {
            depth += 1;
            if depth > max_parens { return None; }
        } else if ch == ')' {
            if depth == 0 { end = i; break; }
            depth -= 1;
        }
    }
    (end > 0 && depth == 0).then_some((&s[..end], end))
}

fn skip_link_space(s: &str) -> usize { s.len() - s.trim_start_matches(is_link_space).len() }

fn is_link_space(ch: char) -> bool { matches!(ch, ' ' | '\t' | '\n' | '\r') }

fn parse_link_title(s: &str) -> Option<(&str, &str)> {
    let close = match s.as_bytes().first()? { b'"' => '"', b'\'' => '\'', b'(' => ')', _ => return None };
    let rest = &s[1..];
    let mut esc = false;
    for (i, ch) in rest.char_indices() {
        if esc { esc = false; } else if ch == '\\' { esc = true; } else if ch == close { return Some((&rest[..i], &rest[i + 1..])); }
    }
    None
}

fn decode_entities(s: &str) -> String { decode_html_entities(s).replace(ESCAPED_AMP, "&") }

/// Math opening at `i`: its opening delimiter, TeX, and the offset after it.
fn math_at<'a>(src: &'a str, i: usize, mode: MathMode, failed: &mut FailedScan) -> Option<(&'static str, &'a str, usize)> {
    if matches!(mode, MathMode::Brackets | MathMode::Dollars) && starts(src, i, "\\(") && let Some(end) = failed.find_unescaped(src, i + 2, "\\)") {
        return Some(("\\(", &src[i + 2..end], end + 2));
    }
    if mode == MathMode::Dollars && starts(src, i, "$") && can_open_dollar(src, i) && let Some(end) = find_closing_dollar(src, i + 1) {
        return Some(("$", &src[i + 1..end], end + 1));
    }
    None
}

/// `^superscript^` or `~subscript~` opening at `i`, with the offset after it.
fn script_at(src: &str, i: usize) -> Option<(Inline, usize)> {
    let marker = next_char(src, i);
    if !(marker == '^' || marker == '~' && !starts(src, i, "~~") && prev_char(src, i) != '~') { return None; }
    let end = script_end(src, i + 1, marker)?;
    let (attrs, children) = (Attr::default(), vec![Inline::Text(scan_decoded(&src[i + 1..end]))]);
    Some((if marker == '^' { Inline::Superscript { attrs, children } } else { Inline::Subscript { attrs, children } }, end + 1))
}

fn can_open_dollar(src: &str, i: usize) -> bool {
    if i + 1 >= src.len() || prev_char(src, i) == '$' { return false; }
    let r = next_char(src, i + 1);
    !r.is_whitespace() && r != '$'
}

/// The `$` that closes inline math, by Pandoc's rule. The next unescaped `$` closes it or nothing does, which also keeps long runs of `$` linear.
fn find_closing_dollar(src: &str, i: usize) -> Option<usize> {
    let end = find_unescaped(src, i, "$")?;
    let next = src[end + 1..].chars().next();
    (!prev_char(src, end).is_whitespace() && !next.is_some_and(|ch| ch == '$' || ch.is_ascii_digit())).then_some(end)
}

fn script_end(src: &str, start: usize, marker: char) -> Option<usize> {
    let mut chars = src[start..].char_indices();
    while let Some((off, ch)) = chars.next() {
        if ch == '\\' { chars.next()?; }
        else if ch == marker {
            let run = if marker == '~' { count_char_run(src, start + off, '~') } else { 1 };
            if run == 1 { return (off > 0).then_some(start + off); }
            for _ in 1..run { chars.next(); }
        } else if ch.is_whitespace() { return None; }
    }
    None
}

fn starts(src: &str, i: usize, pat: &str) -> bool { i <= src.len() && src[i..].starts_with(pat) }
fn starts_ignore_ascii_case(src: &str, i: usize, pat: &str) -> bool {
    src.as_bytes().get(i..i + pat.len()).is_some_and(|s| s.eq_ignore_ascii_case(pat.as_bytes()))
}
fn next_char(src: &str, i: usize) -> char { src[i..].chars().next().unwrap() }
fn prev_char(src: &str, i: usize) -> char { src[..i].chars().next_back().unwrap_or('\0') }
fn count_run(bytes: &[u8], mut i: usize, b: u8) -> usize {
    let start = i;
    while i < bytes.len() && bytes[i] == b { i += 1; }
    i - start
}
fn count_char_run(src: &str, i: usize, ch: char) -> usize { src[i..].bytes().take_while(|b| *b == ch as u8).count() }
fn valid_footnote_label(s: &str) -> bool { !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c == '[' || c == ']') }

fn footnote_ref(src: &str, i: usize, ctx: &InlineContext<'_>) -> Option<(String, usize)> {
    if !starts(src, i, "[^") { return None; }
    let end = src[i + 2..].find(']')?;
    let label = &src[i + 2..i + 2 + end];
    (valid_footnote_label(label) && ctx.footnote_defs.contains(label)).then(|| (label.to_string(), i + end + 3))
}

pub(crate) fn math_attrs(mut attrs: Attr) -> Attr { attrs.classes.retain(|c| !matches!(c.as_str(), "math" | "inline" | "display")); attrs }

fn literal_body(tag: &str, attrs: &Attr) -> bool { tag == "code" || matches!(tag, "div" | "span") && attrs.has_class("math") }

// A DOM node and Markdown's parsed children supply the same two views: literal text or formatted inlines.
pub(crate) fn html_inline<T>(tag: &str, mut attrs: Attr, body: T, inlines: impl FnOnce(T) -> Vec<Inline>, text: impl FnOnce(T) -> String) -> Inline {
    if literal_body(tag, &attrs) {
        if tag == "code" { return Inline::Code { attrs, text: text(body) }; }
        let display = if tag == "div" || attrs.has_class("display") { "\\displaystyle " } else { "" };
        return Inline::Math { attrs: math_attrs(attrs), tex: format!("{display}{}", text(body)) };
    }
    if tag == "a" && let Some(tokens) = attrs.take_pair("data-ref") {
        let reference = Reference { target: attrs.take_pair("href").unwrap_or_default().trim_start_matches('#').into(),
            tokens: tokens.split_whitespace().map(str::to_string).collect(), prefix: text(body), suffix: attrs.take_pair("data-suffix").unwrap_or_default() };
        return Inline::Reference { attrs, items: vec![reference] };
    }
    let children = inlines(body);
    if tag == "a" && let Some(url) = attrs.take_pair("href") { return Inline::Link { title: attrs.take_pair("title"), url, attrs, children }; }
    match tag {
        "em" | "i" => Inline::Emph { attrs, children },
        "strong" | "b" => Inline::Strong { attrs, children },
        "del" | "s" => Inline::Strike { attrs, children },
        "mark" => Inline::Highlight { attrs, children },
        "sup" => Inline::Superscript { attrs, children },
        "sub" => Inline::Subscript { attrs, children },
        "br" if attrs.is_empty() => Inline::HardBreak,
        "span"
            if attrs.pair("data-refs").is_some()
                && children.iter().all(|i| matches!(i, Inline::Reference { .. }) || matches!(i, Inline::Text(s) if s.trim().is_empty())) =>
        {
            attrs.take_pair("data-refs");
            let mut items = Vec::new();
            for child in children { if let Inline::Reference { items: group, .. } = child { items.extend(group); } }
            Inline::Reference { attrs, items }
        }
        "span" => Inline::Span { attrs, children },
        "img" => Inline::Image { url: attrs.take_pair("src").unwrap_or_default(), alt: attrs.take_pair("alt").unwrap_or_default(),
            title: attrs.take_pair("title"), attrs },
        _ => Inline::Element { tag: tag.into(), attrs, children },
    }
}

fn is_scheme_url(s: &str) -> bool {
    let Some(colon) = s.find(':') else { return false };
    let scheme = &s[..colon];
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else { return false };
    first.is_ascii_alphabetic() && (2..=32).contains(&scheme.len()) && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-'))
        && s[colon + 1..].chars().all(|ch| !ch.is_ascii_control() && !ch.is_whitespace() && ch != '<' && ch != '>')
}
fn is_email(s: &str) -> bool {
    if s.chars().any(|ch| ch.is_whitespace() || ch.is_ascii_control() || matches!(ch, '<' | '>' | '\\')) { return false; }
    let Some((local, domain)) = s.split_once('@') else { return false };
    if local.is_empty() || domain.is_empty() || domain.contains('@') || !domain.contains('.') { return false; }
    local.chars().all(|ch| ch.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(ch)) && domain.split('.').all(valid_email_domain_label)
}

fn valid_email_domain_label(label: &str) -> bool {
    let mut chars = label.chars();
    let Some(first) = chars.next() else { return false };
    let Some(last) = label.chars().next_back() else { return false };
    first.is_ascii_alphanumeric() && last.is_ascii_alphanumeric() && label.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}
fn is_boundary(ch: char) -> bool { ch == '\0' || ch.is_whitespace() || "([{:;'\"/*~".contains(ch) }
fn is_escapable(ch: char) -> bool { ch.is_ascii_punctuation() }
fn coalesce(items: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(items.len());
    for item in items { push_coalesced(&mut out, normalize_inline(item)); }
    out
}

fn push_coalesced(out: &mut Vec<Inline>, item: Inline) {
    match (out.last_mut(), item) { (Some(Inline::Text(a)), Inline::Text(b)) => a.push_str(&b), (_, x) => out.push(x) }
}

fn normalize_inline(mut item: Inline) -> Inline {
    if let Some(children) = item.children_mut() { *children = coalesce(mem::take(children)); }
    if let Inline::Strong { attrs, children } = &mut item && attrs.is_empty() { *children = flatten_empty_strong(mem::take(children)); }
    item
}

fn flatten_empty_strong(children: Vec<Inline>) -> Vec<Inline> {
    let mut out = Vec::with_capacity(children.len());
    for child in children {
        match child {
            Inline::Strong { attrs, children } if attrs.is_empty() => { for grandchild in children { push_coalesced(&mut out, grandchild); } }
            x => push_coalesced(&mut out, x),
        }
    }
    out
}
