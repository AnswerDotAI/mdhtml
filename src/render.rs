use crate::ast::{
    Align, AssignedNumber, Attr, Block, Child, DefinitionItem, Disclosure, Document, Footnote, Inline, ListItem, Operation, Panel, Reference, TableCell,
    TableEntry, TableRow,
};
use crate::export_html::HtmlExportOptions;
use std::collections::HashMap;
use std::fmt::Write;

#[derive(Clone, Copy)]
pub enum EncodeNode<'a> { Block(&'a Block), Inline(&'a Inline), Operation(&'a Operation, &'static str, Option<usize>) }
/// Receives the node, its default HTML, and whether an ancestor is a link.
pub type EncodeHook<'a> = dyn Fn(EncodeNode<'_>, &str, bool) -> Result<Option<String>, String> + 'a;

pub(crate) fn render_document(doc: &Document) -> String {
    let mut out = String::new();
    Renderer::new(None, None, true).run(doc, &mut out).unwrap();
    out
}
/// Encode a standalone block without document-level definitions.
pub fn render_block(block: &Block) -> String {
    let mut out = String::new();
    Renderer::new(None, None, true).block(block, &mut out).unwrap();
    out
}
pub fn render_inlines(items: &[Inline]) -> String {
    let mut out = String::new();
    Renderer::new(None, None, true).inlines(items, &mut out).unwrap();
    out
}
/// Encode children before their enclosing nodes. Operation operands remain inert.
pub fn encode_document_with(doc: &Document, hook: &EncodeHook<'_>) -> Result<String, String> {
    let mut out = String::new();
    Renderer::new(Some(hook), None, true).run(doc, &mut out)?;
    Ok(out)
}
pub fn encode_inlines_with(items: &[Inline], hook: &EncodeHook<'_>) -> Result<String, String> {
    let mut out = String::new();
    Renderer::new(Some(hook), None, true).inlines(items, &mut out)?;
    Ok(out)
}

pub(crate) fn export_document(doc: &Document, opts: &HtmlExportOptions<'_>) -> Result<(String, bool), String> {
    let mut renderer = Renderer::new(opts.encode_hook, Some(opts), true);
    let mut out = String::new();
    renderer.run(doc, &mut out)?;
    Ok((out, renderer.missing_hl))
}

/// Encode each top-level block separately with document-wide footnote numbering. The final string contains the endnotes.
pub fn encode_document_parts_with(doc: &Document, hook: &EncodeHook<'_>) -> Result<(Vec<String>, String), String> {
    let mut renderer = Renderer::new(Some(hook), None, true);
    let mut blocks = Vec::with_capacity(doc.blocks.len());
    for block in &doc.blocks {
        let mut html = String::new();
        renderer.block(block, &mut html)?;
        blocks.push(html);
    }
    let mut endnotes = String::new();
    renderer.write_footnotes(&doc.footnotes, &mut endnotes)?;
    Ok((blocks, endnotes))
}

/// Display an assigned equation number without changing the semantic TeX.
pub fn numbered_tex(tex: &str, number: Option<&AssignedNumber>) -> String {
    match number { Some(number) => format!("{}\n\\tag{{{}}}", tex.trim_end(), number.display), None => tex.to_string() }
}

