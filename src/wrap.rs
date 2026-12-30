use crate::Options;
use crate::block::{Region, SpanMode, TraceLevel, html_tag_name, is_md_phrasing_html_tag, one_paragraph, parse_source};
use crate::inline::{InlineContext, wrap_points};

/// Reflow paragraph source using the document's parse options. `None` unwraps paragraphs. A width counts the Markdown container prefix. Paragraphs with multiline code spans, link targets or inline math stay intact.
pub fn wrap_md(src: &str, width: Option<usize>, options: &Options) -> String {
    assert!(width.is_none_or(|n| n > 0), "width must be positive");
    let crlf = src.contains("\r\n");
    let source = src.replace("\r\n", "\n").replace('\r', "\n");
    let parsed = parse_source(&source, options, TraceLevel::Full, SpanMode::None);
    let ctx = InlineContext::new(options, &parsed.link_defs, &parsed.footnote_defs);
    let trailing_newline = source.ends_with('\n');
    let mut lines: Vec<String> = source.split_terminator('\n').map(str::to_string).collect();
    for region in parsed.trace.regions.into_iter().rev() {
        let Region::Paragraph { start, end, prefix } = region else { continue; };
        let contents: Vec<&str> = (start..end).map(|line| &lines[line][parsed.trace.content_starts[line]..]).collect();
        if contents.iter().filter_map(|line| html_tag_name(line.trim_start())).any(|tag| !is_md_phrasing_html_tag(&tag)) { continue; }
        let first_prefix = lines[start][..parsed.trace.content_starts[start]].to_string();
        let Some(wrapped) = reflow(&contents.join("\n"), &first_prefix, &prefix, width, &ctx) else { continue };
        lines.splice(start..end, wrapped.iter().enumerate().map(|(i, line)| format!("{}{line}", if i == 0 { &first_prefix } else { &prefix })));
    }
    let mut out = lines.join("\n");
    if trailing_newline { out.push('\n') }
    if crlf { out = out.replace('\n', "\r\n") }
    out
}

/// Leave a paragraph alone if a protected atom spans lines or the new breaks would change its structure.
fn reflow(src: &str, first_prefix: &str, prefix: &str, width: Option<usize>, ctx: &InlineContext<'_>) -> Option<Vec<String>> {
    let text = wrap_points(src, ctx);
    let mut out = Vec::new();
    let mut words = Vec::new();
    let mut start = 0;
    for (i, space) in src.match_indices([' ', '\t', '\n']) {
        if !text[i] { if space == "\n" { return None; } continue; }
        if start < i { words.push(&src[start..i]); }
        if space == "\n" && src[..i].ends_with('\\') {
            wrap_words(&words, first_prefix, prefix, width, ctx.options, &mut out);
            words.clear();
        }
        start = i + 1;
    }
    if start < src.len() { words.push(&src[start..]); }
    wrap_words(&words, first_prefix, prefix, width, ctx.options, &mut out);
    one_paragraph(&out.join("\n"), ctx.options).then_some(out)
}

/// Append `words` to `out` as lines, breaking only where the paragraph carries on.
fn wrap_words(words: &[&str], first_prefix: &str, prefix: &str, width: Option<usize>, options: &Options, out: &mut Vec<String>) {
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
fn line_end(words: &[&str], start: usize, prefix: &str, width: Option<usize>) -> usize {
    let Some(width) = width else { return words.len() };
    let mut col = advance(advance(0, prefix), words[start]);
    start + 1 + words[start + 1..].iter().take_while(|word| { col = advance(col + 1, word); col <= width }).count()
}

fn advance(mut col: usize, src: &str) -> usize { for ch in src.chars() { col = if ch == '\t' { crate::line::next_tab(col) } else { col + 1 } } col }
