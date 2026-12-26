//! Preserve a leading fenced YAML-style mapping header as document metadata.
//!
//! A header starts with `---` and closes with `---` or `...`. Its first nonblank, noncomment line must have a nonempty mapping key followed by a colon and whitespace or end of line. The remaining payload is opaque:
//! this recognizer does not validate YAML. An unclosed header or a block starting with prose stays ordinary content.
//!
//! Flat metadata exposes simple unindented keys: an ASCII alphanumeric or `_`, followed by alphanumerics, `_`, `-`, `.`, or spaces. Values remain strings with one matching pair of surrounding quotes stripped. Other entries remain in the preserved header without joining the flat view.

/// Byte length of a leading frontmatter block including the closing fence's newline, or `None` when absent.
pub fn extent(src: &str) -> Option<usize> { scan_extent(src).map(|e| e.body_start) }

/// Flat `meta` pairs from a leading frontmatter block in source order, or empty when absent.
pub fn meta(src: &str) -> Vec<(String, String)> { scan_extent(src).map_or_else(Vec::new, |e| parse_meta(&src[e.payload_start..e.payload_end])) }

/// The recognized YAML payload without fences and the remaining document. Without frontmatter, returns an empty payload and the original source.
pub fn split(src: &str) -> (&str, &str) { scan_extent(src).map_or(("", src), |e| (&src[e.payload_start..e.payload_end], &src[e.body_start..])) }

struct Extent { payload_start: usize, payload_end: usize, body_start: usize }

fn next_line(src: &str, start: usize) -> Option<(&str, usize)> {
    if start >= src.len() { return None; }
    let rest = &src.as_bytes()[start..];
    let end = match rest.iter().position(|&b| b == b'\n' || b == b'\r') {
        Some(i) if rest[i] == b'\r' && rest.get(i + 1) == Some(&b'\n') => start + i + 2, Some(i) => start + i + 1, None => src.len()
    };
    Some((&src[start..end], end))
}

fn scan_extent(src: &str) -> Option<Extent> {
    let (first, mut pos) = next_line(src, 0)?;
    if first.trim_end() != "---" { return None; }
    let payload_start = pos;
    let mut mapping = false;
    while let Some((line, next)) = next_line(src, pos) {
        let payload_end = pos;
        pos = next;
        let t = line.trim_end();
        if t == "---" || t == "..." { return mapping.then_some(Extent { payload_start, payload_end, body_start: pos }); }
        let t = t.trim();
        if t.is_empty() || t.starts_with('#') { continue; }
        if !mapping {
            mapping_pair(t)?;
            mapping = true;
        }
    }
    None
}

fn parse_meta(payload: &str) -> Vec<(String, String)> {
    let mut meta = Vec::new();
    let mut pos = 0;
    while let Some((line, next)) = next_line(payload, pos) {
        pos = next;
        if line.starts_with([' ', '\t']) { continue; }
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') { continue; }
        if let Some((k, v)) = mapping_pair(t) && well_shaped_key(k) { meta.push((k.to_string(), unquote(v).to_string())); }
    }
    meta
}

fn mapping_pair(line: &str) -> Option<(&str, &str)> {
    let colon = line.char_indices().find(|&(i, c)| c == ':' && line[i + 1..].chars().next().is_none_or(char::is_whitespace))?.0;
    let key = line[..colon].trim_end();
    if key.is_empty() { return None; }
    Some((key, line[colon + 1..].trim()))
}

fn well_shaped_key(k: &str) -> bool {
    let mut chars = k.chars();
    match chars.next() { Some(c) if c.is_ascii_alphanumeric() || c == '_' => {} _ => return false }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
}

fn unquote(v: &str) -> &str {
    let b = v.as_bytes();
    if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] { &v[1..v.len() - 1] } else { v }
}
