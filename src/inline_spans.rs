//! Map parsed inline units back to their original bytes across container prefixes and line endings.
use crate::block::{BlockData, BlockSpan, HtmlPart, Parsed, Region, SpanMode, Standalone, Trace, TraceLevel, parse_source, scan_raw_html};
use crate::inline::{InlineContext, InlineData, InlineNode, inline_nodes};
use crate::{Options, TemplateForm, TemplateToken};
use std::cmp::Reverse;
use std::ops::Range;

/// One source construct, with uniform UTF-8 byte ranges into the input. Block metadata retains its line-based fields; inline metadata is unchanged.
pub enum SourceNode { Block { span: BlockSpan, range: Range<usize> }, Inline(InlineNode) }

impl SourceNode {
    fn range(&self) -> &Range<usize> { match self { Self::Block { range, .. } => range, Self::Inline(node) => &node.range } }
}

/// Physical lines and byte offsets in the original input, including CRLF line endings.
pub(crate) struct LineMap<'s> { pub lines: Vec<&'s str>, pub starts: Vec<usize> }

impl<'s> LineMap<'s> {
    pub fn new(src: &'s str) -> Self {
        let starts = crate::line::line_offsets(src);
        let lines = starts.windows(2).map(|pair| src[pair[0]..pair[1]].trim_end_matches(['\n', '\r'])).collect();
        Self { lines, starts }
    }
    pub fn line_end(&self, i: usize) -> usize { self.starts[i] + self.lines[i].len() }

    fn markers(&self, trace: Trace) -> impl Iterator<Item = TemplateSpan> {
        trace.standalone.into_iter().map(move |Standalone { line, group, depth, form, token }| {
            let start = self.starts[line];
            let range = start + trace.content_starts[line]..start + self.lines[line].trim_end().len();
            TemplateSpan { token, range, extent: start..self.starts[line + 1], form, line: line + 1, depth, group }
        })
    }

    /// Source segments for each prose or raw HTML unit, excluding container prefixes.
    pub fn units(&self, trace: &Trace) -> impl Iterator<Item = (Vec<(usize, usize)>, bool)> {
        trace.regions.iter().map(|region| {
            let html = matches!(region, Region::Html { .. });
            let unit = match *region {
                Region::Inline { line, start, end } => vec![(self.starts[line] + start, self.starts[line] + end)],
                Region::Paragraph { start, end, .. } | Region::Html { start, end } => (start..end).map(|i| {
                    let len = if !html && i + 1 == end { self.lines[i].trim_end().len() } else { self.lines[i].len() };
                    (self.starts[i] + trace.content_starts[i], self.starts[i] + len)
                }).collect(),
            };
            (unit, html)
        })
    }
}

/// Cumulative-offset map between one joined prose unit and its source segments.
pub(crate) struct UnitMap<'a> { segments: &'a [(usize, usize)], offsets: Vec<usize> }

impl<'a> UnitMap<'a> {
    pub fn new(src: &str, segments: &'a [(usize, usize)]) -> (String, Self) {
        let total = segments.iter().map(|&(s, e)| e - s).sum::<usize>() + segments.len().saturating_sub(1);
        let mut text = String::with_capacity(total);
        let mut offsets = Vec::with_capacity(segments.len());
        for (i, &(s, e)) in segments.iter().enumerate() {
            if i > 0 { text.push('\n'); }
            offsets.push(text.len());
            text.push_str(&src[s..e]);
        }
        (text, Self { segments, offsets })
    }

    pub fn to_src(&self, u: usize) -> usize {
        let idx = self.offsets.partition_point(|&off| off <= u).saturating_sub(1);
        let (s, e) = self.segments[idx];
        s + (u - self.offsets[idx]).min(e - s)
    }

    pub fn split_range(&self, start: usize, end: usize) -> impl Iterator<Item = Range<usize>> + '_ {
        let first = self.offsets.partition_point(|&off| off <= start).saturating_sub(1);
        (first..self.segments.len()).take_while(move |&i| self.offsets[i] < end).filter_map(move |i| {
            let ((s, e), off) = (self.segments[i], self.offsets[i]);
            let (a, b) = (start.max(off), end.min(off + (e - s)));
            (a < b).then(|| s + (a - off)..s + (b - off))
        })
    }
}

/// Every inline node of `src` in document order, with byte ranges into `src`. A construct's range may cross a container prefix; a text run never includes one.
pub fn inline_spans(src: &str, options: &Options) -> Vec<InlineNode> {
    let parsed = parse_source(src, options, TraceLevel::Full, SpanMode::None);
    let map = LineMap::new(src);
    let mut out = Vec::new();
    visit_inlines(src, options, &parsed, &map, |node, _| out.push(node));
    out.extend(map.markers(parsed.trace).filter(|t| t.token.form == TemplateForm::Auto).map(TemplateSpan::into_inline));
    out.sort_by_key(|node| (node.range.start, Reverse(node.range.end)));
    out
}