#[derive(Default)]
struct Footnotes<'a> { nums: HashMap<&'a str, usize>, items: Vec<(&'a str, usize)> }

impl<'a> Footnotes<'a> {
    fn number(&mut self, label: &'a str) -> usize { *self.nums.entry(label).or_insert_with(|| { self.items.push((label, 0)); self.items.len() }) }
    fn record_ref(&mut self, label: &'a str) -> (usize, usize) {
        let n = self.number(label);
        self.items[n - 1].1 += 1;
        (n, self.items[n - 1].1)
    }
}

struct Renderer<'a> {
    hook: Option<&'a EncodeHook<'a>>, html: Option<&'a HtmlExportOptions<'a>>, numbers: bool, in_link: bool, missing_hl: bool, footnotes: Footnotes<'a>
}

impl<'a> Renderer<'a> {
    fn new(hook: Option<&'a EncodeHook<'a>>, html: Option<&'a HtmlExportOptions<'a>>, numbers: bool) -> Self {
        Self { hook, html, numbers, in_link: false, missing_hl: false, footnotes: Footnotes::default() }
    }
    fn run(&mut self, doc: &'a Document, out: &mut String) -> Result<(), String> { self.blocks(&doc.blocks, out)?; self.write_footnotes(&doc.footnotes, out) }
    fn blocks(&mut self, blocks: &'a [Block], out: &mut String) -> Result<(), String> { for block in blocks { self.block(block, out)?; } Ok(()) }

    /// Let the hook replace what `node` has written to `out` since `start`.
    fn overridden(&self, node: EncodeNode<'_>, start: usize, out: &mut String) -> Result<(), String> {
        if let Some(hook) = self.hook && let Some(html) = hook(node, &out[start..], self.in_link)? { out.replace_range(start.., &html); }
        Ok(())
    }

    fn raw(&self, format: &str, text: &str, block: bool, out: &mut String) {
        if self.html.is_some() { if format == "html" { out.push_str(text); } return; }
        data_script(&[("type", "application/vnd.mdhtml.raw"), ("data-format", format)], text, out);
        if block { out.push('\n'); }
    }

    fn block(&mut self, block: &'a Block, out: &mut String) -> Result<(), String> {
        let (start, prev) = (out.len(), self.in_link);
        self.in_link |= matches!(block, Block::Element { tag, .. } if tag == "a");
        match block {
            Block::Operation(operation) => {
                self.in_link = prev;
                self.operation(operation, "block", None, out)?;
                out.push('\n');
                return Ok(());
            }
            Block::Element { tag, attrs, children } if children.is_empty() || crate::block::is_md_phrasing_html_tag(tag) => {
                open_tag(tag, attrs, out);
                self.blocks(children, out)?;
                write_close(tag, out);
            }
            Block::Element { tag, attrs, children } => self.container(tag, attrs, children, out)?,
            Block::BlockQuote { attrs, children } => self.container("blockquote", attrs, children, out)?,
            Block::Div { attrs, children } => self.container("div", attrs, children, out)?,
            Block::Panel(panel) => self.panel(panel, out)?,
            Block::Paragraph { attrs, children } => self.inline_line("p", attrs, children, out)?,
            Block::Plain { children } => self.inlines(children, out)?,
            Block::Heading { level, attrs, children, number } => {
                let tag = format!("h{level}");
                open_tag(&tag, attrs, out);
                if self.numbers && let Some(number) = number {
                    number_span("heading-number", &number.display, out);
                    out.push(' ');
                }
                self.inlines(children, out)?;
                close_line(&tag, out);
            }
            Block::List { attrs, ordered, start, items } => self.list(attrs, *ordered, *start, items, out)?,
            Block::DefinitionList { attrs, items } => self.definition_list(attrs, items, out)?,
            Block::Bibliography { attrs, entries } => {
                let mut div = attrs.clone();
                if !div.has_class("bibliography") { div.classes.insert(0, "bibliography".into()); }
                open_line("div", &div, out);
                out.push_str("<dl>\n");
                for entry in entries {
                    let mut dt = entry.attrs.clone();
                    if let Some(year) = &entry.year { dt.set_pair("year", year); }
                    self.inline_line("dt", &dt, &entry.author, out)?;
                    open_tag("dd", &Attr::default(), out);
                    self.blocks(&entry.body, out)?;
                    close_line("dd", out);
                }
                out.push_str("</dl>\n</div>\n");
            }
            Block::CodeBlock { attrs, lang, text } => match self.html {
                Some(opts) => crate::export_html::code_block(opts, attrs, lang.as_deref(), text, out, &mut self.missing_hl)?,
                None => {
                    write_code(attrs, lang.as_deref(), None, text, out);
                    out.push('\n');
                }
            },
            Block::Raw { format, text } => self.raw(format, text, true, out),
            Block::Script { lang, text } if self.html.is_none() => {
                data_script(&[("type", &format!("text/{lang}-block"))], text, out);
                out.push('\n');
            }
            Block::Script { .. } => {}
            Block::Html { raw } => { out.push_str(raw); if !raw.ends_with('\n') { out.push('\n'); } }
            Block::ThematicBreak { attrs } => {
                out.push_str("<hr");
                attrs_html(attrs, out);
                out.push_str(" />\n");
            }
            Block::Table { attrs, head, rows, foot, caption, number } => self.table(attrs, head, rows, foot, caption, number.as_ref(), out)?,
            Block::Figure { attrs, caption, body, number } => {
                open_line("figure", attrs, out);
                self.content(body, out)?;
                if !out.ends_with('\n') { out.push('\n'); }
                self.caption("figcaption", caption, number.as_ref(), out)?;
                close_line("figure", out);
            }
            Block::Math { attrs, tex, number } => {
                math("div", attrs, true, &numbered_tex(tex, number.as_ref().filter(|_| self.numbers)), out);
                out.push('\n');
            }
        }
        self.in_link = prev;
        self.overridden(EncodeNode::Block(block), start, out)
    }

    fn panel(&mut self, panel: &'a Panel, out: &mut String) -> Result<(), String> {
        let folds = self.html.is_some() && panel.disclosure != Disclosure::Fixed;
        let (tag, title_tag) = if folds { ("details", "summary") } else { ("div", "header") };
        let mut attrs = panel.attrs.clone();
        attrs.set_pair("data-panel", "");
        if !panel.kind.is_empty() { attrs.set_pair("data-callout", &panel.kind); }
        attrs.set_pair("data-disclosure", panel.disclosure.as_str());
        if folds && panel.disclosure == Disclosure::Open { attrs.set_pair("open", ""); }
        open_line(tag, &attrs, out);
        if let Some(title) = &panel.title { self.inline_line(title_tag, &title.attrs, &title.children, out)?; }
        else if self.html.is_some() {
            let label = panel.label();
            if !label.is_empty() {
                open_tag(title_tag, &Attr::default(), out);
                escape_text(&label, out);
                close_line(title_tag, out);
            }
        }
        self.blocks(&panel.body, out)?;
        close_line(tag, out);
        Ok(())
    }

    fn table(
        &mut self, attrs: &Attr, head: &'a [TableEntry], rows: &'a [TableEntry], foot: &'a [TableEntry], caption: &'a [Inline], number: Option<&AssignedNumber>,
        out: &mut String) -> Result<(), String> {
        let columns = std::cell::LazyCell::new(|| crate::ast::table_columns(head, rows, foot));
        let widths = if self.html.is_some() {
            let mut attrs = attrs.clone();
            let widths = crate::export_html::table_layout(&mut attrs);
            open_line("table", &attrs, out);
            widths
        } else { open_line("table", attrs, out); None };
        self.caption("caption", caption, number, out)?;
        if let Some(widths) = widths { crate::export_html::colgroup(&widths, *columns, out)?; }
        for (tag, entries) in [("thead", head), ("tbody", rows), ("tfoot", foot)] {
            if entries.is_empty() { continue; }
            open_line(tag, &Attr::default(), out);
            for entry in entries {
                match entry {
                    TableEntry::Row(row) => self.table_row(row, out)?,
                    TableEntry::Operation(op) => {
                        self.operation(op, "row", Some(*columns), out)?;
                        out.push('\n');
                    }
                }
            }
            close_line(tag, out);
        }
        close_line("table", out);
        Ok(())
    }

    fn definition_list(&mut self, attrs: &Attr, items: &'a [DefinitionItem], out: &mut String) -> Result<(), String> {
        open_line("dl", attrs, out);
        for item in items {
            for term in &item.terms { self.inline_line("dt", &term.attrs, &term.inlines, out)?; }
            for definition in &item.definitions {
                open_tag("dd", &Attr::default(), out);
                self.blocks(definition, out)?;
                close_line("dd", out);
            }
        }
        close_line("dl", out);
        Ok(())
    }

    /// An element with its tags on lines of their own.
    fn container(&mut self, tag: &str, attrs: &Attr, children: &'a [Block], out: &mut String) -> Result<(), String> {
        open_line(tag, attrs, out);
        self.blocks(children, out)?;
        if !out.ends_with('\n') { out.push('\n'); }
        close_line(tag, out);
        Ok(())
    }

    fn list(&mut self, attrs: &Attr, ordered: bool, start: usize, items: &'a [ListItem], out: &mut String) -> Result<(), String> {
        let tag = if ordered { "ol" } else { "ul" };
        let mut attrs = attrs.clone();
        if items.iter().any(|item| item.checked.is_some()) { attrs.push_class("task-list"); }
        if ordered && start != 1 { attrs.set_pair("start", start.to_string()); }
        open_line(tag, &attrs, out);
        for item in items {
            open_tag("li", &item.attrs, out);
            if let Some(checked) = item.checked {
                out.push_str(checkbox(checked));
                out.push(' ');
            }
            self.blocks(&item.blocks, out)?;
            close_line("li", out);
        }
        close_line(tag, out);
        Ok(())
    }

    fn caption(&mut self, tag: &str, caption: &'a [Inline], number: Option<&AssignedNumber>, out: &mut String) -> Result<(), String> {
        let number = number.filter(|_| self.numbers);
        if caption.is_empty() && number.is_none() { return Ok(()); }
        open_tag(tag, &Attr::default(), out);
        if let Some(number) = number { number_span("caption-label", &number.display, out); if !caption.is_empty() { out.push_str(": "); } }
        self.inlines(caption, out)?;
        close_line(tag, out);
        Ok(())
    }

    fn table_row(&mut self, row: &'a TableRow, out: &mut String) -> Result<(), String> {
        open_tag("tr", &row.attrs, out);
        for cell in &row.cells {
            let cell_tag = open_cell(cell, out);
            self.blocks(&cell.content, out)?;
            write_close(cell_tag, out);
        }
        close_line("tr", out);
        Ok(())
    }

    /// Write `blocks`, without the `p` tags of a plain paragraph or image that is all of them.
    fn content(&mut self, blocks: &'a [Block], out: &mut String) -> Result<(), String> {
        if let [block @ Block::Paragraph { attrs, children }] = blocks && attrs.is_empty()
            && !matches!(children.as_slice(), [Inline::Operation(_) | Inline::Html(_)]) {
                let start = out.len();
                self.inlines(children, out)?;
                self.overridden(EncodeNode::Block(block), start, out)
            } else { self.blocks(blocks, out) }
    }

    fn inlines(&mut self, items: &'a [Inline], out: &mut String) -> Result<(), String> { for item in items { self.inline(item, out)?; } Ok(()) }

    fn inline(&mut self, item: &'a Inline, out: &mut String) -> Result<(), String> {
        let (start, prev) = (out.len(), self.in_link);
        self.in_link |= matches!(item, Inline::Link { .. }) || matches!(item, Inline::Element { tag, .. } if tag == "a");
        match item {
            Inline::Operation(operation) => { self.in_link = prev; return self.operation(operation, "inline", None, out); }
            Inline::Element { tag, attrs, children } => self.inline_element(tag, attrs, children, out)?,
            Inline::Reference { attrs, items } => self.reference(attrs, items, out),
            Inline::Text(text) => escape_text(text, out),
            Inline::SoftBreak => out.push('\n'),
            Inline::HardBreak => out.push_str("<br />\n"),
            Inline::Emph { attrs, children } => self.inline_element("em", attrs, children, out)?,
            Inline::Strong { attrs, children } => self.inline_element("strong", attrs, children, out)?,
            Inline::Strike { attrs, children } => self.inline_element("del", attrs, children, out)?,
            Inline::Superscript { attrs, children } => self.inline_element("sup", attrs, children, out)?,
            Inline::Subscript { attrs, children } => self.inline_element("sub", attrs, children, out)?,
            Inline::Highlight { attrs, children } => self.inline_element("mark", attrs, children, out)?,
            Inline::Span { attrs, children } => self.inline_element("span", attrs, children, out)?,
            Inline::Code { attrs, text } => {
                open_tag("code", attrs, out);
                escape_text(text, out);
                out.push_str("</code>");
            }
            Inline::Link { attrs, children, url, title } => {
                out.push_str("<a");
                url_attribute("href", url, out);
                if let Some(title) = title { attribute("title", title, out); }
                attrs_html_except(attrs, if title.is_some() { &["href", "title"] } else { &["href"] }, out);
                out.push('>');
                self.inlines(children, out)?;
                out.push_str("</a>");
            }
            Inline::Image { attrs, alt, url, title } => {
                out.push_str("<img");
                url_attribute("src", url, out);
                attribute("alt", alt, out);
                if let Some(title) = title { attribute("title", title, out); }
                attrs_html_except(attrs, if title.is_some() { &["src", "alt", "title"] } else { &["src", "alt"] }, out);
                out.push_str(" />");
            }
            Inline::Html(raw) => out.push_str(raw),
            Inline::Math { attrs, tex } => math("span", attrs, false, tex, out),
            Inline::FootnoteRef { label } => self.footnote_ref(label, out),
            Inline::Raw { format, text } => self.raw(format, text, false, out),
        }
        self.in_link = prev;
        self.overridden(EncodeNode::Inline(item), start, out)
    }

    fn reference(&self, attrs: &Attr, items: &[Reference], out: &mut String) {
        let group = items.len() > 1;
        if group {
            out.push_str("<span data-refs");
            attrs_html_except(attrs, &["data-refs"], out);
            out.push('>');
        }
        for reference in items {
            out.push_str("<a");
            attribute("href", &format!("#{}", reference.target), out);
            attribute("data-ref", &reference.tokens.join(" "), out);
            if !reference.suffix.is_empty() { attribute("data-suffix", &reference.suffix, out); }
            if !group { attrs_html_except(attrs, &["href", "data-ref", "data-suffix"], out); }
            out.push('>');
            escape_text(&reference.prefix, out);
            out.push_str("</a>");
        }
        if group { out.push_str("</span>"); }
    }

    fn inline_element(&mut self, tag: &str, attrs: &Attr, children: &'a [Inline], out: &mut String) -> Result<(), String> {
        open_tag(tag, attrs, out);
        self.inlines(children, out)?;
        write_close(tag, out);
        Ok(())
    }

    fn inline_line(&mut self, tag: &str, attrs: &Attr, children: &'a [Inline], out: &mut String) -> Result<(), String> {
        self.inline_element(tag, attrs, children, out)?;
        out.push('\n');
        Ok(())
    }

    fn operation(&mut self, operation: &'a Operation, form: &'static str, columns: Option<usize>, out: &mut String) -> Result<(), String> {
        let start = out.len();
        out.push_str("<template");
        attribute("data-op", &format!("{}:{}", operation.syntax, operation.action), out);
        attribute("data-name", &operation.name, out);
        if let Some(columns) = columns { attribute("data-columns", &columns.to_string(), out); }
        out.push('>');
        let mut inert = Renderer::new(None, None, false);
        for (i, arg) in operation.args.iter().enumerate() {
            out.push_str("<div data-arg");
            if let Some(name) = &arg.name { attribute("data-name", name, out); }
            if operation.content == Some(i) { out.push_str(" data-content"); }
            out.push('>');
            inert.content(&arg.content, out)?;
            out.push_str("</div>");
        }
        out.push_str("</template>");
        self.overridden(EncodeNode::Operation(operation, form, columns), start, out)
    }

    fn write_note_attr(&self, name: &str, id: &str, out: &mut String) {
        let prefixed = self.html.map(|opts| opts.prefixed(id));
        let value = prefixed.as_deref().unwrap_or(id);
        if name == "href" { attribute(name, &format!("#{value}"), out); } else {
            attribute(name, value, out);
            if prefixed.is_some() { attribute("data-id", id, out); }
        }
    }

    fn footnote_ref(&mut self, label: &'a str, out: &mut String) {
        let (number, count) = self.footnotes.record_ref(label);
        out.push_str("<sup");
        self.write_note_attr("id", &footnote_ref_id(label, count), out);
        out.push_str("><a");
        self.write_note_attr("href", &footnote_id(label), out);
        write!(out, r#" class="footnote-ref" role="doc-noteref">{number}</a></sup>"#).unwrap();
    }

    fn write_footnotes(&mut self, notes: &'a [Footnote], out: &mut String) -> Result<(), String> {
        if notes.is_empty() { return Ok(()); }
        let mut definitions = HashMap::with_capacity(notes.len());
        for note in notes {
            self.footnotes.number(&note.label);
            definitions.entry(note.label.as_str()).or_insert(note);
        }
        // A note's body can refer to notes not numbered yet.
        let mut bodies = Vec::new();
        let mut index = 0;
        while index < self.footnotes.items.len() {
            if let Some(definition) = definitions.get(self.footnotes.items[index].0) {
                let mut body = String::new();
                self.blocks(&definition.blocks, &mut body)?;
                bodies.push((index, body));
            }
            index += 1;
        }
        if bodies.is_empty() { return Ok(()); }
        out.push_str("<section class=\"footnotes\" role=\"doc-endnotes\">\n<ol>\n");
        let mut expected = 1;
        for (index, body) in bodies {
            let (label, count) = self.footnotes.items[index];
            let number = index + 1;
            out.push_str("<li");
            if number != expected { write!(out, " value=\"{number}\"").unwrap(); }
            expected = number + 1;
            self.write_note_attr("id", &footnote_id(label), out);
            write!(out, ">\n{body}").unwrap();
            for n in 1..=count {
                let nth = if n > 1 { format!("<sup>{n}</sup>") } else { String::new() };
                out.push_str(" <a");
                self.write_note_attr("href", &footnote_ref_id(label, n), out);
                write!(out, r#" class="footnote-backref" role="doc-backlink">↩{nth}</a>"#).unwrap();
            }
            close_line("li", out);
        }
        out.push_str("</ol>\n</section>\n");
        Ok(())
    }
}

pub(crate) fn write_code(attrs: &Attr, lang: Option<&str>, html: Option<&str>, text: &str, out: &mut String) {
    open_tag("pre", attrs, out);
    out.push_str("<code");
    if let Some(lang) = lang { attribute("class", &format!("language-{lang}"), out); }
    out.push('>');
    if let Some(html) = html { out.push_str(html); }
    else { escape_text(text, out); }
    out.push_str("</code></pre>");
}

pub(crate) fn open_cell(cell: &TableCell, out: &mut String) -> &'static str {
    let tag = if cell.header { "th" } else { "td" };
    if cell.align == Align::None { open_tag(tag, &cell.attrs, out); } else {
        let mut attrs = cell.attrs.clone();
        attrs.set_pair("align", cell.align.as_str());
        open_tag(tag, &attrs, out);
    }
    tag
}

type ColumnWidth<'a> = (&'a str, Option<f64>);

/// Parse fixed lengths and fractional weights. For a table, require one width per logical column.
pub fn parse_colwidths(widths: &str, columns: Option<usize>) -> Result<(Vec<ColumnWidth<'_>>, f64), String> {
    let fraction = |width: &str| width.strip_suffix("fr").map(str::parse::<f64>).transpose().map_err(|_| format!("bad colwidths value {width:?}"));
    let tracks = widths.split_whitespace().map(|width| Ok((width, fraction(width)?))).collect::<Result<Vec<_>, String>>()?;
    if let Some(n) = columns && n != tracks.len() { return Err(format!("colwidths must have one entry per column: expected {n}, got {}", tracks.len())); }
    let mut weights = tracks.iter().filter_map(|(_, fraction)| *fraction);
    let total: f64 = weights.clone().sum();
    if !total.is_finite() || weights.any(|v| v < 0.0 || total == 0.0) {
        return Err(format!("colwidths weights must be nonnegative with a positive finite sum: {widths:?}"));
    }
    Ok((tracks, total))
}

pub fn open_tag(tag: &str, attrs: &Attr, out: &mut String) {
    out.push('<');
    out.push_str(tag);
    attrs_html(attrs, out);
    out.push('>');
}

pub(crate) fn open_line(tag: &str, attrs: &Attr, out: &mut String) {
    open_tag(tag, attrs, out);
    out.push('\n');
}
pub(crate) fn close_line(tag: &str, out: &mut String) {
    write_close(tag, out);
    out.push('\n');
}

fn number_span(class: &str, number: &str, out: &mut String) {
    write!(out, "<span class=\"{class}\">").unwrap();
    escape_text(number, out);
    out.push_str("</span>");
}

fn math(tag: &str, attrs: &Attr, display: bool, tex: &str, out: &mut String) {
    let mut attrs = attrs.clone();
    attrs.push_class("math");
    attrs.push_class(if display { "display" } else { "inline" });
    open_tag(tag, &attrs, out);
    escape_text(tex, out);
    write_close(tag, out);
}

/// A task list item's checkbox.
pub fn checkbox(checked: bool) -> &'static str {
    if checked { r#"<input type="checkbox" disabled="disabled" checked="checked" />"# } else { r#"<input type="checkbox" disabled="disabled" />"# }
}

pub(crate) fn footnote_ref_id(label: &str, idx: usize) -> String {
    let label = escape_fragment(label);
    if idx == 1 { format!("fnref-{label}") } else { format!("fnref-{label}-{idx}") }
}

pub(crate) fn footnote_id(label: &str) -> String { format!("fn-{}", escape_fragment(label)) }

fn escape_fragment(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            ch if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~' | '/' | '(' | ')') => { out.push(ch); }
            _ => percent_encode_char(ch, &mut out),
        }
    }
    out
}

pub(crate) fn attribute(name: &str, value: &str, out: &mut String) {
    write!(out, " {name}=\"").unwrap();
    escape_attr(value, out);
    out.push('"');
}

pub fn attrs_html(attr: &Attr, out: &mut String) { attrs_html_except(attr, &[], out); }

fn attrs_html_except(attr: &Attr, skip: &[&str], out: &mut String) {
    if let Some(id) = &attr.id { attribute("id", id, out); }
    if !attr.classes.is_empty() { attribute("class", &attr.classes.join(" "), out); }
    for (k, v) in &attr.pairs { if k != "id" && k != "class" && !skip.iter().any(|s| s.eq_ignore_ascii_case(k)) { attribute(k, v, out); } }
}

pub fn merge_attrs<'a>(base: impl IntoIterator<Item = (&'a str, &'a str)>, extra: &Attr) -> Attr {
    let mut attrs = Attr::default();
    for (k, v) in base { attrs.set_pair(k, v); }
    attrs.merge(extra);
    attrs
}

pub fn plain(items: &[Inline]) -> String { plain_with(items, true, &|_| String::new()) }

pub fn plain_blocks(blocks: &[Block]) -> String {
    fn push(out: &mut String, text: &str) {
        if text.is_empty() { return; }
        if !out.is_empty() { out.push('\n'); }
        out.push_str(text);
    }
    fn walk(blocks: &[Block], out: &mut String) {
        for block in blocks {
            match block {
                Block::CodeBlock { text, .. } | Block::Math { tex: text, .. } => push(out, text),
                _ => block.visit(|child| match child {
                    Child::Inlines(items) => push(out, &plain(items)), Child::Blocks(children, _) => walk(children, out), Child::Attr(_) => {}
                }),
            }
        }
    }
    let mut out = String::new();
    walk(blocks, &mut out);
    out
}

pub(crate) fn plain_with(items: &[Inline], include_alt: bool, footnote: &dyn Fn(&str) -> String) -> String {
    let mut out = String::new();
    for item in items {
        match item {
            Inline::Reference { items, .. } => {
                for reference in items {
                    out.push_str(&reference.prefix);
                    out.push_str(&reference.suffix);
                }
            }
            Inline::Text(text) | Inline::Code { text, .. } | Inline::Math { tex: text, .. } => out.push_str(text),
            Inline::SoftBreak | Inline::HardBreak => out.push(' '),
            Inline::Image { alt, .. } if include_alt => out.push_str(alt),
            Inline::FootnoteRef { label } => out.push_str(&footnote(label)),
            _ => { if let Some(children) = item.children() { out.push_str(&plain_with(children, include_alt, footnote)); } }
        }
    }
    out
}

pub fn escape_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch { '&' => out.push_str("&amp;"), '<' => out.push_str("&lt;"), '>' => out.push_str("&gt;"), _ => out.push(ch) }
    }
}

