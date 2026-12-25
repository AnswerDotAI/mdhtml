//! MediaWiki source parsing into the shared MDHTML document model.

use crate::Document;

pub fn parse(src: &str) -> Document { document::parse(src) }

pub fn wiki2mdhtml(src: &str) -> String { crate::render(&parse(src)) }

pub fn wiki2md(src: &str) -> String { crate::render_md(&parse(src)) }

fn html_list_item(line: &str) -> Option<&str> {
    let line = line.trim();
    if !starts_tag(line, "li") { return None; }
    let start = line.find('>')? + 1;
    let body = line[start..].trim();
    Some(strip_suffix_ascii_case(body, "</li>").or_else(|| strip_suffix_ascii_case(body, "<li>")).map_or(body, str::trim_end))
}

fn raw_block_end(lines: &[&str], start: usize) -> Option<usize> {
    let line = lines[start].trim_start();
    if let Some(name) = ["div", "center", "table"].into_iter().find(|n| starts_tag(line, n)) {
        let mut depth = 0isize;
        for (off, line) in lines[start..].iter().enumerate() {
            let mut rest = *line;
            while let Some(at) = rest.find('<') {
                rest = &rest[at..];
                if starts_tag(rest, name) {
                    let end = rest.find('>');
                    if !end.is_some_and(|e| rest[..=e].trim_end().ends_with("/>")) { depth += 1; }
                    rest = &rest[end.map_or(rest.len(), |e| e + 1)..];
                } else if rest.strip_prefix("</").is_some_and(|s| starts_ascii_case(s, name) && tag_boundary(s, name.len())) {
                    depth -= 1;
                    rest = &rest[name.len() + 2..];
                } else { rest = &rest[1..]; }
            }
            if depth <= 0 { return Some(start + off); }
        }
        return Some(lines.len() - 1);
    }
    let name = ["gallery", "imagemap", "timeline", "syntaxhighlight", "source"].into_iter().find(|n| starts_tag(line, n))?;
    if line.find('>').is_some_and(|e| line[..=e].trim_end().ends_with("/>")) { return Some(start); }
    let close = format!("</{name}>");
    Some(lines[start..].iter().position(|l| find_ascii_case(l, &close).is_some()).map_or(lines.len() - 1, |off| start + off))
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim();
    let open = trimmed.bytes().take_while(|&byte| byte == b'=').count();
    let close = trimmed.bytes().rev().take_while(|&byte| byte == b'=').count();
    (open > 0 && open == close && open <= 6 && trimmed.len() > open * 2).then(|| (open, &trimmed[open..trimmed.len() - close]))
}

fn cell_attr(cell: &str) -> bool { balanced(cell, 0, "|").is_some_and(|at| cell[..at].contains('=')) }

fn structural_template(text: &str) -> bool { text.contains("{{!") || text.contains("{{pipe") }

fn balanced(src: &str, start: usize, close: &str) -> Option<usize> {
    let mut nesting = Nesting::default();
    let mut at = start;
    while at < src.len() {
        let rest = &src[at..];
        if nesting.top() && rest.starts_with(close) { return Some(at); }
        at += nesting.advance(rest)?;
    }
    None
}

fn split_top<'a>(src: &'a str, separator: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(at) = balanced(src, start, separator) {
        out.push(&src[start..at]);
        start = at + separator.len();
    }
    out.push(&src[start..]);
    out
}

#[derive(Default)]
struct Nesting { braces: Vec<usize>, links: usize }

impl Nesting {
    fn top(&self) -> bool { self.braces.is_empty() && self.links == 0 }

    fn advance(&mut self, rest: &str) -> Option<usize> {
        if rest.starts_with("{{{") { self.braces.push(3); Some(3) }
        else if rest.starts_with("{{") {
            self.braces.push(2);
            Some(2)
        } else if self.braces.last().is_some_and(|&width| rest.starts_with(&"}".repeat(width))) {
            Some(self.braces.pop().unwrap())
        } else if rest.starts_with("[[") { self.links += 1; Some(2) }
        else if rest.starts_with("]]") && self.links > 0 { self.links -= 1; Some(2) }
        else { Some(rest.chars().next()?.len_utf8()) }
    }
}