/// Every block and inline source construct from one parser trace, parents first. Whole-line block ranges include the trailing line ending.
pub fn source_nodes(src: &str, options: &Options) -> Vec<SourceNode> {
    let mut parsed = parse_source(src, options, TraceLevel::Full, SpanMode::All);
    let map = LineMap::new(src);
    let mut nodes = Vec::new();
    for span in std::mem::take(&mut parsed.trace.spans) {
        let range = map.starts[span.start]..map.starts[span.end];
        nodes.push(SourceNode::Block { span, range });
    }
    visit_inlines(src, options, &parsed, &map, |node, _| nodes.push(SourceNode::Inline(node)));
    for t in map.markers(parsed.trace) {
        if t.token.form == TemplateForm::Block {
            let span = BlockSpan { start: t.line - 1, end: t.line, depth: t.depth, attrs: None, data: BlockData::Template(t.token) };
            nodes.push(SourceNode::Block { span, range: t.extent });
        } else { nodes.push(SourceNode::Inline(t.into_inline())); }
    }
    nodes.sort_by_key(|node| (node.range().start, Reverse(node.range().end)));
    nodes
}

/// A template token's exact UTF-8 byte range and standalone extent. Line numbers start at 1.
/// Equal groups identify siblings in the source, independently of HTML rendering order.
#[derive(Debug)]
pub struct TemplateSpan {
    pub token: TemplateToken, pub range: Range<usize>, pub extent: Range<usize>, pub form: &'static str, pub line: usize, pub depth: usize, pub group: usize
}

/// All configured tokens in source order. A block or row occupies its own line.
pub fn template_tokens(src: &str, options: &Options) -> Vec<TemplateSpan> {
    if !options.templates.iter().any(|d| src.contains(&d.open)) { return Vec::new(); }
    let parsed = parse_source(src, options, TraceLevel::Full, SpanMode::None);
    let map = LineMap::new(src);
    let mut out = Vec::new();
    visit_inlines(src, options, &parsed, &map, |InlineNode { range, depth, data, .. }, parent| {
        let InlineData::Template(token) = data else { return };
        let line = map.starts.partition_point(|&start| start <= range.start);
        let left = map.starts[line - 1];
        let right = map.starts[map.starts.partition_point(|&start| start < range.end)];
        let extent = if src[left..range.start].trim().is_empty() && src[range.end..right].trim().is_empty() { left..right } else { range.clone() };
        // Block groups occupy 0..groups. Inline and raw HTML scopes use their source offsets above that.
        let group = parsed.trace.groups + parent;
        out.push(TemplateSpan { token, range, extent, form: "inline", line, depth, group });
    });
    out.extend(map.markers(parsed.trace));
    out.sort_by_key(|span| span.range.start);
    out
}

impl TemplateSpan {
    fn into_inline(self) -> InlineNode { InlineNode { range: self.range, content: None, depth: 0, data: InlineData::Template(self.token) } }
}

fn visit_inlines(src: &str, options: &Options, parsed: &Parsed, map: &LineMap<'_>, mut emit: impl FnMut(InlineNode, usize)) {
    let ctx = InlineContext::new(options, &parsed.link_defs, &parsed.footnote_defs);
    for (unit, html) in map.units(&parsed.trace) {
        if html && options.templates.is_empty() { continue; }
        let (text, umap) = UnitMap::new(src, &unit);
        if html {
            scan_raw_html(&text, &options.templates, |span, part| {
                if let HtmlPart::Token(token) = part {
                    let range = umap.to_src(span.start)..umap.to_src(span.end);
                    emit(InlineNode { range, content: None, depth: 0, data: InlineData::Template(token) }, unit[0].0);
                }
            });
            continue;
        }
        for (mut node, parent) in inline_nodes(&text, &ctx) {
            let group = umap.to_src(parent);
            if node.data == InlineData::Text {
                for range in umap.split_range(node.range.start, node.range.end) { emit(InlineNode { range, ..node.clone() }, group); }
                continue;
            }
            let url_range = match &mut node.data { InlineData::Link { url_range, .. } | InlineData::Image { url_range, .. } => url_range.as_mut(), _ => None };
            for range in [Some(&mut node.range), node.content.as_mut(), url_range].into_iter().flatten() {
                *range = umap.to_src(range.start)..umap.to_src(range.end);
            }
            emit(node, group);
        }
    }
}
