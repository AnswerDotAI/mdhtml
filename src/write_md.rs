use crate::Options;
use crate::ast::{
    Align, AssignedNumber, Attr, Block, Disclosure, Document, Footnote, Inline, ListItem, Operation, Panel, TableCell, TableEntry, TableRow, bibliography_items,
};
use crate::inline::delimiters_pair;
use crate::render::{EncodeNode, encode_inlines_with, numbered_tex, open_tag, write_close};
use std::fmt::Write;
use std::mem;
use std::ops::Range;
use std::slice;

pub type OperationRenderer<'a> = dyn Fn(&Operation, &str) -> Result<String, String> + 'a;
pub struct GfmOptions<'a> { pub raw: &'a [&'a str], pub template: Option<&'a OperationRenderer<'a>> }

impl Default for GfmOptions<'_> { fn default() -> Self { Self { raw: &["md", "gfm"], template: None } } }

/// Write GitHub Markdown. The caller supplies baked references and numbers.
pub fn export_gfm(document: &Document, options: &GfmOptions<'_>) -> Result<String, String> { write_document(document, options, None) }
pub fn render_gfm(document: &Document) -> String { export_gfm(document, &GfmOptions::default()).unwrap() }

pub(crate) fn render_gfm_with_blocks(document: &Document) -> (String, Vec<Range<usize>>) {
    let mut ranges = Vec::with_capacity(document.blocks.len());
    let source = write_document(document, &GfmOptions::default(), Some(&mut ranges)).unwrap();
    // The final newline can move back past trailing invisible blocks, such as template programs.
    for range in ranges.iter_mut().rev().take_while(|r| r.end > source.len()) {
        range.start = range.start.min(source.len());
        range.end = source.len();
    }
    (source, ranges)
}

fn write_document(document: &Document, options: &GfmOptions<'_>, ranges: Option<&mut Vec<Range<usize>>>) -> Result<String, String> {
    let mut renderer = Renderer { out: String::new(), options, nested: false, one_line: false };
    if !document.frontmatter.is_empty() { renderer.html(&document.frontmatter); }
    renderer.write_blocks(&document.blocks, ranges)?;
    for note in &document.footnotes { renderer.footnote(note)?; }
    if !renderer.out.is_empty() {
        renderer.out.truncate(renderer.out.trim_end().len());
        renderer.out.push('\n');
    }
    Ok(renderer.out)
}

struct Renderer<'a> { out: String, options: &'a GfmOptions<'a>, nested: bool, one_line: bool }

impl Renderer<'_> {
    fn blocks(&mut self, blocks: &[Block]) -> Result<(), String> { self.write_blocks(blocks, None) }

    fn write_blocks(&mut self, blocks: &[Block], mut ranges: Option<&mut Vec<Range<usize>>>) -> Result<(), String> {
        let mut ordered = false;
        for block in blocks {
            let start = self.out.len();
            let next = matches!(block, Block::List { ordered: true, .. });
            // GFM merges consecutive numbered lists across blank lines and ignores all but the first number.
            if ordered && next { self.out.push_str("<!-- -->\n\n"); }
            self.block(block)?;
            ordered = next;
            if let Some(ranges) = &mut ranges { ranges.push(start..self.out.len()); }
        }
        Ok(())
    }

    fn block(&mut self, block: &Block) -> Result<(), String> {
        if let Some(anchor) = block.attrs().and_then(anchor_text) { write!(self.out, "{anchor}\n\n").unwrap(); }
        match block {
            Block::Panel(panel) => self.panel(panel)?,
            Block::Operation(operation) => self.operation(operation, "block")?,
            Block::Paragraph { attrs, children } => {
                let align = attrs.pair("align");
                if let Some(align) = align { write!(self.out, "<div align=\"{}\">\n\n", escape_attr_str(align)).unwrap(); }
                self.inlines(children)?;
                self.out.push_str("\n\n");
                if align.is_some() { self.out.push_str("</div>\n\n"); }
            }
            Block::Plain { children } => {
                self.inlines(children)?;
                self.out.push_str("\n\n");
            }
            Block::Heading { level, children, number, .. } => self.heading(*level, children, number.as_ref())?,
            Block::BlockQuote { children, .. } => {
                let body = self.capture_blocks(children)?;
                self.quote(&body);
                self.out.push('\n');
            }
            Block::List { ordered, start, items, .. } => self.list(*ordered, *start, items)?,
            Block::DefinitionList { items, .. } => {
                for item in items {
                    for term in &item.terms {
                        self.anchor(&term.attrs);
                        self.delimited("**", "strong", &term.inlines, '\n')?;
                        self.out.push_str("\n\n");
                    }
                    for body in &item.definitions { self.blocks(body)?; }
                }
            }
            Block::Bibliography { entries, .. } => self.block(&Block::DefinitionList { attrs: Attr::default(), items: bibliography_items(entries) })?,
            Block::CodeBlock { lang, text, .. } => fenced_block(lang.as_deref().unwrap_or(""), text, &mut self.out),
            Block::Html { raw } => self.html(raw),
            Block::ThematicBreak { .. } => self.out.push_str("---\n\n"),
            Block::Table { attrs, aligns, head, rows, foot, caption, number } => {
                if let Some((header, aligns)) = pipe_table(head, rows, foot, aligns) {
                    self.table(header, rows, &aligns)?;
                    self.out.push('\n');
                } else { self.html_table(attrs, aligns, head, rows, foot)?; }
                self.caption(caption, number)?;
            }
            Block::Figure { caption, body, number, .. } => {
                self.blocks(body)?;
                self.caption(caption, number)?;
            }
            Block::Div { children, .. } | Block::Element { children, .. } => self.blocks(children)?,
            Block::Math { tex, number, .. } => write!(self.out, "$$\n{}\n$$\n\n", numbered_tex(tex, number.as_ref())).unwrap(),
            Block::Raw { format, text } if self.options.raw.contains(&format.as_str()) => { if !text.is_empty() { self.html(text); } }
            Block::Raw { format, text } => fenced_block(&format!("{{={format}}}"), text, &mut self.out),
            Block::Script { .. } => {}
        }
        Ok(())
    }

    fn heading(&mut self, level: u8, children: &[Inline], number: Option<&AssignedNumber>) -> Result<(), String> {
        write!(self.out, "{} ", "#".repeat(level.into())).unwrap();
        if let Some(number) = number {
            self.text(&number.display);
            self.out.push(' ');
        }
        self.one_line(children)?;
        self.out.push_str("\n\n");
        Ok(())
    }

    fn panel(&mut self, panel: &Panel) -> Result<(), String> {
        if panel.kind.is_empty() && panel.disclosure != Disclosure::Fixed {
            let title = match &panel.title {
                Some(title) => {
                    let label = encode_inlines_with(&title.children, &|node, default| self.summary_leaf(node, default))?;
                    anchor_text(&title.attrs).unwrap_or_default() + &label
                }
                None => escape_text_str(&panel.label()),
            };
            let open = if panel.disclosure == Disclosure::Open { " open" } else { "" };
            let body = self.capture_blocks(&panel.body)?;
            write!(self.out, "<details{open}>\n<summary>{title}</summary>\n\n{body}</details>\n\n").unwrap();
            return Ok(());
        }
        let mut text = match &panel.title {
            Some(title) => self.capture(|renderer| {
                renderer.anchor(&title.attrs);
                renderer.inlines(&title.children)
            })?,
            None => String::new(),
        };
        let body = self.capture_blocks(&panel.body)?;
        if !self.nested && matches!(panel.kind.as_str(), "note" | "tip" | "important" | "warning" | "caution") {
            writeln!(self.out, "> [!{}]", panel.kind.to_uppercase()).unwrap();
        } else if !panel.kind.is_empty() { text = if text.is_empty() { format!("**{}**", panel.label()) } else { format!("**{}:** {text}", panel.label()) }; }
        if !text.is_empty() && !body.is_empty() { text.push_str("\n\n"); }
        text.push_str(body.trim_end());
        self.quote(&text);
        self.out.push('\n');
        Ok(())
    }

    fn list(&mut self, ordered: bool, start: usize, items: &[ListItem]) -> Result<(), String> {
        for (i, item) in items.iter().enumerate() {
            let marker = if ordered { format!("{}. ", start + i) } else { "- ".into() };
            let mut body = self.capture_blocks(&item.blocks)?;
            if let Some(anchor) = anchor_text(&item.attrs) { body = format!("{anchor}\n\n{body}"); }
            if let Some(checked) = item.checked { body = format!("[{}] {body}", if checked { 'x' } else { ' ' }); }
            let indent = " ".repeat(marker.len());
            for (line, text) in body.trim_end().split('\n').enumerate() {
                let prefix = if line == 0 { &marker } else { &indent };
                self.out.push_str(if text.is_empty() { prefix.trim_end() } else { prefix });
                self.out.push_str(text);
                self.out.push('\n');
            }
        }
        self.out.push('\n');
        Ok(())
    }

    /// Blank lines let GitHub read each cell as Markdown, including its maths and footnotes.
    fn html_table(&mut self, attrs: &Attr, aligns: &[Align], head: &[TableEntry], rows: &[TableEntry], foot: &[TableEntry]) -> Result<(), String> {
        let mut columns = None;
        open_tag("table", attrs, &mut self.out);
        self.out.push('\n');
        for (tag, entries, cell_tag) in [("thead", head, "th"), ("tbody", rows, "td"), ("tfoot", foot, "td")] {
            if entries.is_empty() { continue; }
            writeln!(self.out, "<{tag}>").unwrap();
            for entry in entries {
                match entry {
                    TableEntry::Row(row) => {
                        open_tag("tr", &row.attrs, &mut self.out);
                        for (i, cell) in row.cells.iter().enumerate() {
                            let mut attrs = cell.attrs.clone();
                            let align = cell_align(cell, i, aligns);
                            if align != Align::None { attrs.set_pair("align", align.as_str()); }
                            open_tag(cell_tag, &attrs, &mut self.out);
                            let body = self.capture_blocks(&cell.content)?;
                            write!(self.out, "\n\n{body}</{cell_tag}>").unwrap();
                        }
                    }
                    TableEntry::Operation(op) => {
                        let cols = columns.get_or_insert_with(|| crate::ast::table_columns(aligns, head, rows, foot));
                        write!(self.out, "<tr><td colspan=\"{cols}\">\n\n").unwrap();
                        self.operation(op, "row")?;
                        self.out.push_str("</td>");
                    }
                }
                self.out.push_str("</tr>\n");
            }
            writeln!(self.out, "</{tag}>").unwrap();
        }
        self.out.push_str("</table>\n\n");
        Ok(())
    }
    fn table(&mut self, head: &TableRow, rows: &[TableEntry], aligns: &[Align]) -> Result<(), String> {
        self.table_row(head)?;
        self.out.push('|');
        for align in aligns {
            self.out.push_str(match align { Align::Left => ":--- |", Align::Center => ":---: |", Align::Right => "---: |", Align::None => "--- |" });
        }
        self.out.push('\n');
        for entry in rows {
            let TableEntry::Row(row) = entry else { unreachable!() };
            self.table_row(row)?;
        }
        Ok(())
    }

    fn table_row(&mut self, row: &TableRow) -> Result<(), String> {
        self.out.push('|');
        for cell in &row.cells {
            self.out.push(' ');
            let text = self.capture(|renderer| renderer.one_line(inline_body(&cell.content).unwrap()))?;
            self.out.push_str(&text.replace('|', "\\|"));
            self.out.push_str(" |");
        }
        self.out.push('\n');
        Ok(())
    }

    fn caption(&mut self, caption: &[Inline], number: &Option<AssignedNumber>) -> Result<(), String> {
        if caption.is_empty() && number.is_none() { return Ok(()); }
        if let Some(number) = number { self.text(&number.display); if !caption.is_empty() { self.out.push_str(": "); } }
        self.inlines(caption)?;
        self.out.push_str("\n\n");
        Ok(())
    }

    fn inlines(&mut self, items: &[Inline]) -> Result<(), String> { self.inline_run(items, '\n') }

    fn one_line(&mut self, items: &[Inline]) -> Result<(), String> {
        let start = self.out.len();
        self.one_line = true;
        self.inline_run(items, '\n')?;
        self.one_line = false;
        let text = self.out.split_off(start);
        self.out.push_str(&text.replace('\n', " "));
        Ok(())
    }

    /// Write `items`, which `after` follows.
    fn inline_run(&mut self, items: &[Inline], after: char) -> Result<(), String> {
        for (i, item) in items.iter().enumerate() {
            let start = self.out.len();
            let after = items.get(i + 1).map_or(after, |next| Self::first_char(next, matches!(item, Inline::Emph { .. } | Inline::Strong { .. })));
            self.inline(item, after)?;
            if i > 0 { self.separate(start); }
        }
        Ok(())
    }

    /// The first character that `item` writes, or `*` for any markup. After a `*`, one that `item` starts with only makes the run longer.
    fn first_char(item: &Inline, star: bool) -> char {
        let child = |children: &[Inline]| children.first().map_or(' ', |child| Self::first_char(child, star));
        match item {
            Inline::Text(text) => text.chars().next().unwrap_or(' '), Inline::SoftBreak => ' ',
            Inline::Emph { children, .. } | Inline::Strong { children, .. } if star => child(children), Inline::Span { children, .. } => child(children),
            _ => '*'
        }
    }

    /// Escape what starts at `at` or ends there, if the two sides would read as one construct.
    fn separate(&mut self, at: usize) {
        let (before, item) = self.out.split_at(at);
        let line_start = before.rfind('\n').map_or(0, |at| at + 1);
        if before.ends_with('!') && item.starts_with('[') {
            self.out.insert(at - 1, '\\');
        } else if before.ends_with(']') && item.starts_with(':') && before[line_start..].starts_with('[') {
            self.out.insert(at, '\\');
        } else if before.ends_with(']') && item.starts_with('(') { self.out.replace_range(at..=at, "&#40;"); }
    }

    fn inline(&mut self, item: &Inline, after: char) -> Result<(), String> {
        if let Some(attrs) = item.attrs() { self.anchor(attrs); }
        match item {
            Inline::Text(text) => self.text(text),
            Inline::SoftBreak => self.out.push(if self.one_line { ' ' } else { '\n' }),
            Inline::HardBreak => self.out.push_str(if self.one_line { "<br>" } else { "\\\n" }),
            Inline::Emph { children, .. } => self.delimited("*", "em", children, after)?,
            Inline::Strong { children, .. } => self.delimited("**", "strong", children, after)?,
            Inline::Strike { children, .. } => self.delimited("~~", "del", children, after)?,
            Inline::Code { text, .. } => self.inline_code(text),
            Inline::Link { children, url, title, .. } => {
                self.out.push('[');
                self.inline_run(children, ']')?;
                self.link_tail(url, title.as_deref());
            }
            Inline::Image { attrs, .. } if ["width", "height", "align"].iter().any(|key| attrs.pair(key).is_some()) => {
                self.out.push_str(&crate::render_inlines(slice::from_ref(item)));
            }
            Inline::Image { alt, url, title, .. } => {
                self.out.push_str("![");
                self.text(alt);
                self.link_tail(url, title.as_deref());
            }
            Inline::Reference { .. } => self.inline_code(&crate::render_inlines(slice::from_ref(item))),
            Inline::Html(raw) => self.out.push_str(raw),
            Inline::Operation(operation) => self.operation(operation, "inline")?,
            Inline::Math { tex, .. } => write!(self.out, "${}$", tex.trim()).unwrap(),
            Inline::FootnoteRef { label } => write!(self.out, "[^{label}]").unwrap(),
            Inline::Span { children, .. } => self.inline_run(children, after)?,
            Inline::Raw { format, text } => self.out.push_str(self.raw_inline(format, text).as_deref().unwrap_or(text)),
            Inline::Element { tag, children, .. } if !matches!(tag.as_str(), "u" | "kbd" | "abbr" | "ins" | "s" | "b" | "i") => {
                self.inline_run(children, after)?
            }
            Inline::Highlight { attrs, children } => self.tagged("mark", attrs, children)?,
            Inline::Superscript { attrs, children } => self.tagged("sup", attrs, children)?,
            Inline::Subscript { attrs, children } => self.tagged("sub", attrs, children)?,
            Inline::Element { tag, attrs, children } => self.tagged(tag, attrs, children)?,
        }
        Ok(())
    }

    /// Write an element whose content is still Markdown.
    fn tagged(&mut self, tag: &str, attrs: &Attr, children: &[Inline]) -> Result<(), String> {
        open_tag(tag, attrs, &mut self.out);
        self.inline_run(children, '<')?;
        write_close(tag, &mut self.out);
        Ok(())
    }

    fn inline_code(&mut self, text: &str) {
        if text.is_empty() || self.out.ends_with('`') {
            self.out.push_str("<code>");
            self.text(text);
            self.out.push_str("</code>");
        } else { self.out.push_str(&code_span(text)); }
    }
    fn operation(&mut self, operation: &Operation, form: &str) -> Result<(), String> {
        if let Some(render) = self.options.template { self.out.push_str(&render(operation, form)?); if form != "inline" { self.out.push_str("\n\n"); } } else {
            let html = crate::render_inlines(&[Inline::Operation(operation.clone())]);
            if form == "inline" { self.inline_code(&html); } else { fenced_block("html", &html, &mut self.out); }
        }
        Ok(())
    }

    fn summary_leaf(&self, node: EncodeNode<'_>, default: &str) -> Result<Option<String>, String> {
        match node {
            EncodeNode::Operation(op, form, _) => Ok(Some(match self.options.template {
                Some(render) => generated_html(&render(op, form)?), None => format!("<code>{}</code>", escape_text_str(default))
            })),
            EncodeNode::Inline(Inline::Reference { .. }) => Ok(Some(format!("<code>{}</code>", escape_text_str(default)))),
            EncodeNode::Inline(Inline::Math { tex, .. }) => Ok(Some(escape_text_str(&format!("${}$", tex.trim())))),
            EncodeNode::Inline(Inline::Raw { format, text }) => Ok(Some(match self.raw_inline(format, text) {
                Some(code) => code, None if format == "html" => text.clone(), None => generated_html(text)
            })),
            _ => Ok(None),
        }
    }

    fn raw_inline(&self, format: &str, text: &str) -> Option<String> {
        if self.options.raw.contains(&format) { return None; }
        // GFM parses Markdown between inline HTML tags. Entities also work in HTML-only summaries.
        let mut code = format!("<code data-format=\"{}\">", escape_attr_str(format));
        for ch in text.chars() { if ch.is_ascii_punctuation() { write!(code, "&#{};", ch as u32).unwrap(); } else { code.push(ch); } }
        code.push_str("</code>");
        Some(code)
    }

    fn html(&mut self, html: &str) {
        self.out.push_str(html);
        self.out.push_str(if html.ends_with('\n') { "\n" } else { "\n\n" });
    }
    fn text(&mut self, text: &str) { escape_text(text, &mut self.out); }
    fn link_tail(&mut self, url: &str, title: Option<&str>) {
        write!(self.out, "]({}", escape_target(url)).unwrap();
        if let Some(title) = title { write!(self.out, " \"{}\"", escape_title(title)).unwrap(); }
        self.out.push(')');
    }
    fn quote(&mut self, text: &str) {
        for line in text.trim_end().lines() { writeln!(self.out, ">{}{}", if line.is_empty() { "" } else { " " }, line).unwrap(); }
    }
    fn anchor(&mut self, attrs: &Attr) { if let Some(anchor) = anchor_text(attrs) { self.out.push_str(&anchor); } }
    /// Write `children` between delimiters, or in a `tag` where the delimiters wouldn't read as a pair.
    fn delimited(&mut self, delimiter: &str, tag: &str, children: &[Inline], after: char) -> Result<(), String> {
        let start = self.out.len();
        self.out.push_str(delimiter);
        self.inline_run(children, '*')?;
        self.out.push_str(delimiter);
        if !delimiters_pair(&self.out, start, delimiter, after) {
            self.out.truncate(self.out.len() - delimiter.len());
            self.out.replace_range(start..start + delimiter.len(), &format!("<{tag}>"));
            write_close(tag, &mut self.out);
        }
        Ok(())
    }
    fn capture(&mut self, render: impl FnOnce(&mut Self) -> Result<(), String>) -> Result<String, String> {
        let previous = mem::take(&mut self.out);
        render(self)?;
        Ok(mem::replace(&mut self.out, previous))
    }

    fn capture_blocks(&mut self, blocks: &[Block]) -> Result<String, String> {
        let previous = self.nested;
        self.nested = true;
        let text = self.capture(|renderer| renderer.blocks(blocks));
        self.nested = previous;
        text
    }

    fn footnote(&mut self, note: &Footnote) -> Result<(), String> {
        let body = self.capture_blocks(&note.blocks)?;
        let mut lines = body.trim_end().lines();
        write!(self.out, "[^{}]:", note.label).unwrap();
        if let Some(line) = lines.next().filter(|line| !line.is_empty()) { write!(self.out, " {line}").unwrap(); }
        self.out.push('\n');
        for line in lines { writeln!(self.out, "    {line}").unwrap(); }
        self.out.push('\n');
        Ok(())
    }
}

fn inline_body(blocks: &[Block]) -> Option<&[Inline]> {
    match blocks {
        [] => Some(&[]), [Block::Paragraph { attrs, children }] if attrs.is_empty() => Some(children), [Block::Plain { children }] => Some(children), _ => None
    }
}

fn cell_align(cell: &TableCell, i: usize, defaults: &[Align]) -> Align {
    if cell.align == Align::None { defaults.get(i).copied().unwrap_or_default() } else { cell.align }
}

/// The header row and column alignments of a table that a pipe table can hold.
fn pipe_table<'a>(head: &'a [TableEntry], rows: &[TableEntry], foot: &[TableEntry], defaults: &[Align]) -> Option<(&'a TableRow, Vec<Align>)> {
    let [TableEntry::Row(header)] = head else { return None; };
    if !foot.is_empty() || header.cells.is_empty() { return None; }
    let align = |(i, cell): (usize, &TableCell)| cell_align(cell, i, defaults);
    let aligns: Vec<_> = header.cells.iter().enumerate().map(align).collect();
    for entry in head.iter().chain(rows) {
        let TableEntry::Row(row) = entry else { return None; };
        if !row.attrs.is_empty() || !row.cells.iter().enumerate().map(align).eq(aligns.iter().copied()) { return None; }
        if row.cells.iter().any(|cell| !cell.attrs.is_empty() || inline_body(&cell.content).is_none()) { return None; }
    }
    Some((header, aligns))
}

