use crate::ast::Attr;
use crate::entity::{decode_entities, decode_escaped};

pub fn parse_attr_line(line: &str) -> Option<Attr> {
    let t = line.trim();
    if !(t.starts_with("{:") && t.ends_with('}')) { return None; }
    Some(parse_attrs_body(&t[2..t.len() - 1]))
}

/// The byte range of the trailing attr group `strip_trailing_attr` would consume from `src`, if its end-trimmed tail parses as one.
pub fn trailing_attr_span(src: &str) -> Option<(usize, usize)> {
    let trimmed = src.trim_end();
    if !trimmed.ends_with('}') { return None; }
    let open = last_attr_open(trimmed)?;
    let body = &trimmed[open + 1..trimmed.len() - 1];
    let (body, had_colon) = match body.strip_prefix(':') { Some(rest) => (rest.trim(), true), None => (body.trim(), false) };
    looks_like_attrs(body, had_colon).then_some((open, trimmed.len()))
}

pub fn strip_trailing_attr(src: &str) -> (String, Attr) {
    let Some((open, end)) = trailing_attr_span(src) else { return (src.trim().to_string(), Attr::default()) };
    let trimmed = &src[..end];
    let body = &trimmed[open + 1..trimmed.len() - 1];
    let body = body.strip_prefix(':').unwrap_or(body).trim();
    (trimmed[..open].trim_end().to_string(), parse_attrs_body(body))
}

/// Offset of the first unescaped, unquoted `}` in `s`, or `Some(s.len())` if none (when `s` ends cleanly outside quotes/escapes).
fn scan_attr_end(s: &str) -> Option<usize> {
    let (mut esc, mut quote) = (false, None);
    for (i, ch) in s.char_indices() {
        if esc { esc = false; continue; }
        if ch == '\\' { esc = true; continue; }
        if let Some(q) = quote { if ch == q { quote = None; } continue; }
        if ch == '\'' || ch == '"' { quote = Some(ch); } else if ch == '}' { return Some(i); }
    }
    (!esc && quote.is_none()).then_some(s.len())
}

pub fn parse_braced_attr(src: &str) -> Option<(Attr, usize)> {
    let rest = src.strip_prefix('{')?;
    let end = scan_attr_end(rest).filter(|&end| end < rest.len())?;
    let (body, had_colon) = match rest[..end].strip_prefix(':') { Some(r) => (r.trim(), true), None => (rest[..end].trim(), false) };
    looks_like_attrs(body, had_colon).then(|| (parse_attrs_body(body), end + 2))
}

/// A leading Pandoc-style raw attribute `{=format}`: the name is one or more ASCII alphanumerics, `-`, or `_`. Returns the name and bytes consumed.
pub fn raw_attr(src: &str) -> Option<(&str, usize)> {
    let rest = src.strip_prefix("{=")?;
    let end = rest.find('}')?;
    let name = &rest[..end];
    let ok = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then_some((name, end + 3))
}

/// The bare-word-braces active-code form `{lang}`: the whole (trimmed) info string is one braced ASCII-alphanumeric word, Quarto-style. `{.lang}` classes, `{=fmt}` raw fences, and any extra attrs are not this form.
pub fn script_fence_lang(info: &str) -> Option<&str> {
    let name = info.strip_prefix('{')?.strip_suffix('}')?;
    let ok = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric());
    ok.then_some(name)
}

pub fn parse_span_ial(src: &str) -> Option<(Attr, usize)> {
    let rest = src.strip_prefix("{:")?;
    let end = scan_attr_end(rest).filter(|&end| end < rest.len())?;
    Some((parse_attrs_body(&rest[..end]), end + 3))
}

pub fn parse_attrs_body(body: &str) -> Attr {
    let mut out = Attr::default();
    for token in attr_tokens(body) {
        if token.starts_with('#') || token.starts_with('.') { parse_compact_attr_token(&token, &mut out); }
        else if let Some(pos) = token.find('=') {
            let key = token[..pos].trim();
            if key.is_empty() { continue; }
            let val = decode_entities(&unquote(&token[pos + 1..]));
            out.set_pair(key.to_string(), val);
        }
    }
    out
}

fn parse_compact_attr_token(token: &str, out: &mut Attr) {
    let mut marker = None;
    let mut start = 0usize;
    let mut escaped = false;
    for (i, ch) in token.char_indices() {
        if escaped { escaped = false; continue; }
        if ch == '\\' { escaped = true; continue; }
        if ch == '#' || ch == '.' {
            if let Some(marker) = marker { push_compact_attr(marker, &token[start..i], out); }
            marker = Some(ch);
            start = i + ch.len_utf8();
        }
    }
    if let Some(marker) = marker { push_compact_attr(marker, &token[start..], out); }
}

fn push_compact_attr(marker: char, raw: &str, out: &mut Attr) {
    if raw.is_empty() { return; }
    let value = unescape_attr(raw);
    if marker == '#' { out.id = Some(value); } else { out.push_class(value); }
}

