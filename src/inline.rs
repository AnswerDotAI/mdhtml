use crate::ast::{Attr, Inline, Reference};
use crate::attrs::{normalize_label, parse_braced_attr, parse_span_ial, raw_attr, scan_link_label, valid_link_label};
use crate::block::{is_md_html_tag, parse_open_tag, tag_name_end};
use crate::entity::{decode_entities as decode_html_entities, unescape_backslash_punctuation};
use crate::scan::{FailedScan, bounded_prefix};
use crate::template::{TokenKind, token_at};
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
    pub options: &'a Options, pub link_defs: &'a HashMap<String, LinkRef>, pub footnote_defs: &'a HashSet<String>,
    pub events: Option<&'a RefCell<Vec<InlineEvent>>>, pub notes: RefCell<Vec<Footnote>>
}

impl<'a> InlineContext<'a> {
    pub(crate) fn new(options: &'a Options, link_defs: &'a HashMap<String, LinkRef>, footnote_defs: &'a HashSet<String>) -> Self {
        Self { options, link_defs, footnote_defs, events: None, notes: RefCell::default() }
    }

    pub(crate) fn scratch(&self) -> Self { Self::new(self.options, self.link_defs, self.footnote_defs) }
}

/// One inline construct's source range, emitted by the top-level inline scan when an event sink is wired into the `InlineContext` (see `inline_events`). Ranges are byte offsets into the scanned `src`, delimiters included; the target kinds cover only the portion named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InlineEventKind {
    Em,
    Strong,
    Strike,
    Highlight,
    Code,
    LinkTarget,
    InlineLink { label_end: usize, image: bool },
    Autolink,
    Xref,
    FootnoteRef,
    Attr,
    Template,
    Comment,
    /// A reference, collapsed, or shortcut link: `[text][id]`, `[text][]`, `[text]`.
    RefLink { label_end: usize, image: bool },
    /// A bracketed span with attributes, `[text]{.c}`, including the braces.
    Span { label_end: usize },
    /// An inline footnote, `^[...]`.
    Note,
    Superscript,
    Subscript,
    Math,
    /// A code span with a raw-format attribute, `` `x`{=html} ``.
    RawInline,
    /// An inline HTML tag other than a comment.
    Html,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InlineEvent { pub start: usize, pub end: usize, pub kind: InlineEventKind }

/// Scan `src` with the real inline grammar, returning each construct's source range in start order.
pub(crate) fn inline_events(src: &str, ctx: &InlineContext<'_>) -> Vec<InlineEvent> {
    let sink = RefCell::new(Vec::new());
    let ctx = InlineContext { events: Some(&sink), ..ctx.scratch() };
    parse_inlines(src, &ctx);
    let mut events = sink.into_inner();
    events.sort_by_key(|e| (e.start, Reverse(e.end)));
    events
}

/// One inline node: a construct, or a run of plain text (`kind` "text"). `range` is a byte range, delimiters included; `depth` counts the constructs that enclose it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineNode { pub kind: &'static str, pub range: Range<usize>, pub depth: usize, pub data: InlineData }

/// The fields a node kind carries beyond its range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineData {
    None,
    /// A link or image. `url_range` is the destination's source range, for the inline form only; a reference link's URL comes from its definition.
    Link { reference: bool, url: String, title: Option<String>, url_range: Option<Range<usize>>, alt: Option<String> },
    Code { text: String },
    Math { delimiter: &'static str, tex: String },
    Raw { format: String, text: String },
    Attrs { id: Option<String> },
    Xref { refs: Vec<Reference>, tokens: Option<String> },
    Template { syntax: String, body: String, kind: TokenKind, name: String },
    FootnoteRef { label: String },
    Autolink { url: String },
}

/// The nodes of one scanned unit: every construct, and each run of text outside their markup, in start order. Ranges are byte offsets into `src`. A leaf (code, math, raw, HTML, attributes, ...) reports no children.
pub(crate) fn inline_nodes(src: &str, ctx: &InlineContext<'_>) -> Vec<InlineNode> {
    let mut is_text = vec![true; src.len()];
    let mut items = Vec::new();
    for ev in inline_events(src, ctx) {
        let Some((kind, children)) = node_shape(&ev) else { continue };
        let inner = children.clone().unwrap_or(ev.end..ev.end);
        is_text[ev.start..inner.start].fill(false);
        is_text[inner.end..ev.end].fill(false);
        items.push((ev.start..ev.end, kind, children.is_none(), Some(ev)));
    }
    let mut i = 0;
    while i < src.len() {
        let start = i;
        while i < src.len() && is_text[i] { i += 1; }
        if i > start { items.push((start..i, "text", true, None)); } else { i += 1; }
    }
    items.sort_by_key(|(r, ..)| (r.start, Reverse(r.end)));
    let mut open: Vec<(usize, bool)> = Vec::new();
    let mut out = Vec::new();
    for (range, kind, leaf, ev) in items {
        while open.last().is_some_and(|&(end, _)| end <= range.start) { open.pop(); }
        if open.last().is_some_and(|&(_, leaf)| leaf) { continue; }
        let data = ev.map_or(InlineData::None, |ev| inline_data(src, &ev, ctx));
        out.push(InlineNode { kind, range: range.clone(), depth: open.len(), data });
        if kind != "text" { open.push((range.end, leaf)); }
    }
    out
}