fn generated_html(text: &str) -> String {
    let options = Options { math: crate::MathMode::Off, frontmatter: false, ..Options::default() };
    let document = crate::parse(text, &options);
    if document.footnotes.is_empty() && let Some(children) = inline_body(&document.blocks) { crate::render_inlines(children) } else { crate::render(&document) }
}

fn escape_text_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    crate::render::escape_text(s, &mut out);
    out
}

fn escape_attr_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    crate::render::escape_attr(s, &mut out);
    out
}

fn anchor_text(attrs: &Attr) -> Option<String> { attrs.id.as_ref().map(|id| format!("<a name=\"{}\"></a>", escape_attr_str(id))) }

fn longest_run(text: &str, marker: char) -> usize { text.split(|ch| ch != marker).map(str::len).max().unwrap_or(0) }

/// Choose a code-span delimiter and padding that preserve the supplied text.
pub fn code_span(text: &str) -> String {
    let delimiter = "`".repeat(longest_run(text, '`') + 1);
    let pad = !text.trim_matches(' ').is_empty() && (text.starts_with(['`', ' ']) || text.ends_with(['`', ' ']));
    let mut out = String::new();
    out.push_str(&delimiter);
    if pad { out.push(' '); }
    out.push_str(text);
    if pad { out.push(' '); }
    out.push_str(&delimiter);
    out
}