/// Language, attributes, and whether attribute syntax was recognized.
pub fn parse_fence_info(info: &str) -> (Option<String>, Attr, bool) {
    let info = info.trim();
    if info.is_empty() { return (None, Attr::default(), false); }
    if let Some((attr, _)) = parse_braced_attr(info) { let lang = attr.classes.first().cloned(); return (lang, attr, true); }
    let mut parts = info.splitn(2, char::is_whitespace);
    let token = parts.next().unwrap_or_default().trim().trim_matches('`');
    let rest = parts.next().unwrap_or_default().trim();
    if token.starts_with(['.', '#']) && let Some(dot_attr) = parse_dot_fence(token, rest) {
        let lang = dot_attr.classes.first().cloned();
        return (lang, dot_attr, true);
    }
    let lang = decode_escaped(token);
    let mut attr = Attr::default();
    let mut has_attrs = false;
    if let Some((a, _)) = parse_braced_attr(rest) {
        if !lang.is_empty() { attr.push_class(lang.clone()); }
        attr.merge(&a);
        has_attrs = true;
    }
    ((!lang.is_empty()).then_some(lang), attr, has_attrs)
}

fn parse_dot_fence(token: &str, rest: &str) -> Option<Attr> {
    let mut attr = Attr::default();
    if let Some(brace) = token.find('{') {
        if brace > 0 { attr.merge(&parse_dot_token(&token[..brace])?); }
        let (a, n) = parse_braced_attr(&token[brace..])?;
        if !token[brace + n..].trim().is_empty() { return None; }
        attr.merge(&a);
    } else { attr = parse_dot_token(token)?; }
    let rest = if let Some((a, n)) = parse_braced_attr(rest) { attr.merge(&a); rest[n..].trim() } else { rest };
    rest.is_empty().then_some(attr)
}

fn parse_dot_token(token: &str) -> Option<Attr> {
    (scan_attr_end(token) == Some(token.len()) && looks_like_attrs(token, false)).then(|| parse_attrs_body(token))
}

pub fn normalize_label(s: &str) -> String { s.split_whitespace().collect::<Vec<_>>().join(" ").chars().flat_map(char::to_lowercase).collect() }

pub fn scan_link_label(src: &str) -> Option<(String, usize)> {
    let rest = src.strip_prefix('[')?;
    let mut label = String::new();
    let mut escaped = false;
    let mut len = 0usize;
    for (off, ch) in rest.char_indices() {
        if escaped {
            label.push(ch);
            escaped = false;
            len += 1;
            if len > 999 { return None; }
            continue;
        }
        match ch {
            '\\' => {
                label.push(ch);
                escaped = true;
                len += 1;
            }
            '[' => return None,
            ']' => return Some((label, off + 2)),
            _ => {
                label.push(ch);
                len += 1;
            }
        }
        if len > 999 { return None; }
    }
    None
}

pub fn valid_link_label(label: &str, allow_empty: bool) -> bool {
    let mut escaped = false;
    let mut len = 0usize;
    let mut has_nonspace = false;
    for ch in label.chars() {
        if escaped {
            escaped = false;
            has_nonspace |= !ch.is_whitespace();
            len += 1;
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                has_nonspace = true;
                len += 1;
            }
            '[' | ']' => return false,
            _ => {
                has_nonspace |= !ch.is_whitespace();
                len += 1;
            }
        }
        if len > 999 { return false; }
    }
    allow_empty || has_nonspace
}

/// Byte offset of the `{` opening the trailing attr block: the rightmost `{` whose quote-aware scan closes exactly at the final `}`. Each `{` starts a candidate parse in its own quote state, so a stray quote in prose cannot hide the opener (#23), while a quoted `{`/`}` inside an attr value still cannot end the block. One pass simulates every candidate: candidates in the same quote state at the same position share a future, so three slots (rightmost per state) are enough, and a quote char swaps the plain slot with that quote's slot.
fn last_attr_open(s: &str) -> Option<usize> {
    let mut esc = false;
    let (mut plain, mut single, mut double): (Option<usize>, Option<usize>, Option<usize>) = (None, None, None);
    let mut result = None;
    for (i, ch) in s.char_indices() {
        if esc { esc = false; continue; }
        match ch {
            '\\' => esc = true,
            '\'' => (plain, single) = (single, plain),
            '"' => (plain, double) = (double, plain),
            '{' => plain = Some(i),
            '}' => {
                if i == s.len() - 1 { result = plain; }
                plain = None;
            }
            _ => {}
        }
    }
    result
}

fn looks_like_attrs(body: &str, had_colon: bool) -> bool {
    let b = body.trim();
    if b.is_empty() { return false; }
    if had_colon { return true; }
    b.starts_with('#') || b.starts_with('.') || b.split_whitespace().next().and_then(|t| t.find('=')).is_some_and(|pos| pos > 0)
}

fn attr_tokens(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    let mut quote = None;
    for ch in body.chars() {
        if esc {
            cur.push(ch);
            esc = false;
            continue;
        }
        if ch == '\\' {
            esc = true;
            cur.push(ch);
            continue;
        }
        if let Some(q) = quote {
            cur.push(ch);
            if ch == q { quote = None; }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            cur.push(ch);
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                out.push(cur.clone());
                cur.clear();
            }
        } else { cur.push(ch); }
    }
    if !cur.is_empty() { out.push(cur); }
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 {
        let b = s.as_bytes();
        if (b[0] == b'"' && b[s.len() - 1] == b'"') || (b[0] == b'\'' && b[s.len() - 1] == b'\'') { return unescape_attr(&s[1..s.len() - 1]); }
    }
    unescape_attr(s)
}

fn unescape_attr(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for ch in s.chars() {
        if esc {
            out.push(ch);
            esc = false;
        } else if ch == '\\' { esc = true; }
        else { out.push(ch); }
    }
    if esc { out.push('\\'); }
    out
}
