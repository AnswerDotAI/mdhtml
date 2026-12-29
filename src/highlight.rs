//! ```` ```markdown ```` fence highlighting: a pure post-pass over the parse
//! trace, mapping the dialect's own constructs onto a small set of theme
//! scopes and producing classed-span inner HTML in the same shape as
//! fastpylight's `highlighted_inner`.
//!
//! The buckets: heading lines; inline formatting that previews itself
//! (em/bold/strike/highlight, and code spans with the raw tint - fence
//! *bodies* stay plain, a deliberate asymmetry: inline code is prose
//! furniture, fenced content is quotation); braced metadata (attrs, IALs,
//! frontmatter keys); references (link targets, autolinks,
//! xrefs, footnote refs and defs, link-ref definitions); block markers
//! (fences, `:::`, `>`, bullets, table pipes, thematic breaks, definition
//! markers) with the fence language word as `label`; HTML comments. All
//! else renders plain.

use crate::Options;
use crate::block::{BlockData, SpanMode, SyntaxScope, TraceLevel, comment_end, parse_source};
use crate::inline::{InlineContext, InlineData, inline_nodes};
use crate::inline_spans::{LineMap, UnitMap};
use std::ops::Range;

const HEADING: &str = "markup-heading";
const EM: &str = "markup-italic";
const BOLD: &str = "markup-bold";
const STRIKE: &str = "markup-strikethrough";
const HILITE: &str = "markup-highlight";
const RAW: &str = "markup-raw-block";
const LINK: &str = "markup-link-url";
const ATTR: &str = "attribute";
const PUNCT: &str = "punctuation-special";
const LABEL: &str = "label";
const COMMENT: &str = "comment";

/// Highlight `src` as `md`, returning `<span class="{prefix}{scope}">` markup with HTML-escaped text, for splicing inside a `<code>` element.
pub fn highlight_md(src: &str, prefix: &str) -> String {
    let options = Options::default();
    let src = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut spans: Vec<(usize, usize, &'static str)> = Vec::new();
    let parsed = parse_source(&src, &options, TraceLevel::Full, SpanMode::All);
    if parsed.frontmatter_len > 0 { style_frontmatter(&src[..parsed.frontmatter_len], &mut spans); }
    let map = LineMap::new(&src);
    let mut prefixes = parsed.trace.content_starts.clone();
    for r in &parsed.trace.syntax {
        let offset = map.starts[r.line];
        let end = r.end.min(map.lines[r.line].len());
        spans.push((offset + r.start, offset + end, scope_class(r.scope)));
        // A footnote label has its own style, even though it precedes the paragraph.
        prefixes[r.line] = prefixes[r.line].min(r.start);
    }
    for (i, n) in prefixes.into_iter().enumerate() {
        for (s, e) in punct_runs(&map.lines[i][..n]) { spans.push((map.starts[i] + s, map.starts[i] + e, PUNCT)); }
    }
    let ctx = InlineContext::new(&options, &parsed.link_defs, &parsed.footnote_defs);
    for unit in map.units(&parsed.trace) { scan_unit(&src, &unit, &ctx, &mut spans); }
    for (s, e) in map.html_ranges(&parsed.trace) {
        let slice = &src[s..e];
        let mut at = 0;
        while let Some(c) = slice[at..].find("<!--") {
            let cs = at + c;
            let ce = comment_end(&slice[cs..]).map_or(slice.len(), |n| cs + n);
            spans.push((s + cs, s + ce, COMMENT));
            at = ce;
        }
    }
    for span in &parsed.trace.spans {
        match span.data {
            BlockData::Heading { .. } | BlockData::PanelTitle { .. } => {
                let last = span.end.min(map.lines.len()).saturating_sub(1);
                spans.push((map.starts[span.start], map.line_end(last), HEADING));
            }
            BlockData::LinkRef => { for i in span.start..span.end.min(map.lines.len()) { spans.push((map.starts[i], map.line_end(i), LINK)); } }
            _ => {}
        }
    }
    render_spans(&src, spans, prefix)
}

fn scope_class(scope: SyntaxScope) -> &'static str {
    match scope { SyntaxScope::Punct => PUNCT, SyntaxScope::Label => LABEL, SyntaxScope::Attr => ATTR, SyntaxScope::Link => LINK }
}