/// A construct's node kind and the range its children occupy, `None` for a leaf. A link's target is part of its link, not a node of its own.
fn node_shape(ev: &InlineEvent) -> Option<(&'static str, Option<Range<usize>>)> {
    use InlineEventKind as K;
    let (s, e) = (ev.start, ev.end);
    Some(match ev.kind {
        K::Em => ("emph", Some(s + 1..e - 1)),
        K::Strong => ("strong", Some(s + 2..e - 2)),
        K::Strike => ("strike", Some(s + 2..e - 2)),
        K::Highlight => ("highlight", Some(s + 2..e - 2)),
        K::Superscript => ("superscript", Some(s + 1..e - 1)),
        K::Subscript => ("subscript", Some(s + 1..e - 1)),
        K::InlineLink { label_end, image } | K::RefLink { label_end, image } => {
            (if image { "image" } else { "link" }, Some(s + if image { 2 } else { 1 }..label_end - 1))
        }
        K::Span { label_end } => ("span", Some(s + 1..label_end - 1)),
        K::Note => ("footnote", Some(s + 2..e - 1)),
        K::Code => ("code", None),
        K::Math => ("math_inline", None),
        K::RawInline => ("raw_inline", None),
        K::Html => ("html_inline", None),
        K::Comment => ("comment", None),
        K::Autolink => ("autolink", None),
        K::Xref => ("xref", None),
        K::FootnoteRef => ("footnote_ref", None),
        K::Attr => ("attrs", None),
        K::Template => ("template_token", None),
        K::LinkTarget => return None,
    })
}

fn inline_data(src: &str, ev: &InlineEvent, ctx: &InlineContext<'_>) -> InlineData {
    use InlineEventKind as K;
    let (s, e) = (ev.start, ev.end);
    let alt = |label_end: usize| {
        let scratch = ctx.scratch();
        let children = parse_inlines(&src[s + 2..label_end - 1], &scratch);
        caption_plain(&children, &scratch.notes.into_inner())
    };
    match ev.kind {
        K::InlineLink { label_end, image } => match inline_url(src, label_end, ctx.options.max_link_paren_depth) {
            Some((url_range, url, title, _)) => {
                InlineData::Link { reference: false, url, title, url_range: Some(url_range), alt: image.then(|| alt(label_end)) }
            }
            None => InlineData::None,
        },
        K::RefLink { label_end, image } => match link_reference(src, &src[s + if image { 2 } else { 1 }..label_end - 1], label_end, ctx) {
            Some((lr, _)) => {
                InlineData::Link { reference: true, url: lr.url.clone(), title: lr.title.clone(), url_range: None, alt: image.then(|| alt(label_end)) }
            }
            None => InlineData::None,
        },
        K::Code => code_span(src, s).map_or(InlineData::None, |(text, _)| InlineData::Code { text }),
        K::RawInline => {
            code_span(src, s).and_then(|(text, next)| Some(InlineData::Raw { format: raw_attr(&src[next..])?.0.to_string(), text })).unwrap_or(InlineData::None)
        }
        K::Math => {
            let delimiter = ["\\[", "\\(", "$$", "$"].into_iter().find(|d| starts(src, s, d)).unwrap_or("$");
            let tex = &src[s + delimiter.len()..e - delimiter.len()];
            InlineData::Math { delimiter, tex: if delimiter == "$$" { tex.trim() } else { tex }.to_string() }
        }
        K::Attr => {
            let mut attr = Attr::default();
            let mut pos = s;
            while let Some((a, n)) = trailing_attr(&src[pos..e]) {
                attr.merge(&a);
                pos += n;
            }
            InlineData::Attrs { id: attr.id }
        }
        K::Xref => InlineData::Xref { refs: ref_segs(&src[s + 1..e - 1]).unwrap_or_default(), tokens: ref_attr(src, e) },
        K::Template => match token_at(src, s, &ctx.options.templates, false) {
            Some((t, _)) => InlineData::Template { syntax: t.syntax, body: t.body, kind: t.kind, name: t.name }, None => InlineData::None
        },
        K::FootnoteRef => footnote_ref(src, s, ctx).map_or(InlineData::None, |(label, _)| InlineData::FootnoteRef { label }),
        K::Autolink => match angle_or_html(src, s).or_else(|| bare_autolink(src, s)) {
            Some((Inline::Link { url, .. }, _)) => InlineData::Autolink { url }, _ => InlineData::None
        },
        _ => InlineData::None,
    }
}

fn ref_attr(src: &str, at: usize) -> Option<String> { trailing_attr(&src[at..]).and_then(|(mut attr, _)| attr.take_pair("ref")) }

fn inline_url(src: &str, after: usize, max_parens: usize) -> Option<(Range<usize>, String, Option<String>, usize)> {
    if after >= src.len() || !starts(src, after, "(") { return None; }
    let (inside, next) = paren_content(src, after + 1, max_parens)?;
    let trimmed = trim_link_space(inside);
    let raw_url = if trimmed.is_empty() { &trim_link_space_start(inside)[..0] } else { parse_link_destination(trimmed, max_parens)?.0 };
    let (url, title) = parse_link_destination_title(inside, max_parens)?;
    let url_start = after + 1 + raw_url.as_ptr() as usize - inside.as_ptr() as usize;
    Some((url_start..url_start + raw_url.len(), url, title, next))
}