fn named_arg(arg: &str) -> (Option<&str>, &str) {
    match balanced(arg, 0, "=") { Some(at) if !arg[..at].trim().is_empty() => (Some(arg[..at].trim()), &arg[at + 1..]), _ => (None, arg) }
}

fn link_target(target: &str) -> String {
    let target = if target.contains("://") || target.starts_with("mailto:") || target.starts_with('#') { target.to_string() }
    else { format!("./{}", target.replace(' ', "_")) };
    target.replace('(', "%28").replace(')', "%29").replace(' ', "%20")
}

fn behavior_switch(src: &str) -> Option<usize> {
    let rest = src.strip_prefix("__")?;
    let name = &rest[..rest.find("__")?];
    (name.starts_with(|ch: char| ch.is_ascii_uppercase()) && name.chars().all(|ch| ch.is_ascii_uppercase() || ch == '_')).then_some(name.len() + 4)
}

fn starts_tag(src: &str, name: &str) -> bool { src.strip_prefix('<').is_some_and(|src| starts_ascii_case(src, name) && tag_boundary(src, name.len())) }

fn tag_boundary(src: &str, at: usize) -> bool { src.as_bytes().get(at).is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>')) }

fn tagged_len(src: &str, tag: &str) -> Option<usize> {
    let open = src.find('>')?;
    if src[..=open].trim_end().ends_with("/>") { return Some(open + 1); }
    let close = format!("</{tag}>");
    find_ascii_case(&src[open + 1..], &close).map(|end| open + 1 + end + close.len())
}

fn find_ascii_case(src: &str, needle: &str) -> Option<usize> {
    src.as_bytes().windows(needle.len()).position(|part| part.eq_ignore_ascii_case(needle.as_bytes()))
}

fn starts_ascii_case(src: &str, prefix: &str) -> bool { src.as_bytes().get(..prefix.len()).is_some_and(|part| part.eq_ignore_ascii_case(prefix.as_bytes())) }

fn strip_suffix_ascii_case<'a>(src: &'a str, suffix: &str) -> Option<&'a str> {
    let cut = src.len().checked_sub(suffix.len())?;
    src.as_bytes()[cut..].eq_ignore_ascii_case(suffix.as_bytes()).then(|| &src[..cut])
}

mod document {
    use super::*;
    use crate::ast::TableEntry;
    use crate::{Align, Attr, Block, DefinitionItem, DefinitionTerm, Footnote, Inline, ListItem, Operation, OperationArg, TableCellData, TableRowData, entity};
    use std::iter::Peekable;

