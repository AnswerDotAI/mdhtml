//! Inline nodes in source coordinates: each prose unit the parser scanned, mapped back through container prefixes and recorded line syntax.

use crate::block::{BlockSpan, Parsed, RegionKind, SpanMode, SyntaxScope, Trace, TraceLevel, parse_source};
use crate::inline::{InlineContext, InlineData, InlineNode, inline_nodes};
use crate::template::{TemplateToken, html_tokens};
use crate::{Options, TemplateForm};
use std::cmp::Reverse;
use std::ops::Range;

/// One source construct, with uniform UTF-8 byte ranges into the input. Block metadata retains its line-based fields; inline metadata is unchanged.
pub enum SourceNode { Block { span: BlockSpan, range: Range<usize> }, Inline(InlineNode) }

impl SourceNode {
    fn range(&self) -> &Range<usize> { match self { Self::Block { range, .. } => range, Self::Inline(node) => &node.range } }
}

/// Per-line geometry of a parsed source: where each line starts, where its container syntax ends, and the block-syntax ranges recorded inside it.
pub(crate) struct LineMap<'s> {
    pub lines: Vec<&'s str>, pub starts: Vec<usize>,
    /// Line-relative syntax ranges, sorted by start.
    pub syn: Vec<Vec<(usize, usize, SyntaxScope)>>, content: Vec<usize>,
}

impl<'s> LineMap<'s> {
    pub fn new(src: &'s str, trace: &Trace) -> Self {
        let (mut lines, mut starts) = (Vec::new(), Vec::new());
        let bytes = src.as_bytes();
        let mut off = 0;
        while off < bytes.len() {
            starts.push(off);
            let mut end = off;
            while end < bytes.len() && bytes[end] != b'\n' && bytes[end] != b'\r' { end += 1; }
            lines.push(&src[off..end]);
            off = if end + 1 < bytes.len() && bytes[end] == b'\r' && bytes[end + 1] == b'\n' { end + 2 } else { (end + 1).min(bytes.len()) };
        }
        let content = lines.iter().enumerate().map(|(i, line)| trace.content_starts.get(i).copied().unwrap_or(0).min(line.len())).collect();
        let mut syn = vec![Vec::new(); lines.len()];
        for range in &trace.syntax {
            if range.line < lines.len() {
                let len = lines[range.line].len();
                let (s, e) = (range.start.min(len), range.end.min(len));
                if s < e { syn[range.line].push((s, e, range.scope)); }
            }
        }
        for ranges in &mut syn { ranges.sort_by_key(|r| r.0); }
        Self { lines, starts, syn, content }
    }

    /// The byte offset in line `i` where its container syntax ends.
    pub fn content_start(&self, i: usize) -> usize { self.content[i] }

    pub fn line_end(&self, i: usize) -> usize { self.starts[i] + self.lines[i].len() }

    /// Content bytes of line `i`: content start to line end, minus recorded syntax ranges, as absolute segments.
    pub fn segments(&self, i: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut pos = self.content[i];
        for &(s, e, _) in &self.syn[i] {
            if s > pos { out.push((self.starts[i] + pos, self.starts[i] + s)); }
            pos = pos.max(e);
        }
        if pos < self.lines[i].len() { out.push((self.starts[i] + pos, self.line_end(i))); }
        out
    }

    /// Each prose unit's segments, in trace order. One inline parse saw exactly a unit's segments joined with `\n`.
    pub fn units(&self, trace: &Trace) -> Vec<Vec<(usize, usize)>> {
        let mut out = Vec::new();
        for region in &trace.regions {
            let lines = region.start..region.end.min(self.lines.len());
            match region.kind {
                RegionKind::Prose => out.push(lines.flat_map(|i| self.segments(i)).collect()),
                RegionKind::ProseLines => out.extend(lines.map(|i| self.segments(i))),
                RegionKind::ProseCells => out.extend(lines.flat_map(|i| self.segments(i)).map(|seg| vec![seg])), RegionKind::Html => {}
            }
        }
        out.retain(|unit: &Vec<(usize, usize)>| !unit.is_empty());
        out
    }

    /// Byte ranges of the raw HTML blocks, which hold no inline Markdown.
    pub fn html_ranges(&self, trace: &Trace) -> Vec<(usize, usize)> {
        trace.regions.iter().filter_map(|region| {
            let end = region.end.min(self.lines.len());
            (region.kind == RegionKind::Html && region.start < end).then(|| (self.starts[region.start], self.line_end(end - 1)))
        }).collect()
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
    let map = LineMap::new(src, &parsed.trace);
    let mut out = collect_inlines(src, options, &parsed, &map);
    out.sort_by_key(|node| (node.range.start, Reverse(node.range.end)));
    out
}

/// Every block and inline source construct from one parser trace, parents first. Whole-line block ranges include the trailing line ending.
pub fn source_nodes(src: &str, options: &Options) -> Vec<SourceNode> {
    let parsed = parse_source(src, options, TraceLevel::Full, SpanMode::All);
    let map = LineMap::new(src, &parsed.trace);
    let inlines = collect_inlines(src, options, &parsed, &map);
    let mut nodes = Vec::new();
    for span in parsed.trace.spans {
        // Auto tokens belong to the inline scan. Explicit block-only tokens
        // own opaque regions, so no inline scan or duplicate node exists there.
        if span.kind == "template_token" && span.token_form != Some(TemplateForm::Block) { continue; }
        let range = map.starts[span.start]..map.starts.get(span.end).copied().unwrap_or(src.len());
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
            if node.kind == "text" {
                for range in umap.split_range(node.range.start, node.range.end) {
                    out.push(InlineNode { kind: "text", range, depth: node.depth, data: InlineData::None });
                }
                continue;
            }
            if let InlineData::Link { label_range, url_range, .. } = &mut node.data {
                *label_range = umap.to_src(label_range.start)..umap.to_src(label_range.end);
                if let Some(r) = url_range { *r = umap.to_src(r.start)..umap.to_src(r.end); }
            }
            node.range = umap.to_src(node.range.start)..umap.to_src(node.range.end);
            out.push(node);
        }
    }
    for (s, e) in map.html_ranges(&parsed.trace) {
        for t in html_tokens(&src[s..e], &options.templates) {
            let TemplateToken { syntax, body, kind, name, .. } = t.token;
            let data = InlineData::Template { syntax, body, kind, name };
            out.push(InlineNode { kind: "template_token", range: s + t.start..s + t.end, depth: 0, data });
        }
    }
    out
}
