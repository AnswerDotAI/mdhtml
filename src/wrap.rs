use crate::Options;
use crate::block::{Region, SpanMode, TraceLevel, html_tag_name, one_paragraph, parse_source};
use crate::inline::{InlineContext, InlineData, inline_nodes};
use std::mem;
use std::ops::Range;

/// Reflow paragraph source without changing non-prose blocks. `None` unwraps each paragraph; a width counts its Markdown container prefix.
pub fn wrap_md(src: &str, width: Option<usize>) -> String {
    assert!(width.is_none_or(|n| n > 0), "width must be positive");
    let crlf = src.contains("\r\n");
    let source = src.replace("\r\n", "\n").replace('\r', "\n");
    let options = Options::default();
    let parsed = parse_source(&source, &options, TraceLevel::Full, SpanMode::None);
    let ctx = InlineContext::new(&options, &parsed.link_defs, &parsed.footnote_defs);
    let trailing_newline = source.ends_with('\n');
    let mut lines: Vec<String> = source.split_terminator('\n').map(str::to_string).collect();
    for region in parsed.trace.regions.into_iter().rev() {
        let Region::Paragraph { start, end, prefix } = region else { continue; };
        let contents: Vec<&str> = (start..end).map(|line| &lines[line][parsed.trace.content_starts[line]..]).collect();
        if contents.iter().any(|line| html_tag_name(line.trim_start()).is_some()) { continue; }
        let first_prefix = lines[start][..parsed.trace.content_starts[start]].to_string();
        let Some(wrapped) = reflow(&contents, &first_prefix, &prefix, width, &ctx) else { continue };
        lines.splice(start..end, wrapped.iter().enumerate().map(|(i, line)| format!("{}{line}", if i == 0 { &first_prefix } else { &prefix })));
    }
    let mut out = lines.join("\n");
    if trailing_newline { out.push('\n') }
    if crlf { out = out.replace('\n', "\r\n") }
    out
}

/// The paragraph's new lines, without their prefixes, or `None` if they would no longer read as one paragraph.
fn reflow(contents: &[&str], first_prefix: &str, prefix: &str, width: Option<usize>, ctx: &InlineContext<'_>) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut segment = String::new();
    for (i, content) in contents.iter().enumerate() {
        if !segment.is_empty() { segment.push('\n') }
        let content = content.trim_matches([' ', '\t']);
        segment.push_str(content);
        if content.ends_with('\\') || i + 1 == contents.len() {
            wrap_words(&words(&mem::take(&mut segment), ctx), first_prefix, prefix, width, ctx.options, &mut out);
        }
    }
    one_paragraph(&out.join("\n"), ctx.options).then_some(out)
}

fn words(src: &str, ctx: &InlineContext<'_>) -> Vec<String> {
    // A link stays whole. A reference link can break in its label, like other text.
    let mut protected: Vec<Range<usize>> = inline_nodes(src, ctx).into_iter().filter_map(|node| match node.data {
        InlineData::Text | InlineData::Html => None,
        InlineData::Link { url_range: None, .. } | InlineData::Image { url_range: None, .. } => Some(node.target()),
        InlineData::Link { .. } | InlineData::Image { .. } => Some(node.range), _ => node.content.is_none().then_some(node.range)
    }).collect();
    protected.sort_by_key(|range| range.start);
    let mut words = Vec::new();
    let mut word = String::new();
    let mut range = 0;
    for (i, ch) in src.char_indices() {
        while range < protected.len() && protected[range].end <= i { range += 1 }
        let protected = range < protected.len() && protected[range].start <= i;
        if wrap_space(ch) && !protected { if !word.is_empty() { words.push(mem::take(&mut word)); } } else { word.push(if wrap_space(ch) { ' ' } else { ch }); }
    }
    if !word.is_empty() { words.push(word) }
    words
}

fn wrap_space(ch: char) -> bool { matches!(ch, ' ' | '\t' | '\n') }

/// Append `words` to `out` as lines, breaking only where the paragraph carries on.
fn wrap_words(words: &[String], first_prefix: &str, prefix: &str, width: Option<usize>, options: &Options, out: &mut Vec<String>) {
    let mut start = 0;
    while start < words.len() {
        let line_prefix = if out.is_empty() { first_prefix } else { prefix };
        let mut end = line_end(words, start, line_prefix, width);
        while end < words.len() {
            let next = words[end..line_end(words, end, prefix, width)].join(" ");
            // A line that ends in a backslash is a hard break.
            if !words[end - 1].ends_with('\\') && one_paragraph(&format!("{}\n{next}", words[start..end].join(" ")), options) { break; }
            end += 1;
        }
        out.push(words[start..end].join(" "));
        start = end;
    }
}

/// The end of the words from `start` that fit on one line.
fn line_end(words: &[String], start: usize, prefix: &str, width: Option<usize>) -> usize {
    let Some(width) = width else { return words.len() };
    let mut col = display_width(prefix) + display_width(&words[start]);
    let fits = |word: &&String| { col += 1 + display_width(word); col <= width };
    start + 1 + words[start + 1..].iter().take_while(fits).count()
}

fn display_width(src: &str) -> usize {
    let mut col = 0;
    for ch in src.chars() { col = if ch == '\t' { col + 4 - col % 4 } else { col + 1 } }
    col
}