    pub fn parse(src: &str) -> Document {
        let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
        let lines = logical_lines(&normalized);
        let (mut blocks, mut para, mut notes, mut at) = (Vec::new(), Vec::new(), Vec::new(), 0);
        while at < lines.len() {
            let (line, trimmed) = (lines[at], lines[at].trim());
            if trimmed.is_empty() {
                flush_para(&mut blocks, &mut para, &mut notes);
                at += 1;
            } else if trimmed.starts_with("{|") {
                flush_para(&mut blocks, &mut para, &mut notes);
                let Some(end) = lines[at..].iter().position(|l| l.trim_start().starts_with("|}")) else { blocks.push(raw(&lines[at..].join("\n"))); break; };
                let (table, known) = (&lines[at..=at + end], notes.len());
                blocks.push(table_block(table, &mut notes).unwrap_or_else(|| {
                    notes.truncate(known);
                    paragraph(inlines(&table.join("\n"), &mut notes))
                }));
                at += end + 1;
            } else if let Some((name, attrs, open, false)) = html_open(trimmed) && name == "blockquote" {
                flush_para(&mut blocks, &mut para, &mut notes);
                let (block, next) = blockquote(&lines, at, attrs, open, &mut notes);
                blocks.push(block);
                at = next;
            } else if let Some(end) = raw_block_end(&lines, at) {
                flush_para(&mut blocks, &mut para, &mut notes);
                blocks.push(raw(&lines[at..=end].join("\n")));
                at = end + 1;
            } else if let Some((level, text)) = heading(line) {
                flush_para(&mut blocks, &mut para, &mut notes);
                blocks.push(Block::Heading { level: level as u8, attrs: Attr::default(), children: inlines(text.trim(), &mut notes), number: None });
                at += 1;
            } else if let Some(first) = html_list_item(line) {
                flush_para(&mut blocks, &mut para, &mut notes);
                let (mut items, mut next) = (Vec::new(), Some(first));
                while let Some(body) = next {
                    items.push(ListItem { attrs: Attr::default(), checked: None, blocks: vec![paragraph(inlines(body, &mut notes))] });
                    at += 1;
                    next = lines.get(at).and_then(|l| html_list_item(l));
                }
                blocks.push(Block::List { attrs: Attr::default(), ordered: false, start: 1, tight: true, items });
            } else if line.starts_with(' ') {
                flush_para(&mut blocks, &mut para, &mut notes);
                let start = at;
                while lines.get(at + 1).is_some_and(|l| l.starts_with(' ')) { at += 1; }
                let text = lines[start..=at].iter().map(|l| &l[1..]).collect::<Vec<_>>().join("\n");
                blocks.push(Block::CodeBlock { attrs: Attr::default(), lang: None, text });
                at += 1;
            } else if list_prefix(line).is_some() {
                flush_para(&mut blocks, &mut para, &mut notes);
                let start = at;
                while lines.get(at).is_some_and(|l| list_prefix(l).is_some()) { at += 1; }
                blocks.extend(list_blocks(&lines[start..at], &mut notes));
            } else if trimmed.len() >= 4 && trimmed.bytes().all(|b| b == b'-') {
                flush_para(&mut blocks, &mut para, &mut notes);
                blocks.push(Block::ThematicBreak { attrs: Attr::default() });
                at += 1;
            } else {
                para.push(line);
                at += 1;
            }
        }
        flush_para(&mut blocks, &mut para, &mut notes);
        Document { blocks, footnotes: notes, ..Document::default() }
    }

    fn paragraph(children: Vec<Inline>) -> Block { Block::Paragraph { attrs: Attr::default(), children } }

    fn logical_lines(src: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut start = 0;
        let mut at = 0;
        while at < src.len() {
            let rest = &src[at..];
            let protected = if rest.starts_with("<!--") { rest.find("-->").map(|end| end + 3) }
            else if starts_tag(rest, "ref") { Some(tagged_len(rest, "ref").unwrap_or(rest.len())) }
            else if starts_tag(rest, "math") { tagged_len(rest, "math") }
            else if starts_tag(rest, "nowiki") { tagged_len(rest, "nowiki") }
            else if rest.starts_with("{{{") { balanced(rest, 3, "}}}").map(|end| end + 3) }
            else if rest.starts_with("{{") { balanced(rest, 2, "}}").map(|end| end + 2) }
            else if rest.starts_with("[[") { balanced(rest, 2, "]]").map(|end| end + 2) }
            else { None };
            if let Some(len) = protected { at += len; }
            else if rest.starts_with('\n') {
                out.push(&src[start..at]);
                at += 1;
                start = at;
            } else { at += rest.chars().next().unwrap().len_utf8(); }
        }
        if start < src.len() { out.push(&src[start..]) }
        out
    }

    fn raw(text: &str) -> Block { Block::Raw { format: "wikitext".into(), text: text.into() } }