/// Non-whitespace runs within a known-syntax prefix (quote markers, bullets): the range is already classified, this only skips the indent.
fn punct_runs(prefix: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut run: Option<usize> = None;
    for (i, ch) in prefix.char_indices() {
        if ch.is_whitespace() { if let Some(s) = run.take() { out.push((s, i)); } } else if run.is_none() { run = Some(i); }
    }
    if let Some(s) = run { out.push((s, prefix.len())); }
    out
}

/// Scan one inline unit - `segments` joined with `\n`, exactly the text the parser parsed - and map each node back to source coordinates, splitting those that cross a segment boundary so syntax bytes stay outside.
fn scan_unit(src: &str, segments: &[(usize, usize)], ctx: &InlineContext<'_>, spans: &mut Vec<(usize, usize, &'static str)>) {
    use InlineData as D;
    if segments.is_empty() { return; }
    let (text, umap) = UnitMap::new(src, segments);
    let mut style = |range: Range<usize>, scope| spans.extend(umap.split_range(range.start, range.end).map(|range| (range.start, range.end, scope)));
    for node in inline_nodes(&text, ctx) {
        match &node.data {
            D::Emph => style(node.range, EM),
            D::Strong => style(node.range, BOLD),
            D::Strike => style(node.range, STRIKE),
            D::Highlight => style(node.range, HILITE),
            D::Code { .. } => style(node.range, RAW),
            D::Link { .. } | D::Image { .. } => style(node.target(), LINK),
            D::Autolink { .. } | D::Xref { .. } | D::FootnoteRef { .. } => style(node.range, LINK),
            D::Attrs { .. } | D::Template(_) => style(node.range, ATTR),
            D::Comment => style(node.range, COMMENT),
            D::Raw { format, .. } => {
                let brace = node.range.end - format.len() - "{=}".len();
                style(node.range.start..brace, RAW);
                style(brace..node.range.end, ATTR);
            }
            D::Text | D::Span | D::Footnote | D::Superscript | D::Subscript | D::Math { .. } | D::Html => {}
        }
    }
}

/// `---` fences as punctuation, `key:` heads as attribute, values plain.
fn style_frontmatter(fm: &str, spans: &mut Vec<(usize, usize, &'static str)>) {
    let mut off = 0;
    for line in fm.lines() {
        let t = line.trim();
        if t.chars().all(|c| c == '-') && t.len() >= 3 { spans.push((off, off + line.len(), PUNCT)); }
        else if let Some(colon) = line.find(':') { spans.push((off, off + colon + 1, ATTR)); }
        off += line.len() + 1;
    }
}
/// Emit `text` with the styled ranges as nested spans, HTML-escaped. Ranges must nest or be disjoint; a range that partially overlaps an open one is dropped.
fn render_spans(text: &str, mut spans: Vec<(usize, usize, &'static str)>, prefix: &str) -> String {
    spans.retain(|&(s, e, _)| s < e && e <= text.len() && text.is_char_boundary(s) && text.is_char_boundary(e));
    spans.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    spans.dedup();
    let mut out = String::with_capacity(text.len() + spans.len() * 32);
    let mut stack: Vec<usize> = Vec::new();
    let mut pos = 0;
    let mut i = 0;
    loop {
        let next_close = stack.last().copied();
        match spans.get(i).map(|s| s.0) {
            Some(o) if next_close.is_none_or(|c| o < c) => {
                if let Some(c) = next_close && spans[i].1 > c {
                    i += 1; // partial overlap: drop
                    continue;
                }
                escape_into(&text[pos..o], &mut out);
                out.push_str("<span class=\"");
                out.push_str(prefix);
                out.push_str(spans[i].2);
                out.push_str("\">");
                stack.push(spans[i].1);
                pos = o;
                i += 1;
            }
            _ => match next_close {
                Some(c) => {
                    escape_into(&text[pos..c], &mut out);
                    out.push_str("</span>");
                    stack.pop();
                    pos = c;
                }
                None => { escape_into(&text[pos..], &mut out); break; }
            },
        }
    }
    out
}

fn escape_into(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch { '&' => out.push_str("&amp;"), '<' => out.push_str("&lt;"), '>' => out.push_str("&gt;"), _ => out.push(ch) }
    }
}