/// The definition that `label` refers to, through the `[id]` or `[]` at `after` if there is one, and that second pair's length.
fn link_reference<'a>(src: &str, label: &str, after: usize, ctx: &InlineContext<'a>) -> Option<(&'a LinkRef, usize)> {
    if ctx.link_defs.is_empty() { return None; }
    let (id, used) = scan_link_label(&src[after..]).filter(|(id, _)| id.is_empty() || valid_link_label(id, false)).unwrap_or_default();
    let key = if id.is_empty() { label } else { &id };
    if !valid_link_label(key, false) { return None; }
    Some((ctx.link_defs.get(&normalize_label(key))?, used))
}

pub fn parse_inlines(src: &str, ctx: &InlineContext<'_>) -> Vec<Inline> { live_inlines(parse_inner(src, ctx)) }

pub(crate) fn paragraph_inlines(src: &str, ctx: &InlineContext<'_>) -> (Vec<Inline>, Option<Vec<Inline>>) {
    let mut nodes = parse_inner(src, ctx);
    let mut live = nodes.iter_mut().filter(|node| node.alive);
    let caption = if ctx.options.implicit_figures && let Some(node) = live.next() && live.next().is_none() && matches!(node.inline, Inline::Image { .. })
        && let Some(image) = node.image.take() { ctx.notes.borrow_mut().extend(image.notes); Some(image.caption) }
    else { None };
    (live_inlines(nodes), caption)
}

fn caption_plain(items: &[Inline], notes: &[Footnote]) -> String {
    crate::render::plain_with(items, &|label| {
        let Some(note) = notes.iter().find(|note| note.label == label) else { return String::new(); };
        let [Block::Paragraph { children, .. }] = note.blocks.as_slice() else { unreachable!() };
        caption_plain(children, notes)
    })
}

fn parse_inner(src: &str, ctx: &InlineContext<'_>) -> Vec<Node> {
    if plain_text_fast_path(src, ctx) { return vec![Node::new(Inline::Text(src.to_string()))]; }
    let mut scanner = InlineScanner { src, ctx, nodes: Vec::new(), delimiters: Vec::new(), brackets: Vec::new(), text: String::new(),
        next_note: ctx.notes.borrow().len() + 1, failed: FailedScans::default() };
    let mut i = 0;
    while i < src.len() { i = scanner.step(i); }
    scanner.flush_text();
    while let Some(bracket) = scanner.brackets.pop() { scanner.release_notes(bracket.node); }
    scanner.process_delimiters(0);
    scanner.nodes
}

fn plain_text_fast_path(src: &str, ctx: &InlineContext<'_>) -> bool {
    let options = ctx.options;
    let markup = src.contains(['\n', '`', '\\', '<', '*', '_', '&', '@', '~', '^']) || ["==", "](", "][", "]{"].iter().any(|s| src.contains(s))
        || match options.math {
            MathMode::Dollars => src.contains('$'), MathMode::Brackets => src.contains("$$"), _ => false
        } || options.bare_autolinks && (src.contains("://") || src.contains("www.")) || options.templates.iter().any(|d| src.contains(&d.open));
    !markup && ctx.link_defs.is_empty()
}

struct InlineScanner<'a> {
    src: &'a str, ctx: &'a InlineContext<'a>, nodes: Vec<Node>, delimiters: Vec<Delimiter>, brackets: Vec<Bracket>, text: String, next_note: usize,
    failed: FailedScans
}