    fn blockquote(lines: &[&str], at: usize, attrs: Attr, open: usize, notes: &mut Vec<Footnote>) -> (Block, usize) {
        let rest = &lines[at].trim()[open..];
        let (body, next) = if let Some(close) = find_ascii_case(rest, "</blockquote>") {
            if !rest[close + 13..].trim().is_empty() { return (raw(lines[at]), at + 1); }
            (vec![&rest[..close]], at + 1)
        } else if let Some((end, tail)) =
            lines[at + 1..].iter().enumerate().find_map(|(i, l)| strip_suffix_ascii_case(l.trim_end(), "</blockquote>").map(|t| (at + 1 + i, t))) {
                let mut body = vec![rest];
                body.extend_from_slice(&lines[at + 1..end]);
                body.push(tail);
                (body, end + 1)
            } else { return (raw(&lines[at..].join("\n")), lines.len()); };
        let (mut children, mut text) = (Vec::new(), Vec::new());
        for line in body.into_iter().chain([""]) {
            if line.trim().is_empty() {
                if !text.is_empty() {
                    children.push(paragraph(inlines(&text.join("\n"), notes)));
                    text.clear();
                }
            } else { text.push(line.strip_prefix(' ').unwrap_or(line)); }
        }
        (Block::BlockQuote { attrs, children }, next)
    }

    fn flush_para(blocks: &mut Vec<Block>, lines: &mut Vec<&str>, notes: &mut Vec<Footnote>) {
        if !lines.is_empty() {
            let children = inlines(&lines.join("\n"), notes);
            if let [Inline::Math { attrs, display: true, tex }] = children.as_slice() {
                blocks.push(Block::Math { attrs: attrs.clone(), tex: tex.clone(), number: None });
            } else { blocks.push(paragraph(children)); }
            lines.clear();
        }
    }

    fn list_prefix(line: &str) -> Option<&str> {
        let len = line.bytes().take_while(|byte| matches!(byte, b'*' | b'#' | b';' | b':')).count();
        (len > 0).then(|| &line[..len])
    }

    /// One list line: its run of markers, one for each level, and the text after them.
    struct WikiItem<'a> { markers: &'a [u8], body: &'a str }

    fn list_blocks(lines: &[&str], notes: &mut Vec<Footnote>) -> Vec<Block> {
        let items: Vec<_> = lines.iter().map(|line| {
            let prefix = list_prefix(line).unwrap();
            WikiItem { markers: prefix.as_bytes(), body: line[prefix.len()..].trim_start() }
        }).collect();
        list_level(&mut items.into_iter().peekable(), 0, notes)
    }

