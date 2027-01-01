use crate::Options;
use crate::ast::{Align, AssignedNumber, Attr, Block, Disclosure, Document, Footnote, Inline, ListItem, Operation, Panel, TableCell, TableEntry, TableRow};
use crate::inline::delimiter_run_flags;
use crate::render::{EncodeNode, attribute, encode_inlines_with, numbered_tex, open_cell, open_tag, render_inlines, write_close};
use std::fmt::Write;
use std::ops::Range;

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
    let mut renderer = Renderer { out: String::new(), options, nested: false, one_line: false, ordered_end: None };
    renderer.verbatim_block(&document.frontmatter);
    renderer.write_blocks(&document.blocks, ranges)?;
    for note in &document.footnotes { renderer.footnote(note)?; }
    if !renderer.out.is_empty() {
        renderer.out.truncate(renderer.out.trim_end().len());
        renderer.out.push('\n');
    }
    Ok(renderer.out)
}

/// `ordered_end` is the output length after the last ordered list.
struct Renderer<'a> { out: String, options: &'a GfmOptions<'a>, nested: bool, one_line: bool, ordered_end: Option<usize> }

impl Renderer<'_> {
    fn blocks(&mut self, blocks: &[Block]) -> Result<(), String> { self.write_blocks(blocks, None) }

    fn write_blocks(&mut self, blocks: &[Block], mut ranges: Option<&mut Vec<Range<usize>>>) -> Result<(), String> {
        for block in blocks {
            let start = self.out.len();
            self.block(block)?;
            if let Some(ranges) = &mut ranges { ranges.push(start..self.out.len()); }
        }
        Ok(())
    }

    fn block(&mut self, block: &Block) -> Result<(), String> {
        if let Block::Element { tag, attrs, children } = block && tag == "a" {
            open_tag(tag, attrs, &mut self.out);
            self.out.push_str("\n\n");
            self.blocks(children)?;
            self.out.push_str("</a>\n\n");
            return Ok(());
        }
        if let Some(attrs) = block.attrs() && self.write_anchor(attrs) { self.out.push_str("\n\n"); }
        match block {
            Block::Div { children, .. } | Block::Element { children, .. } => return self.blocks(children),
            Block::List { ordered, start, items, .. } => self.list(*ordered, *start, items)?,
            Block::Panel(panel) => self.panel(panel)?,
            Block::Operation(operation) => self.operation(operation, "block")?,
            Block::Paragraph { attrs, children } => {
                let align = attrs.pair("align");
                if let Some(align) = align {
                    self.out.push_str("<div");
                    attribute("align", align, &mut self.out);
                    self.out.push_str(">\n\n");
                }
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
            }
            Block::DefinitionList { items, .. } => {
                for item in items {
                    for term in &item.terms { self.def_term(&term.attrs, &term.inlines)?; }
                    for body in &item.definitions { self.blocks(body)?; }
                }
                return Ok(());
            }
            Block::Bibliography { entries, .. } => {
                for entry in entries {
                    self.def_term(&entry.attrs, &entry.author)?;
                    self.blocks(&entry.body)?;
                }
                return Ok(());
            }
            Block::CodeBlock { lang, text, .. } => fenced_block(lang.as_deref().unwrap_or(""), text, &mut self.out),
            Block::Html { raw } => self.verbatim_block(raw),
            Block::ThematicBreak { .. } => self.out.push_str("---\n\n"),
            Block::Table { attrs, head, rows, foot, caption, number } => {
                if let Some(header) = pipe_table(head, rows, foot) { self.table(header, rows)?; }
                else { self.html_table(attrs, head, rows, foot)?; }
                self.caption(caption, number)?;
            }
            Block::Figure { caption, body, number, .. } => {
                self.blocks(body)?;
                self.caption(caption, number)?;
                return Ok(());
            }
            Block::Math { tex, number, .. } => write!(self.out, "$$\n{}\n$$\n\n", numbered_tex(tex, number.as_ref())).unwrap(),
            Block::Raw { format, text } if self.options.raw.contains(&format.as_str()) => self.verbatim_block(text),
            Block::Raw { format, text } => fenced_block(&format!("{{={format}}}"), text, &mut self.out),
            Block::Script { .. } => {}
        }
        Ok(())
    }

    fn def_term(&mut self, attrs: &Attr, inlines: &[Inline]) -> Result<(), String> {
        self.write_anchor(attrs);
        self.delimited("**", "strong", inlines, Some('\n'))?;
        self.out.push_str("\n\n");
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

    fn details(&mut self, panel: &Panel) -> Result<(), String> {
        let open = if panel.disclosure == Disclosure::Open { " open" } else { "" };
        write!(self.out, "<details{open}>\n<summary>").unwrap();
        match &panel.title {
            Some(title) => {
                self.write_anchor(&title.attrs);
                self.out.push_str(&encode_inlines_with(&title.children, &|node, default, _| self.summary_leaf(node, default))?);
            }
            None => crate::render::escape_text(&panel.label(), &mut self.out),
        }
        let body = self.capture_blocks(&panel.body)?;
        write!(self.out, "</summary>\n\n{body}</details>\n\n").unwrap();
        Ok(())
    }

    fn panel(&mut self, panel: &Panel) -> Result<(), String> {
        if panel.kind.is_empty() && panel.disclosure != Disclosure::Fixed { return self.details(panel); }
        let mut text = match &panel.title {
            Some(title) => self.capture(|r| { r.write_anchor(&title.attrs); r.inlines(&title.children) })?, None => String::new()
        };
        let body = self.capture_blocks(&panel.body)?;
        if !self.nested && matches!(panel.kind.as_str(), "note" | "tip" | "important" | "warning" | "caution") {
            writeln!(self.out, "> [!{}]", panel.kind.to_uppercase()).unwrap();
        } else if !panel.kind.is_empty() {
            let label = with_buf(|o| escape_text(&panel.label(), o));
            text = if text.is_empty() { format!("**{label}**") } else { format!("**{label}:** {text}") };
        }
        if !text.is_empty() && !body.is_empty() { text.push_str("\n\n"); }
        text.push_str(body.trim_end());
        self.quote(&text);
        Ok(())
    }

    fn list(&mut self, ordered: bool, start: usize, items: &[ListItem]) -> Result<(), String> {
        if items.is_empty() { return Ok(()); }
        // GFM merges consecutive numbered lists across blank lines and ignores all but the first number.
        if ordered && self.ordered_end.is_some_and(|end| self.out[end..].trim().is_empty()) { self.out.push_str("<!-- -->\n\n"); }
        for (i, item) in items.iter().enumerate() {
            let marker = if ordered { format!("{}. ", start.saturating_add(i)) } else { "- ".into() };
            let body = self.capture_in(true, |r| {
                if let Some(checked) = item.checked { write!(r.out, "[{}] ", if checked { 'x' } else { ' ' }).unwrap(); }
                if r.write_anchor(&item.attrs) { r.out.push_str("\n\n"); }
                r.blocks(&item.blocks)
            })?;
            self.write_prefixed(&marker, &" ".repeat(marker.len()), &body);
        }
        self.out.push('\n');
        self.ordered_end = ordered.then_some(self.out.len());
        Ok(())
    }

    /// Blank lines let GitHub read each cell as Markdown, including its maths and footnotes.
    fn html_table(&mut self, attrs: &Attr, head: &[TableEntry], rows: &[TableEntry], foot: &[TableEntry]) -> Result<(), String> {
        let mut columns = None;
        open_tag("table", attrs, &mut self.out);
        self.out.push('\n');
        for (tag, entries) in [("thead", head), ("tbody", rows), ("tfoot", foot)] {
            if entries.is_empty() { continue; }
            writeln!(self.out, "<{tag}>").unwrap();
            for entry in entries {
                match entry {
                    TableEntry::Row(row) => {
                        open_tag("tr", &row.attrs, &mut self.out);
                        for cell in &row.cells {
                            let cell_tag = open_cell(cell, &mut self.out);
                            let body = self.capture_blocks(&cell.content)?;
                            write!(self.out, "\n\n{body}</{cell_tag}>").unwrap();
                        }
                    }
                    TableEntry::Operation(op) => {
                        let cols = columns.get_or_insert_with(|| crate::ast::table_columns(head, rows, foot));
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

    fn table(&mut self, head: &TableRow, rows: &[TableEntry]) -> Result<(), String> {
        self.table_row(head)?;
        self.out.push('|');
        for cell in &head.cells {
            self.out.push_str(match cell.align { Align::Left => ":--- |", Align::Center => ":---: |", Align::Right => "---: |", Align::None => "--- |" });
        }
        self.out.push('\n');
        for entry in rows {
            let TableEntry::Row(row) = entry else { unreachable!() };
            self.table_row(row)?;
        }
        self.out.push('\n');
        Ok(())
    }

    fn table_row(&mut self, row: &TableRow) -> Result<(), String> {
        self.out.push('|');
        for cell in &row.cells {
            self.out.push(' ');
            let text = self.capture(|r| r.one_line(inline_body(&cell.content).unwrap()))?;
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

    fn inlines(&mut self, items: &[Inline]) -> Result<(), String> { self.inline_run(items, Some('\n')) }

    fn one_line(&mut self, items: &[Inline]) -> Result<(), String> {
        let start = self.out.len();
        self.one_line = true;
        let res = self.inline_run(items, Some('\n'));
        self.one_line = false;
        res?;
        if self.out[start..].contains('\n') {
            let text = self.out.split_off(start);
            self.out.push_str(&text.replace('\n', " "));
        }
        Ok(())
    }

    /// Write `items`. `after` is the character that follows them, if known.
    fn inline_run(&mut self, items: &[Inline], after: Option<char>) -> Result<(), String> {
        for (i, item) in items.iter().enumerate() {
            let start = self.out.len();
            let after = match items.get(i + 1) {
                None => after, Some(Inline::Text(text)) => text.chars().next(), Some(Inline::SoftBreak) => Some(' '), Some(_) => None
            };
            self.inline(item, after)?;
            if i > 0 { self.separate(start); }
        }
        Ok(())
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

    fn inline(&mut self, item: &Inline, after: Option<char>) -> Result<(), String> {
        if let Some(attrs) = item.attrs() { self.write_anchor(attrs); }
        match item {
            Inline::Text(text) => self.text(text),
            Inline::SoftBreak => self.out.push(if self.one_line { ' ' } else { '\n' }),
            Inline::HardBreak => self.out.push_str("<br>"),
            Inline::Emph { children, .. } => self.delimited("*", "em", children, after)?,
            Inline::Strong { children, .. } => self.delimited("**", "strong", children, after)?,
            Inline::Strike { children, .. } => self.delimited("~~", "del", children, after)?,
            Inline::Code { text, .. } => self.inline_code(text),
            Inline::Link { children, url, title, .. } => {
                self.out.push('[');
                self.inline_run(children, Some(']'))?;
                self.link_tail(url, title.as_deref());
            }
            Inline::Image { attrs, .. } if ["width", "height", "align"].iter().any(|key| attrs.pair(key).is_some()) => {
                self.out.push_str(&render_inlines(std::slice::from_ref(item)));
            }
            Inline::Image { alt, url, title, .. } => {
                self.out.push_str("![");
                self.text(alt);
                self.link_tail(url, title.as_deref());
            }
            Inline::Reference { .. } => self.inline_code(&render_inlines(std::slice::from_ref(item))),
            Inline::Html(raw) => self.out.push_str(raw),
            Inline::Operation(operation) => self.operation(operation, "inline")?,
            Inline::Math { tex, .. } => write!(self.out, "${}$", tex.trim()).unwrap(),
            Inline::FootnoteRef { label } => write!(self.out, "[^{label}]").unwrap(),
            Inline::Span { children, .. } => self.inline_run(children, after)?,
            Inline::Raw { format, text } => {
                if self.options.raw.contains(&format.as_str()) { self.out.push_str(text); } else { write_html_code(Some(format), text, &mut self.out); }
            }
            Inline::Highlight { attrs, children } => self.tagged("mark", attrs, children)?,
            Inline::Superscript { attrs, children } => self.tagged("sup", attrs, children)?,
            Inline::Subscript { attrs, children } => self.tagged("sub", attrs, children)?,
            Inline::Element { tag, attrs, children } => {
                if is_gfm_inline_tag(tag) { self.tagged(tag, attrs, children)?; } else { self.inline_run(children, after)?; }
            }
        }
        Ok(())
    }

    /// Write an element whose content is still Markdown.
    fn tagged(&mut self, tag: &str, attrs: &Attr, children: &[Inline]) -> Result<(), String> {
        open_tag(tag, attrs, &mut self.out);
        self.inline_run(children, Some('<'))?;
        write_close(tag, &mut self.out);
        Ok(())
    }

    fn inline_code(&mut self, text: &str) {
        if text.is_empty() || self.out.ends_with('`') { write_html_code(None, text, &mut self.out); } else { self.out.push_str(&code_span(text)); }
    }

    fn operation(&mut self, operation: &Operation, form: &str) -> Result<(), String> {
        if let Some(render) = self.options.template {
            let rendered = render(operation, form)?;
            if form == "inline" { self.out.push_str(&rendered); } else { self.verbatim_block(&rendered); }
        } else {
            let html = render_inlines(&[Inline::Operation(operation.clone())]);
            if form == "inline" { self.inline_code(&html); } else { fenced_block("html", &html, &mut self.out); }
        }
        Ok(())
    }

    fn summary_leaf(&self, node: EncodeNode<'_>, default: &str) -> Result<Option<String>, String> {
        let code = |fmt, text| with_buf(|o| write_html_code(fmt, text, o));
        match node {
            EncodeNode::Operation(op, form, _) => Ok(Some(match self.options.template {
                Some(render) => generated_html(&render(op, form)?), None => code(None, default)
            })),
            EncodeNode::Inline(Inline::Reference { .. }) => Ok(Some(code(None, default))),
            EncodeNode::Inline(Inline::Math { tex, .. }) => Ok(Some(with_buf(|o| crate::render::escape_text(&format!("${}$", tex.trim()), o)))),
            EncodeNode::Inline(Inline::Raw { format, text }) => Ok(Some(if !self.options.raw.contains(&format.as_str()) {
                code(Some(format), text)
            } else if format == "html" { text.clone() }
            else { generated_html(text) })),
            _ => Ok(None),
        }
    }

    fn verbatim_block(&mut self, text: &str) {
        let text = text.trim_end_matches('\n');
        if !text.is_empty() {
            self.out.push_str(text);
            self.out.push_str("\n\n");
        }
    }
    fn text(&mut self, text: &str) { escape_text(text, &mut self.out); }
    fn link_tail(&mut self, url: &str, title: Option<&str>) {
        write!(self.out, "]({}", escape_target(url)).unwrap();
        if let Some(title) = title { write!(self.out, " \"{}\"", escape_title(title)).unwrap(); }
        self.out.push(')');
    }

    fn write_prefixed(&mut self, first: &str, rest: &str, body: &str) {
        for (i, line) in body.trim_end().split('\n').enumerate() {
            let prefix = if i == 0 { first } else { rest };
            self.out.push_str(if line.is_empty() { prefix.trim_end() } else { prefix });
            self.out.push_str(line);
            self.out.push('\n');
        }
    }

    fn quote(&mut self, text: &str) {
        if !text.trim_end().is_empty() { self.write_prefixed("> ", "> ", text); }
        self.out.push('\n');
    }

    fn write_anchor(&mut self, attrs: &Attr) -> bool {
        let Some(id) = &attrs.id else { return false };
        self.out.push_str("<a");
        attribute("name", id, &mut self.out);
        self.out.push_str("></a>");
        true
    }

    /// Write `children` between delimiters, or in a `tag` where the delimiters wouldn't read as a pair.
    fn delimited(&mut self, delimiter: &str, tag: &str, children: &[Inline], after: Option<char>) -> Result<(), String> {
        let (start, before) = (self.out.len(), self.out.chars().next_back().unwrap_or('\0'));
        self.out.push_str(delimiter);
        self.inline_run(children, None)?;
        let ch = delimiter.chars().next().unwrap();
        let mut inner = self.out[start + delimiter.len()..].chars();
        let (first, last) = (inner.clone().next().unwrap_or('\0'), inner.next_back().unwrap_or('\0'));
        // Delimiters that touch others can pair differently
        let pairs = |after| before != ch && after != ch && delimiter_run_flags(ch, before, first).0 && delimiter_run_flags(ch, last, after).1;
        if after.is_some_and(pairs) { self.out.push_str(delimiter); } else {
            self.out.replace_range(start..start + delimiter.len(), &format!("<{tag}>"));
            write_close(tag, &mut self.out);
        }
        Ok(())
    }

    fn capture_in(&self, nested: bool, render: impl FnOnce(&mut Self) -> Result<(), String>) -> Result<String, String> {
        let mut child = Renderer { out: String::new(), options: self.options, nested, one_line: self.one_line, ordered_end: None };
        render(&mut child)?;
        Ok(child.out)
    }
    fn capture(&self, render: impl FnOnce(&mut Self) -> Result<(), String>) -> Result<String, String> { self.capture_in(self.nested, render) }
    fn capture_blocks(&self, blocks: &[Block]) -> Result<String, String> { self.capture_in(true, |r| r.blocks(blocks)) }

    fn footnote(&mut self, note: &Footnote) -> Result<(), String> {
        let body = self.capture_blocks(&note.blocks)?;
        self.write_prefixed(&format!("[^{}]: ", note.label), "    ", &body);
        self.out.push('\n');
        Ok(())
    }
}

fn with_buf(f: impl FnOnce(&mut String)) -> String {
    let mut out = String::new();
    f(&mut out);
    out
}
fn is_gfm_inline_tag(tag: &str) -> bool { matches!(tag, "u" | "kbd" | "abbr" | "ins" | "s" | "b" | "i") }

/// GFM parses Markdown between inline HTML tags. Numeric entities stay inert in both GFM and HTML-only summaries.
fn write_html_code(format: Option<&str>, text: &str, out: &mut String) {
    out.push_str("<code");
    if let Some(format) = format { attribute("data-format", format, out); }
    out.push('>');
    for ch in text.chars() { if ch.is_ascii_punctuation() { write!(out, "&#{};", ch as u32).unwrap(); } else { out.push(ch); } }
    out.push_str("</code>");
}

fn inline_body(blocks: &[Block]) -> Option<&[Inline]> {
    match blocks {
        [] => Some(&[]), [Block::Paragraph { attrs, children }] if attrs.is_empty() => Some(children), [Block::Plain { children }] => Some(children), _ => None
    }
}

/// The header row of a table that a pipe table can hold.
fn pipe_table<'a>(head: &'a [TableEntry], rows: &[TableEntry], foot: &[TableEntry]) -> Option<&'a TableRow> {
    let [TableEntry::Row(header)] = head else { return None; };
    if !foot.is_empty() || header.cells.is_empty() { return None; }
    let align = |cell: &TableCell| cell.align;
    for (i, entry) in head.iter().chain(rows).enumerate() {
        let TableEntry::Row(row) = entry else { return None; };
        if !row.attrs.is_empty() || !row.cells.iter().map(align).eq(header.cells.iter().map(align)) { return None; }
        if row.cells.iter().any(|cell| cell.header != (i == 0) || !cell.attrs.is_empty() || inline_body(&cell.content).is_none()) { return None; }
    }
    Some(header)
}

fn generated_html(text: &str) -> String {
    let options = Options { math: crate::MathMode::Off, frontmatter: false, ..Options::default() };
    let document = crate::parse(text, &options);
    if document.footnotes.is_empty() && let Some(children) = inline_body(&document.blocks) { crate::render_inlines(children) } else { crate::render(&document) }
}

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
