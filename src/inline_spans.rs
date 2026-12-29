//! Map parsed inline units back to their original bytes across container prefixes and line endings.
use crate::block::{BlockData, BlockSpan, Parsed, Region, SpanMode, Trace, TraceLevel, parse_source};
use crate::inline::{InlineContext, InlineData, InlineNode, inline_nodes};
use crate::template::html_tokens;
use crate::{Options, TemplateForm};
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

    /// The parser records the prose it consumed. A paragraph joins its content lines with newlines.
    pub fn units(&self, trace: &Trace) -> impl Iterator<Item = Vec<(usize, usize)>> {
        trace.regions.iter().filter_map(|region| match *region {
            Region::Inline { line, start, end } => Some(vec![(self.starts[line] + start, self.starts[line] + end)]),
            Region::Paragraph { start, end, .. } => Some((start..end).map(|i| {
                let len = if i + 1 == end { self.lines[i].trim_end().len() } else { self.lines[i].len() };
                (self.starts[i] + trace.content_starts[i], self.starts[i] + len)
            }).collect()),
            Region::Html { .. } => None,
        })
    }

    pub fn html_ranges(&self, trace: &Trace) -> impl Iterator<Item = (usize, usize)> {
        trace.regions.iter().filter_map(|region| match *region {
            Region::Html { start, end } if start < end => Some((self.starts[start], self.line_end(end - 1))), _ => None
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
    let mut out = collect_inlines(src, options, &parsed, &map);
    out.sort_by_key(|node| (node.range.start, Reverse(node.range.end)));
    out
}

/// Every block and inline source construct from one parser trace, parents first. Whole-line block ranges include the trailing line ending.
pub fn source_nodes(src: &str, options: &Options) -> Vec<SourceNode> {
    let parsed = parse_source(src, options, TraceLevel::Full, SpanMode::All);
    let map = LineMap::new(src);
    let inlines = collect_inlines(src, options, &parsed, &map);
    let mut nodes = Vec::new();
    for span in parsed.trace.spans {
        // Auto tokens belong to the inline scan. Explicit block-only tokens
        // own opaque regions, so no inline scan or duplicate node exists there.
        if matches!(&span.data, BlockData::Template(token) if token.form != TemplateForm::Block) { continue; }
        let range = map.starts[span.start]..map.starts[span.end];
        nodes.push(SourceNode::Block { span, range });
    }
    nodes.extend(inlines.into_iter().map(SourceNode::Inline));
    nodes.sort_by_key(|node| (node.range().start, Reverse(node.range().end)));
    nodes
}

fn collect_inlines(src: &str, options: &Options, parsed: &Parsed, map: &LineMap<'_>) -> Vec<InlineNode> {
    let ctx = InlineContext::new(options, &parsed.link_defs, &parsed.footnote_defs);
    let mut out = Vec::new();
    for unit in map.units(&parsed.trace) {
        let (text, umap) = UnitMap::new(src, &unit);
        for mut node in inline_nodes(&text, &ctx) {
            if node.data == InlineData::Text {
                out.extend(umap.split_range(node.range.start, node.range.end).map(|range| InlineNode { range, ..node.clone() }));
                continue;
            }
            let url_range = match &mut node.data { InlineData::Link { url_range, .. } | InlineData::Image { url_range, .. } => url_range.as_mut(), _ => None };
            for range in [Some(&mut node.range), node.content.as_mut(), url_range].into_iter().flatten() {
                *range = umap.to_src(range.start)..umap.to_src(range.end);
            }
            out.push(node);
        }
    }
    for (s, e) in map.html_ranges(&parsed.trace) {
        for t in html_tokens(&src[s..e], &options.templates) {
            out.push(InlineNode { range: s + t.start..s + t.end, content: None, depth: 0, data: InlineData::Template(t.token) });
        }
    }
    out
}