    /// The blocks of each item in a run with the same marker at `depth`. An item that skips levels has nested content but no text of its own.
    fn list_items<'a>(items: &mut Peekable<impl Iterator<Item = WikiItem<'a>>>, depth: usize, notes: &mut Vec<Footnote>) -> Vec<Vec<Block>> {
        let marker = items.peek().unwrap().markers[depth];
        let mut run = Vec::new();
        while items.peek().is_some_and(|item| item.markers.get(depth) == Some(&marker)) {
            let text = items.next_if(|item| item.markers.len() == depth + 1).map(|item| paragraph(inlines(item.body, notes)));
            run.push(text.into_iter().chain(list_level(items, depth + 1, notes)).collect());
        }
        run
    }

    fn list_level<'a>(items: &mut Peekable<impl Iterator<Item = WikiItem<'a>>>, depth: usize, notes: &mut Vec<Footnote>) -> Vec<Block> {
        let attrs = Attr::default;
        let mut blocks = Vec::new();
        while let Some(&marker) = items.peek().and_then(|item| item.markers.get(depth)) {
            blocks.push(match marker {
                b';' => {
                    let terms = vec![DefinitionTerm { attrs: attrs(), inlines: inlines(items.next().unwrap().body, notes) }];
                    let next = || items.next_if(|item| item.markers.len() == depth + 1 && item.markers[depth] == b':');
                    let definitions = std::iter::from_fn(next).map(|item| Block::prose(inlines(item.body, notes))).collect();
                    Block::DefinitionList { attrs: attrs(), items: vec![DefinitionItem { terms, definitions }] }
                }
                b':' => match items.peek().filter(|item| item.markers.len() == depth + 1).and_then(|item| display_math_parts(item.body)) {
                    Some((tex, suffix)) => { items.next(); Block::Math { attrs: attrs(), tex: format!("{tex}{suffix}"), number: None } }
                    None => Block::BlockQuote { attrs: attrs(), children: list_items(items, depth, notes).concat() },
                },
                _ => {
                    let items = list_items(items, depth, notes).into_iter().map(|blocks| ListItem { attrs: attrs(), checked: None, blocks }).collect();
                    Block::List { attrs: attrs(), ordered: marker == b'#', start: 1, tight: true, items }
                }
            });
        }
        blocks
    }

    fn display_math_parts(src: &str) -> Option<(&str, &str)> {
        if !starts_ascii_case(src, "<math") { return None; }
        let open = src.find('>')?;
        let end = find_ascii_case(&src[open + 1..], "</math>")? + open + 1;
        let suffix = &src[end + 7..];
        suffix.trim().chars().all(|ch| ch.is_ascii_punctuation()).then(|| (&src[open + 1..end], suffix))
    }

    fn table_block(lines: &[&str], notes: &mut Vec<Footnote>) -> Option<Block> {
        let attrs = lines.first()?.trim_start().strip_prefix("{|")?.trim();
        if !attrs.is_empty() && !attrs.split_whitespace().all(|part| part == "class=\"wikitable\"" || part == "class=wikitable") { return None; }
        let mut rows: Vec<(bool, Vec<Vec<Inline>>)> = Vec::new();
        let mut row: Option<(bool, Vec<Vec<Inline>>)> = None;
        let mut caption = Vec::new();
        for line in &lines[1..lines.len() - 1] {
            let line = line.trim_start();
            if let Some(rest) = line.strip_prefix("|-") {
                if !rest.trim().is_empty() { return None; }
                if let Some(row) = row.take() { rows.push(row) }
                continue;
            }
            if let Some(text) = line.strip_prefix("|+") {
                if !caption.is_empty() { return None; }
                caption = inlines(text.trim(), notes);
                continue;
            }
            let (head, text, separator) = if let Some(text) = line.strip_prefix('!') { (true, text, "!!") } else { (false, line.strip_prefix('|')?, "||") };
            if structural_template(text) { return None; }
            let mut cells = Vec::new();
            for cell in split_top(text, separator) {
                if cell_attr(cell) { return None; }
                cells.push(inlines(cell.trim(), notes));
            }
            if let Some((row_head, row_cells)) = &mut row {
                if *row_head != head { return None; }
                row_cells.extend(cells);
            } else { row = Some((head, cells)); }
        }
        if let Some(row) = row { rows.push(row) }
        let width = rows.first()?.1.len();
        if width == 0 || !rows[0].0 || rows.iter().any(|(_, cells)| cells.len() != width) { return None; }
        let make_row = |cells: Vec<Vec<Inline>>| TableRowData { attrs: Attr::default(),
            cells: cells.into_iter().map(|content| TableCellData { attrs: Attr::default(), align: Align::None, content: Block::prose(content) }).collect() };
        let head = vec![crate::ast::TableEntry::Row(make_row(rows.remove(0).1))];
        let rows = rows.into_iter().map(|(_, cells)| TableEntry::Row(make_row(cells))).collect();
        Some(Block::Table { attrs: if attrs.is_empty() { Attr::default() } else { Attr::with_class("wikitable") }, aligns: vec![Align::None; width], head, rows,
            foot: Vec::new(), caption, number: None })
    }

    fn push_text(items: &mut Vec<Inline>, text: &str) {
        if text.is_empty() { return; }
        let text = entity::decode_entities(text);
        for (at, part) in text.split('\n').enumerate() {
            if at > 0 { items.push(Inline::SoftBreak) }
            if part.is_empty() { continue; }
            if let Some(Inline::Text(current)) = items.last_mut() { current.push_str(part) } else { items.push(Inline::Text(part.to_string())) }
        }
    }

    fn inlines(src: &str, notes: &mut Vec<Footnote>) -> Vec<Inline> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < src.len() {
            let rest = &src[at..];
            at += construct(rest, &mut out, notes).unwrap_or_else(|| {
                let len = rest.char_indices().skip(1).find(|(_, ch)| matches!(ch, '<' | '{' | '[' | '\'' | '_')).map_or(rest.len(), |(at, _)| at);
                push_text(&mut out, &rest[..len]);
                len
            });
        }
        out
    }

    /// Append the construct that `src` starts with and return its length, or `None` for plain text. An unclosed construct takes all of `src`, as raw wikitext.
    fn construct(src: &str, out: &mut Vec<Inline>, notes: &mut Vec<Footnote>) -> Option<usize> {
        let raw = |out: &mut Vec<Inline>, format: &str, len| {
            out.push(Inline::Raw { format: format.into(), text: src[..len].into() });
            Some(len)
        };
        if src.starts_with("<!--") { return Some(src.find("-->").map_or(src.len(), |end| end + 3)); }
        if starts_tag(src, "ref") {
            let len = tagged_len(src, "ref").unwrap_or(src.len());
            let Some(reference) = reference(&src[..len], notes) else { return raw(out, "wikitext", len) };
            out.push(reference);
            return Some(len);
        }
        if starts_ascii_case(src, "<nowiki>") {
            let Some(end) = find_ascii_case(src, "</nowiki>") else { return raw(out, "wikitext", src.len()) };
            push_text(out, &src[8..end]);
            return Some(end + 9);
        }
        if starts_ascii_case(src, "<math") {
            let body = src.find('>').and_then(|open| find_ascii_case(&src[open + 1..], "</math>").map(|len| open + 1..open + 1 + len));
            let Some(body) = body else { return raw(out, "wikitext", src.len()) };
            let display = src[..body.start - 1].split_whitespace()
                .any(|part| matches!(part.to_ascii_lowercase().as_str(), "display=block" | "display='block'" | "display=\"block\""));
            out.push(Inline::Math { attrs: Attr::default(), display, tex: src[body.clone()].to_string() });
            return Some(body.end + 7);
        }
        for (open, close) in [("{{{", "}}}"), ("{{", "}}"), ("[[", "]]")] {
            if !src.starts_with(open) { continue; }
            let Some(end) = balanced(src, open.len(), close) else { return raw(out, "wikitext", src.len()) };
            let len = end + close.len();
            let (body, source) = (&src[open.len()..end], &src[..len]);
            out.push(match open {
                "{{{" => operation("parameter", body, source, notes), "{{" => operation("template", body, source, notes),
                _ => wikilink_node(body, source, notes)
            });
            return Some(len);
        }
        if src.starts_with('[') && ["http://", "https://", "mailto:"].iter().any(|prefix| src[1..].starts_with(prefix)) {
            let end = src.find(']')?;
            out.push(external_link_node(&src[1..end], notes));
            return Some(end + 1);
        }
        for quotes in ["'''''", "'''", "''"] {
            let Some(inner) = src.strip_prefix(quotes) else { continue };
            let end = inner.find(quotes)?;
            let attrs = Attr::default;
            let children = inlines(&inner[..end], notes);
            out.push(match quotes.len() {
                2 => Inline::Emph { attrs: attrs(), children }, 3 => Inline::Strong { attrs: attrs(), children },
                _ => Inline::Strong { attrs: attrs(), children: vec![Inline::Emph { attrs: attrs(), children }] }
            });
            return Some(end + 2 * quotes.len());
        }
        if let Some(len) = behavior_switch(src) {
            let mut attrs = Attr::default();
            attrs.set_pair("data-mediawiki-behavior", &src[2..len - 2]);
            out.push(Inline::Span { attrs, children: Vec::new() });
            return Some(len);
        }
        if !src.starts_with('<') { return None; }
        if let Some((item, len)) = html_inline(src, notes) { out.push(item); return Some(len); }
        raw(out, "html", src.find('>')? + 1)
    }

    fn html_inline(src: &str, notes: &mut Vec<Footnote>) -> Option<(Inline, usize)> {
        let (name, mut attrs, open, closed) = html_open(src)?;
        match name.as_str() {
            "br" if closed => Some((Inline::HardBreak, open)),
            "span" | "small" | "sup" | "sub" if !closed => {
                let (body, end) = html_body(src, &name, open)?;
                if name == "small" { attrs.push_class("small") }
                let children = inlines(body, notes);
                let item = match name.as_str() {
                    "span" | "small" => Inline::Span { attrs, children }, "sup" => Inline::Superscript { attrs, children },
                    "sub" => Inline::Subscript { attrs, children }, _ => unreachable!()
                };
                Some((item, end))
            }
            _ => None,
        }
    }

    fn html_body<'a>(src: &'a str, name: &str, open: usize) -> Option<(&'a str, usize)> {
        let close = format!("</{name}>");
        let mut depth = 1;
        let mut at = open;
        while at < src.len() {
            let next_open =
                find_ascii_case(&src[at..], &format!("<{name}")).map(|offset| at + offset).filter(|&offset| tag_boundary(src, offset + name.len() + 1));
            let next_close = find_ascii_case(&src[at..], &close).map(|offset| at + offset);
            match (next_open, next_close) {
                (_, None) => return None,
                (Some(open_at), Some(close_at)) if open_at < close_at => {
                    depth += 1;
                    at = src[open_at..].find('>')? + open_at + 1;
                }
                (_, Some(close_at)) => {
                    depth -= 1;
                    if depth == 0 { return Some((&src[open..close_at], close_at + close.len())); }
                    at = close_at + close.len();
                }
            }
        }
        None
    }

    fn html_open(src: &str) -> Option<(String, Attr, usize, bool)> {
        let rest = src.strip_prefix('<')?;
        let end = rest.find('>')?;
        let mut body = rest[..end].trim();
        if body.starts_with('/') || body.starts_with('!') || body.starts_with('?') { return None; }
        let closed = body.ends_with('/');
        if closed { body = body[..body.len() - 1].trim_end() }
        let name_end = body.find(char::is_whitespace).unwrap_or(body.len());
        let name = body[..name_end].to_ascii_lowercase();
        if name.is_empty() || !name.chars().all(|ch| ch.is_ascii_alphanumeric()) { return None; }
        let attrs = html_attrs(&body[name_end..])?;
        let closed = closed || name == "br";
        Some((name, attrs, end + 2, closed))
    }

    fn html_attrs(mut src: &str) -> Option<Attr> {
        let mut out = Attr::default();
        while !src.trim().is_empty() {
            src = src.trim_start();
            let key_end = src.find(|ch: char| ch.is_whitespace() || ch == '=').unwrap_or(src.len());
            let key = &src[..key_end];
            if key.is_empty() { return None; }
            src = src[key_end..].trim_start();
            let value;
            if let Some(rest) = src.strip_prefix('=') {
                src = rest.trim_start();
                if let Some(quote @ ('\'' | '"')) = src.chars().next() {
                    let body = &src[quote.len_utf8()..];
                    let end = body.find(quote)?;
                    value = &body[..end];
                    src = &body[end + quote.len_utf8()..];
                } else {
                    let end = src.find(char::is_whitespace).unwrap_or(src.len());
                    value = &src[..end];
                    src = &src[end..];
                }
            } else { value = ""; }
            out.set_pair(key.to_ascii_lowercase(), entity::decode_entities(value));
        }
        Some(out)
    }

    fn reference(source: &str, notes: &mut Vec<Footnote>) -> Option<Inline> {
        let open = source.find('>')?;
        let opening = &source[4..open];
        let self_closing = opening.trim_end().ends_with('/');
        let name = ref_name(opening.trim_end_matches('/').trim())?;
        if self_closing { return name.map(|label| Inline::FootnoteRef { label }); }
        let close = find_ascii_case(&source[open + 1..], "</ref>")? + open + 1;
        let body = &source[open + 1..close];
        let blocks = Block::prose(inlines(body, notes));
        let label = name.unwrap_or_else(|| format!("__note{}", notes.len() + 1));
        if !notes.iter().any(|note| note.label == label) { notes.push(Footnote { label: label.clone(), blocks }); }
        Some(Inline::FootnoteRef { label })
    }

    fn ref_name(mut attrs: &str) -> Option<Option<String>> {
        if attrs.is_empty() { return Some(None); }
        let mut name = None;
        while !attrs.is_empty() {
            attrs = attrs.trim_start();
            let end = attrs.find(|ch: char| ch.is_whitespace() || ch == '=').unwrap_or(attrs.len());
            let key = &attrs[..end];
            attrs = attrs[end..].trim_start();
            if !attrs.starts_with('=') || !key.eq_ignore_ascii_case("name") { return None; }
            attrs = attrs[1..].trim_start();
            let (value, rest) = if let Some(quote @ ('\'' | '"')) = attrs.chars().next() {
                let body = &attrs[quote.len_utf8()..];
                let end = body.find(quote)?;
                (&body[..end], &body[end + quote.len_utf8()..])
            } else { let end = attrs.find(char::is_whitespace).unwrap_or(attrs.len()); (&attrs[..end], &attrs[end..]) };
            if value.is_empty() || name.replace(value.to_string()).is_some() { return None; }
            attrs = rest;
        }
        Some(name)
    }

    fn strip_comments(src: &str) -> String {
        let mut out = String::new();
        let mut rest = src;
        while let Some(start) = rest.find("<!--") {
            out.push_str(&rest[..start]);
            let Some(end) = rest[start + 4..].find("-->") else { return out };
            rest = &rest[start + end + 7..];
        }
        out.push_str(rest);
        out.trim().to_string()
    }
    fn operation(kind: &str, body: &str, source: &str, notes: &mut Vec<Footnote>) -> Inline {
        let parts = split_top(body, "|");
        let head = strip_comments(parts[0]);
        let head = head.as_str();
        if kind == "template" && matches!(head.to_ascii_lowercase().as_str(), "!" | "!-" | "!!" | "pipe") {
            return Inline::Raw { format: "wikitext".into(), text: source.into() };
        }
        let (action, name, first) = if kind == "parameter" { ("parameter", head, None) }
        else if let Some(rest) = head.strip_prefix("#invoke:") { ("invoke", rest.trim(), None) }
        else if let Some(rest) = head.strip_prefix('#') {
            let (name, first) = rest.split_once(':').unwrap_or((rest, ""));
            ("function", name.trim(), (!first.is_empty()).then_some(first))
        } else { ("transclude", head, None) };
        let args = first.into_iter().chain(parts[1..].iter().copied()).map(|arg| {
            let (name, value) = named_arg(arg);
            OperationArg { name: name.map(str::to_string), content: Block::prose(inlines(value.trim(), notes)) }
        }).collect();
        Inline::Operation(Operation { syntax: "mediawiki".into(), action: action.into(), name: name.into(), args, content: None })
    }

    fn wikilink_node(body: &str, source: &str, notes: &mut Vec<Footnote>) -> Inline {
        let parts = split_top(body, "|");
        let target = parts[0].trim();
        let lower = target.to_ascii_lowercase();
        if lower.starts_with("category:") {
            let mut attrs = Attr::default();
            attrs.set_pair("data-mediawiki-category", parts.get(1).map_or("", |value| value.trim()));
            return Inline::Link { attrs, children: Vec::new(), url: link_target(target), title: None };
        }
        if lower.starts_with("file:") || lower.starts_with("image:") {
            let mut attrs = Attr::default();
            attrs.set_pair("data-mediawiki-source", source);
            let alt = if parts.len() > 1 { crate::plain(&inlines(parts[parts.len() - 1].trim(), &mut Vec::new())) } else { String::new() };
            return Inline::Image { attrs, alt, url: link_target(target), title: None };
        }
        let label = parts.last().copied().unwrap_or(target).trim();
        Inline::Link { attrs: Attr::default(), children: inlines(label, notes), url: link_target(target), title: None }
    }

    fn external_link_node(body: &str, notes: &mut Vec<Footnote>) -> Inline {
        let (url, label) = body.split_once(char::is_whitespace).unwrap_or((body, body));
        if label == url { Inline::Link { attrs: Attr::default(), children: vec![Inline::Text(url.into())], url: url.into(), title: None } }
        else { Inline::Link { attrs: Attr::default(), children: inlines(label.trim(), notes), url: link_target(url), title: None } }
    }
}