impl InlineScanner<'_> {
    /// Scan the construct or character at `i`, and return the offset after it.
    fn step(&mut self, i: usize) -> usize {
        use InlineEventKind as K;
        let (src, ctx) = (self.src, self.ctx);
        let ch = next_char(src, i);
        if ch != '`' && let Some((token, next)) = token_at(src, i, &ctx.options.templates, false) {
            return self.push_atom(i, next, K::Template, Inline::Operation(token.into()));
        }
        if let Some((item, next)) = math_at(src, i, ctx.options.math, &mut self.failed) { return self.push_span(i, next, K::Math, item); }
        if ch == '`' { return self.push_code(i); }
        if starts(src, i, "^[") { return self.push_bracket(BracketKind::Note, i); }
        if let Some((item, kind, next)) = script_at(src, i) { return self.push_span(i, next, kind, item); }
        if let Some((label, next)) = footnote_ref(src, i, ctx) { return self.push_atom(i, next, K::FootnoteRef, Inline::FootnoteRef { label }); }
        if starts(src, i, "![") && footnote_ref(src, i + 1, ctx).is_none() { return self.push_bracket(BracketKind::Image, i); }
        if ch == '[' { return self.push_bracket(BracketKind::Link, i); }
        if ch == ']' { self.flush_text(); return self.resolve_bracket(i).unwrap_or_else(|| self.push_char(i, ch)); }
        if matches!(ch, '*' | '_' | '~' | '=') {
            let len = count_char_run(src, i, ch);
            if len == 1 && matches!(ch, '~' | '=') { return self.push_char(i, ch); }
            self.push_delimiter_run(i, ch, len);
            return i + len;
        }
        if ch == '<' && let Some((item, next)) = angle_or_html(src, i) {
            let kind = match &item { Inline::Link { .. } => K::Autolink, Inline::Html(text) if text.starts_with("<!--") => K::Comment, _ => K::Html };
            return self.push_atom(i, next, kind, item);
        }
        if ctx.options.bare_autolinks && !self.in_label() && let Some((item, next)) = bare_autolink(src, i) {
            return self.push_atom(i, next, K::Autolink, item);
        }
        if ch == '\\' && let Some(next) = src[i + 1..].chars().next().filter(|&next| is_escapable(next)) {
            if ctx.options.math == MathMode::On && matches!(next, '[' | ']' | '(' | ')') { self.text.push('\\'); }
            self.text.push(if next == '&' { ESCAPED_AMP } else { next });
            return i + 2;
        }
        if ch != '\n' { return self.push_char(i, ch); }
        let hard = self.text.ends_with('\\');
        if hard { self.text.pop(); }
        else { self.text.truncate(self.text.trim_end_matches(' ').len()); }
        self.flush_text();
        self.push_inline(if hard { Inline::HardBreak } else { Inline::SoftBreak });
        i + 1
    }

    fn push_char(&mut self, i: usize, ch: char) -> usize { self.text.push(ch); i + ch.len_utf8() }

    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            let text = decode_entities(&mem::take(&mut self.text));
            self.push_inline(Inline::Text(text));
        }
    }

    fn push_inline(&mut self, item: Inline) { self.nodes.push(Node::new(item)); }

    /// Append `item`, parsed from `start..end`, and any attributes that follow it. Returns the offset after both.
    fn push_span(&mut self, start: usize, end: usize, kind: InlineEventKind, item: Inline) -> usize {
        self.push_atom(start, end, kind, item);
        self.attach_attrs(self.nodes.len() - 1, end)
    }

    /// Append `item`, parsed from `start..end`, leaving any attributes that follow it as text. Returns `end`.
    fn push_atom(&mut self, start: usize, end: usize, kind: InlineEventKind, item: Inline) -> usize {
        self.flush_text();
        self.emit(start, end, kind);
        self.push_inline(item);
        end
    }

    fn push_code(&mut self, i: usize) -> usize {
        let Some((text, next)) = code_span(self.src, i) else {
            let len = count_run(self.src.as_bytes(), i, b'`');
            self.text.push_str(&self.src[i..i + len]);
            return i + len;
        };
        let Some((format, n)) = raw_attr(&self.src[next..]) else {
            return self.push_span(i, next, InlineEventKind::Code, Inline::Code { attrs: Attr::default(), text });
        };
        self.emit(i, next, InlineEventKind::Code);
        self.emit(next, next + n, InlineEventKind::Attr);
        self.push_atom(i, next + n, InlineEventKind::RawInline, Inline::Raw { format: format.to_string(), text })
    }

    /// Report a construct to the event sink, if there is one.
    fn emit(&self, start: usize, end: usize, kind: InlineEventKind) {
        if let Some(sink) = self.ctx.events { sink.borrow_mut().push(InlineEvent { start, end, kind }); }
    }

    fn push_delimiter_run(&mut self, start: usize, ch: char, len: usize) {
        self.flush_text();
        let before = prev_char(self.src, start);
        let after = self.src[start + len..].chars().next().unwrap_or('\0');
        let (can_open, can_close) = delimiter_run_flags(ch, before, after);
        self.delimiters.push(Delimiter { node: self.nodes.len(), pos: start, ch, len, can_open, can_close, active: true });
        self.push_inline(Inline::Text(ch.to_string().repeat(len)));
    }

    fn push_bracket(&mut self, kind: BracketKind, start: usize) -> usize {
        self.flush_text();
        let label_start = start + kind.marker().len();
        self.brackets.push(Bracket { node: self.nodes.len(), kind, label_start, active: true });
        let mut node = Node::new(Inline::Text(kind.marker().into()));
        if kind == BracketKind::Image { node.image = Some(ImageDraft::default()); }
        self.nodes.push(node);
        label_start
    }

    fn add_note(&mut self, note: Footnote) {
        if let Some(image) = self.brackets.iter().rev().find(|bracket| bracket.kind == BracketKind::Image) {
            self.nodes[image.node].image.as_mut().unwrap().notes.push(note);
        } else { self.ctx.notes.borrow_mut().push(note); }
    }

    /// Hand the notes of an image that turned out to be text to whatever encloses it.
    fn release_notes(&mut self, node: usize) { if let Some(image) = self.nodes[node].image.take() { for note in image.notes { self.add_note(note); } } }

    fn new_note_label(&mut self) -> String {
        loop {
            let label = format!("__note{}", self.next_note);
            self.next_note += 1;
            if !self.ctx.footnote_defs.contains(&label) && !self.ctx.notes.borrow().iter().any(|note| note.label == label) { return label; }
        }
    }

    /// Is the scan directly inside brackets that may yet become a link, image or span?
    fn in_label(&self) -> bool { self.brackets.last().is_some_and(|b| b.active && b.kind != BracketKind::Note) }

    /// Close the last open bracket at `close`. Returns the offset after the construct, or `None` when the brackets are only text.
    fn resolve_bracket(&mut self, close: usize) -> Option<usize> {
        let opener = self.brackets.pop()?;
        let item = if opener.active { self.bracket_item(&opener, close) } else { None };
        let Some((mut item, next)) = item else { self.release_notes(opener.node); return None; };
        let reference = matches!(item, Inline::Reference { .. });
        // References and links can't sit inside another link.
        if reference || matches!(item, Inline::Link { .. }) {
            for bracket in &mut self.brackets { if bracket.kind == BracketKind::Link { bracket.active = false; } }
        }
        let first = opener.node + 1;
        if !reference { self.process_delimiters(first); }
        let children = live_inlines(self.nodes.drain(first..));
        while self.delimiters.last().is_some_and(|delimiter| delimiter.node >= first) { self.delimiters.pop(); }
        match &mut item {
            Inline::Link { children: dst, .. } | Inline::Span { children: dst, .. } => *dst = children,
            Inline::Image { alt, .. } => {
                let image = self.nodes[opener.node].image.as_mut().unwrap();
                *alt = caption_plain(&children, &image.notes);
                image.caption = children;
            }
            Inline::FootnoteRef { label } => {
                *label = self.new_note_label();
                self.add_note(Footnote { label: label.clone(), blocks: Block::prose(children) });
            }
            _ => {}
        }
        self.nodes[opener.node].inline = item;
        Some(self.attach_attrs(opener.node, next))
    }

    /// What the brackets from `opener` to `close` make with the source after them, not yet holding its content, and the offset after it all.
    fn bracket_item(&self, opener: &Bracket, close: usize) -> Option<(Inline, usize)> {
        use InlineEventKind as K;
        let (src, after) = (self.src, close + 1);
        let start = opener.label_start - opener.kind.marker().len();
        if opener.kind == BracketKind::Note { self.emit(start, after, K::Note); return Some((Inline::FootnoteRef { label: String::new() }, after)); }
        let label = &src[opener.label_start..close];
        let image = opener.kind == BracketKind::Image;
        let target = |attrs, url, title| {
            if image { Inline::Image { attrs, alt: String::new(), url, title } } else { Inline::Link { attrs, children: Vec::new(), url, title } }
        };
        if let Some((_, url, title, next)) = inline_url(src, after, self.ctx.options.max_link_paren_depth) {
            self.emit(start, next, K::InlineLink { label_end: after, image });
            self.emit(after, next, K::LinkTarget);
            return Some((target(Attr::default(), url, title), next));
        }
        if !image && let Some(items) = ref_segs(label) {
            self.emit(start, after, K::Xref);
            return Some((Inline::Reference { attrs: Attr::default(), items }, after));
        }
        if !image && let Some((attrs, n)) = parse_braced_attr(&src[after..]) {
            self.emit(after, after + n, K::Attr);
            self.emit(start, after + n, K::Span { label_end: after });
            return Some((Inline::Span { attrs, children: Vec::new() }, after + n));
        }
        let (definition, used) = link_reference(src, label, after, self.ctx)?;
        if used > 0 { self.emit(after, after + used, K::LinkTarget); }
        self.emit(start, after + used, K::RefLink { label_end: after, image });
        Some((target(definition.attrs.clone(), definition.url.clone(), definition.title.clone()), after + used))
    }

    /// Merge the attribute lists at `i` into `node`. Returns the offset after them.
    fn attach_attrs(&mut self, node: usize, i: usize) -> usize {
        let item = &mut self.nodes[node].inline;
        let mut next = i;
        while let Some((mut attr, n)) = trailing_attr(&self.src[next..]) {
            if let Inline::Reference { items, .. } = item && let Some(variant) = attr.take_pair("ref") {
                for item in items { item.tokens.extend(variant.split_whitespace().map(str::to_string)); }
            }
            let Some(attrs) = item.attrs_mut() else { break };
            attrs.merge(&attr);
            next += n;
        }
        if next > i { self.emit(i, next, InlineEventKind::Attr); }
        next
    }

    /// Pair up the delimiter runs from node `start` on.
    fn process_delimiters(&mut self, start: usize) {
        // cmark's openers_bottom: when no opener matches a closer, remember how far
        // the search went per (char, can_open, len % 3) so later closers of the same
        // kind never rescan below it. Keeps runs of unmatched closers linear.
        let mut openers_bottom = [[[0usize; 3]; 2]; 4];
        let mut closer = 0;
        while closer < self.delimiters.len() {
            let run = &self.delimiters[closer];
            if !run.active || !run.can_close || run.node < start { closer += 1; continue; }
            let bottom = &mut openers_bottom[delimiter_char_index(run.ch)][run.can_open as usize][run.len % 3];
            let Some(opener) = find_opener(&self.delimiters, closer, start, *bottom) else {
                *bottom = closer;
                closer += 1;
                continue;
            };
            let wrapped = delimiter_use_len(&self.delimiters[opener], run).is_some_and(|use_len| self.wrap(opener, closer, use_len));
            if !wrapped || self.delimiters[closer].len == 0 { closer += 1; }
        }
    }

    /// Wrap what lies between two runs, using up `use_len` of each. False when nothing does.
    fn wrap(&mut self, opener: usize, closer: usize, use_len: usize) -> bool {
        use InlineEventKind as K;
        let first = self.delimiters[opener].node + 1;
        let between = &mut self.nodes[first..self.delimiters[closer].node];
        let Some(target) = between.iter().position(|node| node.alive).map(|at| first + at) else { return false };
        let children = between.iter_mut().filter(|node| node.alive).map(|node| {
            node.alive = false;
            mem::replace(&mut node.inline, Inline::SoftBreak)
        }).collect();
        let attrs = Attr::default();
        let (inline, kind) = match self.delimiters[closer].ch {
            '=' => (Inline::Highlight { attrs, children }, K::Highlight), '~' => (Inline::Strike { attrs, children }, K::Strike),
            _ if use_len == 2 => (Inline::Strong { attrs, children }, K::Strong), _ => (Inline::Emph { attrs, children }, K::Em)
        };
        self.nodes[target] = Node::new(inline);
        self.trim_run(opener, use_len);
        self.trim_run(closer, use_len);
        self.delimiters[closer].pos += use_len;
        self.emit(self.delimiters[opener].pos + self.delimiters[opener].len, self.delimiters[closer].pos, kind);
        if self.delimiters[closer].len == 0 { self.attach_closer_attrs(target, closer); }
        for delimiter in &mut self.delimiters[opener + 1..closer] { delimiter.active = false; }
        true
    }

    fn trim_run(&mut self, idx: usize, use_len: usize) {
        let run = &mut self.delimiters[idx];
        let node = &mut self.nodes[run.node];
        run.len -= use_len;
        run.active = run.len > 0;
        node.alive = run.active;
        if let Inline::Text(text) = &mut node.inline { text.truncate(run.len); }
    }

    /// Attach the attribute lists after a used-up closer run to `target`.
    ///
    /// `src` is the truth: lists are parsed at the byte after the run, as every other construct's are. The following text node holds the scanner-decoded form of the same bytes, so it is drained by the decoded prefix; if it doesn't carry that prefix (an inner construct split it), nothing attaches.
    fn attach_closer_attrs(&mut self, target: usize, closer: usize) {
        let Delimiter { node, pos: start, .. } = self.delimiters[closer];
        let next = node + 1;
        let mut pos = start;
        while self.nodes.get(next).is_some_and(|node| node.alive) && let Some((attr, n)) = trailing_attr(&self.src[pos..]) {
            let Inline::Text(text) = &mut self.nodes[next].inline else { break };
            let Some(rest) = text.strip_prefix(&scan_decoded(&self.src[pos..pos + n])).map(str::to_string) else { break };
            *text = rest;
            self.nodes[next].alive = !text.is_empty();
            self.nodes[target].inline.attrs_mut().unwrap().merge(&attr);
            pos += n;
        }
        if pos > start { self.emit(start, pos, InlineEventKind::Attr); }
    }
}