/// A script element that holds `text` as inert data, encoded when the text could itself end the element.
fn data_script(attrs: &[(&str, &str)], text: &str, out: &mut String) {
    out.push_str("<script");
    for (name, value) in attrs { attribute(name, value, out); }
    if raw_data_needs_encoding(text) {
        out.push_str(" data-encoding=\"html\">");
        escape_text(text, out);
    } else {
        out.push('>');
        out.push_str(text);
    }
    out.push_str("</script>");
}

fn raw_data_needs_encoding(text: &str) -> bool {
    let bytes = text.as_bytes();
    text.contains("<!--") || bytes.windows(7).any(|s| s.eq_ignore_ascii_case(b"<script")) || bytes.windows(8).any(|s| s.eq_ignore_ascii_case(b"</script"))
}

pub fn escape_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch { '&' => out.push_str("&amp;"), '<' => out.push_str("&lt;"), '>' => out.push_str("&gt;"), '"' => out.push_str("&quot;"), _ => out.push(ch) }
    }
}

pub(crate) fn write_close(tag: &str, out: &mut String) {
    if crate::block::is_void_html_tag(tag) { return; }
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
}

fn url_attribute(name: &str, s: &str, out: &mut String) {
    write!(out, " {name}=\"").unwrap();
    for ch in s.chars() {
        match ch {
            ' ' => out.push_str("%20"), '\\' => out.push_str("%5C"), '"' => out.push_str("%22"), '<' => out.push_str("%3C"), '>' => out.push_str("%3E"),
            '`' => out.push_str("%60"), '[' => out.push_str("%5B"), ']' => out.push_str("%5D"), ch if ch.is_control() => percent_encode_char(ch, out),
            ch if !ch.is_ascii() => { percent_encode_char(ch, out); } '&' => out.push_str("&amp;"), _ => out.push(ch)
        }
    }
    out.push('"');
}

fn percent_encode_char(ch: char, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut buf = [0u8; 4];
    for &byte in ch.encode_utf8(&mut buf).as_bytes() {
        out.push('%');
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
}