fn fenced_block(info: &str, text: &str, out: &mut String) {
    let marker = if info.contains('`') { '~' } else { '`' };
    let fence = marker.to_string().repeat(longest_run(text, marker).max(2) + 1);
    writeln!(out, "{fence}{info}").unwrap();
    out.push_str(text);
    if !text.is_empty() && !text.ends_with('\n') { out.push('\n'); }
    writeln!(out, "{fence}\n").unwrap();
}

fn escape_text(text: &str, out: &mut String) {
    for (at, ch) in text.char_indices() {
        match ch { '&' => { out.push_str("&amp;"); continue; } '|' => { out.push_str("&#124;"); continue; } _ => {} }
        let ordered = matches!(ch, '.' | ')') && {
            let prefix = out.rsplit('\n').next().unwrap_or(out);
            !prefix.trim().is_empty() && prefix.trim().bytes().all(|c| c.is_ascii_digit())
                && text[at + ch.len_utf8()..].chars().next().is_none_or(char::is_whitespace)
        };
        if ordered || ch == '-' && needs_hyphen_escape(&text[at..], out)
            || matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '+' | '~' | '^' | '=' | '$') { out.push('\\'); }
        out.push(ch);
    }
}

fn needs_hyphen_escape(text: &str, out: &str) -> bool {
    let prefix = out.rsplit('\n').next().unwrap_or(out);
    if !text.starts_with('-') || prefix.len() > 3 || !prefix.trim().is_empty() { return false; }
    let line = text.lines().next().unwrap_or(text);
    let rule = line.trim().chars().all(|ch| ch == '-');
    text[1..].chars().next().is_none_or(char::is_whitespace) || rule
}

pub(crate) fn escape_target(text: &str) -> String { text.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)").replace(' ', "%20") }
pub(crate) fn escape_title(text: &str) -> String { text.replace('\\', "\\\\").replace('"', "\\\"") }