fn trailing_attr(src: &str) -> Option<(Attr, usize)> { parse_span_ial(src).or_else(|| parse_braced_attr(src)) }

struct Node { inline: Inline, alive: bool, image: Option<ImageDraft> }

impl Node { fn new(inline: Inline) -> Self { Self { inline, alive: true, image: None } } }

#[derive(Default)]
struct ImageDraft { caption: Vec<Inline>, notes: Vec<Footnote> }

#[derive(Clone, Copy, PartialEq)]
enum BracketKind { Link, Image, Note }

impl BracketKind { fn marker(self) -> &'static str { match self { Self::Link => "[", Self::Image => "![", Self::Note => "^[" } } }

struct Bracket { node: usize, kind: BracketKind, label_start: usize, active: bool }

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

fn delimiter_char_index(ch: char) -> usize { match ch { '*' => 0, '_' => 1, '~' => 2, _ => 3 } }

fn find_opener(delimiters: &[Delimiter], closer: usize, start_node: usize, bottom: usize) -> Option<usize> {
    let ch = delimiters[closer].ch;
    let mut opener = closer;
    while opener > bottom {
        opener -= 1;
        let cand = &delimiters[opener];
        if cand.node < start_node || !cand.active || cand.ch != ch || cand.len == 0 || !cand.can_open { continue; }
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

fn angle_or_html(src: &str, i: usize) -> Option<(Inline, usize)> {
    // Bounding the window keeps repeated `<` with no `>` linear.
    let src = bounded_prefix(src, i + MAX_HTML_INLINE + 1);
    if let Some(end) = src[i + 1..].find('>').map(|n| i + 1 + n) && end - i <= MAX_HTML_INLINE {
        let inside = &src[i + 1..end];
        if is_scheme_url(inside) { return Some((autolink(inside.into(), inside.into()), end + 1)); }
        if is_email(inside) { return Some((autolink(format!("mailto:{inside}"), inside.into()), end + 1)); }
    }
    if let Some(end) = html_inline_end(src, i) && end - i <= MAX_HTML_INLINE { return Some((Inline::Html(src[i..end].to_string()), end)); }
    None
}

fn bare_autolink(src: &str, i: usize) -> Option<(Inline, usize)> {
    if starts_ignore_ascii_case(src, i, "mailto:") {
        if i > 0 && !is_boundary(prev_char(src, i)) { return None; }
        let start = i + "mailto:".len();
        let word = bounded_autolink_word(src, start);
        let email = bare_email_prefix(word)?;
        let end = start + email.len();
        return Some((autolink(format!("mailto:{email}"), src[i..end].into()), end));
    }
    if starts_ignore_ascii_case(src, i, "xmpp:") {
        if i > 0 && !is_boundary(prev_char(src, i)) { return None; }
        let start = i + "xmpp:".len();
        let word = bounded_autolink_word(src, start);
        let email = bare_email_prefix(word)?;
        let end = trim_bare_url_end(src, i, bare_url_scan_end(src, start + email.len()));
        return Some((autolink(src[i..end].into(), src[i..end].into()), end));
    }
    if starts(src, i, "http://") || starts(src, i, "https://") || starts(src, i, "ftp://") || starts(src, i, "www.") {
        if i > 0 && !is_boundary(prev_char(src, i)) { return None; }
        if preceded_by_angle_opener(src, i) { return None; }
        let end = trim_bare_url_end(src, i, bare_url_scan_end(src, i));
        if end == i { return None; }
        let text = &src[i..end];
        if !valid_bare_url_host(text) { return None; }
        let url = if text.starts_with("www.") { format!("http://{text}") } else { text.to_string() };
        return Some((autolink(url, text.into()), end));
    }
    if i == 0 || is_boundary(prev_char(src, i)) {
        if preceded_by_angle_opener(src, i) { return None; }
        let word = bounded_autolink_word(src, i);
        if word.contains('@') {
            let trimmed = bare_email_prefix(word)?;
            let end = i + trimmed.len();
            return Some((autolink(format!("mailto:{trimmed}"), trimmed.into()), end));
        }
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
    let mut best = None;
    for (end, _) in word.char_indices().chain(std::iter::once((word.len(), '\0'))) {
        if end == 0 { continue; }
        let candidate = trim_bare_email(&word[..end]);
        if is_email(candidate) { best = Some(candidate); }
    }
    let candidate = best?;
    if word[candidate.len()..].chars().next().is_some_and(|ch| matches!(ch, '-' | '_')) { None } else { Some(candidate) }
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

fn trim_bare_email(word: &str) -> &str { word.trim_matches(|c: char| ".,;:!?)".contains(c)) }

fn preceded_by_angle_opener(src: &str, i: usize) -> bool { src[..i].chars().rev().find(|ch| !ch.is_whitespace()).is_some_and(|ch| ch == '<') }

fn parse_link_destination_title(s: &str, max_parens: usize) -> Option<(String, Option<String>)> {
    let s = trim_link_space(s);
    if s.is_empty() { return Some((String::new(), None)); }
    let (url, rest) = parse_link_destination(s, max_parens)?;
    let rest = trim_link_space_start(rest);
    let title = if rest.is_empty() { None } else {
        let (title, rest) = parse_link_title(rest)?;
        if !trim_link_space(rest).is_empty() { return None; }
        Some(decode_entities(&unescape_backslash_punctuation(title)))
    };
    Some((decode_entities(&unescape_backslash_punctuation(url)), title.filter(|x| !x.is_empty())))
}

fn parse_link_destination(s: &str, max_parens: usize) -> Option<(&str, &str)> {
    if let Some(rest) = s.strip_prefix('<') {
        let mut esc = false;
        let mut i = 0;
        while i < rest.len() {
            let ch = next_char(rest, i);
            if esc {
                esc = false;
                i += ch.len_utf8();
                continue;
            }
            if ch == '\\' {
                esc = true;
                i += 1;
                continue;
            }
            if ch == '\n' || ch == '\r' || ch == '<' { return None; }
            if ch == '>' { return Some((&rest[..i], &rest[i + 1..])); }
            i += ch.len_utf8();
        }
        return None;
    }
    let mut i = 0;
    let mut depth = 0usize;
    let mut esc = false;
    while i < s.len() {
        let ch = next_char(s, i);
        if esc {
            esc = false;
            i += ch.len_utf8();
            continue;
        }
        if ch == '\\' {
            esc = true;
            i += 1;
            continue;
        }
        if is_link_space(ch) { break; }
        if ch == '(' { depth += 1; if depth > max_parens { return None; } }
        else if ch == ')' {
            if depth == 0 { return None; }
            depth -= 1;
        }
        i += ch.len_utf8();
    }
    (i > 0 && depth == 0).then_some((&s[..i], &s[i..]))
}

fn trim_link_space(s: &str) -> &str { trim_link_space_start(s).trim_end_matches(is_link_space) }

fn trim_link_space_start(s: &str) -> &str { s.trim_start_matches(is_link_space) }

fn is_link_space(ch: char) -> bool { matches!(ch, ' ' | '\t' | '\n' | '\r') }

fn parse_link_title(s: &str) -> Option<(&str, &str)> {
    let open = next_char(s, 0);
    let close = match open { '"' => '"', '\'' => '\'', '(' => ')', _ => return None };
    let mut esc = false;
    let mut i = open.len_utf8();
    while i < s.len() {
        let ch = next_char(s, i);
        if esc {
            esc = false;
            i += ch.len_utf8();
            continue;
        }
        if ch == '\\' {
            esc = true;
            i += 1;
            continue;
        }
        if ch == close { return Some((&s[open.len_utf8()..i], &s[i + close.len_utf8()..])); }
        i += ch.len_utf8();
    }
    None
}

fn decode_entities(s: &str) -> String { decode_html_entities(s).replace(ESCAPED_AMP, "&") }

fn paren_content(src: &str, mut i: usize, max_parens: usize) -> Option<(&str, usize)> {
    let start = i;
    let mut depth = 0usize;
    let mut esc = false;
    let mut angle_dest = false;
    while i < src.len() {
        let ch = next_char(src, i);
        if esc {
            esc = false;
            i += ch.len_utf8();
            continue;
        }
        if ch == '\\' {
            esc = true;
            i += 1;
            continue;
        }
        if angle_dest {
            if ch == '\n' { return None; }
            if ch == '>' { angle_dest = false; }
            i += ch.len_utf8();
            continue;
        }
        if ch == '<' {
            angle_dest = true;
            i += 1;
            continue;
        }
        if ch == '(' { depth += 1; if depth > max_parens { return None; } }
        else if ch == ')' {
            if depth == 0 { return Some((&src[start..i], i + 1)); }
            depth -= 1;
        }
        i += ch.len_utf8();
    }
    None
}

/// Math opening at `i`, with the offset after it.
fn math_at(src: &str, i: usize, mode: MathMode, failed: &mut FailedScans) -> Option<(Inline, usize)> {
    let math = |display, tex: &str, next| Some((Inline::Math { attrs: Attr::default(), display, tex: tex.to_string() }, next));
    if matches!(mode, MathMode::Brackets | MathMode::Dollars) {
        if starts(src, i, "\\[") && let Some(end) = failed.bracket.find_unescaped(src, i + 2, "\\]") { return math(true, &src[i + 2..end], end + 2); }
        if starts(src, i, "\\(") && let Some(end) = failed.paren.find_unescaped(src, i + 2, "\\)") { return math(false, &src[i + 2..end], end + 2); }
        if starts(src, i, "$$") && let Some(end) = failed.dollars.find_unescaped(src, i + 2, "$$") { return math(true, src[i + 2..end].trim(), end + 2); }
    }
    if mode == MathMode::Dollars && starts(src, i, "$") && can_open_dollar(src, i)
        && let Some(end) = failed.dollar.find(i + 1, |from| find_closing_dollar(src, from)) { return math(false, &src[i + 1..end], end + 1); }
    None
}

/// `^superscript^` or `~subscript~` opening at `i`, with the offset after it.
fn script_at(src: &str, i: usize) -> Option<(Inline, InlineEventKind, usize)> {
    let marker = next_char(src, i);
    if !(marker == '^' || marker == '~' && !starts(src, i, "~~") && prev_char(src, i) != '~') { return None; }
    let end = script_end(src, i + 1, marker)?;
    let (attrs, children) = (Attr::default(), vec![Inline::Text(scan_decoded(&src[i + 1..end]))]);
    Some(if marker == '^' { (Inline::Superscript { attrs, children }, InlineEventKind::Superscript, end + 1) }
    else { (Inline::Subscript { attrs, children }, InlineEventKind::Subscript, end + 1) })
}

fn can_open_dollar(src: &str, i: usize) -> bool {
    if i + 1 >= src.len() { return false; }
    let r = next_char(src, i + 1);
    !r.is_whitespace() && r != '$'
}

fn find_closing_dollar(src: &str, mut i: usize) -> Option<usize> {
    while i < src.len() {
        let ch = next_char(src, i);
        if ch == '$' {
            let prev = prev_char(src, i);
            let next = if i + 1 < src.len() { Some(next_char(src, i + 1)) } else { None };
            if next == Some('$') {
                // A `$$` belongs to display math: abandon the single-dollar span.
                return None;
            }
            if !prev.is_whitespace() && !next.map(|c| c.is_ascii_digit()).unwrap_or(false) { return Some(i); }
        }
        i += ch.len_utf8();
    }
    None
}

fn script_end(src: &str, mut i: usize, marker: char) -> Option<usize> {
    if i >= src.len() { return None; }
    let mut escaped = false;
    let mut saw = false;
    while i < src.len() {
        let ch = next_char(src, i);
        if escaped {
            escaped = false;
            saw = true;
            i += ch.len_utf8();
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == marker {
            if marker == '~' && (prev_char(src, i) == '~' || src[i + 1..].starts_with('~')) {
                saw = true;
                i += ch.len_utf8();
                continue;
            }
            return saw.then_some(i);
        }
        if ch.is_whitespace() { return None; }
        saw = true;
        i += ch.len_utf8();
    }
    None
}

/// Positions from which a scan for a math closer already failed. A failed scan from `p` implies failure from any `p' >= p`: every scan starts right after a non-backslash delimiter char, so the escape state at `p'` is the same as the failed scan had when it passed `p'`. Memoizing the failure point keeps repeated unclosed openers linear instead of rescanning to end of input.
#[derive(Default)]
struct FailedScans { bracket: FailedScan, paren: FailedScan, dollars: FailedScan, dollar: FailedScan }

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

fn html_inline_end(src: &str, i: usize) -> Option<usize> {
    let s = &src[i..];
    if s.starts_with("<!--") { return s.find("-->").map(|n| i + n + 3); }
    if s.starts_with("</") { return closing_tag_end(src, i); }
    Some(i + parse_open_tag(s)?.end)
}

fn closing_tag_end(src: &str, i: usize) -> Option<usize> {
    let rest = &src[i + 2..];
    let name_end = tag_name_end(rest)?;
    if !is_md_html_tag(&rest[..name_end].to_ascii_lowercase()) { return None; }
    let mut j = name_end;
    while j < rest.len() {
        let ch = next_char(rest, j);
        if ch == '>' { return Some(i + 2 + j + 1); }
        if !ch.is_whitespace() { return None; }
        j += ch.len_utf8();
    }
    None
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
