//! Import a complete HTML5 body fragment into the semantic document model.
use crate::ast::*;
use crate::{Diagnostic, Options};
use fast5ever::{DOCUMENT, Dom, NodeData, NodeId, parse_fragment};

pub fn from_mdhtml(source: &str) -> Document { from_dom(&parse_fragment(source, "body")) }

fn has_raw_html(doc: &Document) -> bool {
    fn inlines(items: &[Inline]) -> bool { items.iter().any(|i| matches!(i, Inline::Html(_)) || i.children().is_some_and(|c| inlines(c))) }
    fn blocks(items: &[Block]) -> bool {
        items.iter().any(|b| {
            matches!(b, Block::Html { .. }) || b.contents().into_iter().any(|c| match c {
                Content::Inlines(items) => inlines(items), Content::Blocks(items) => blocks(items)
            })
        })
    }
    blocks(&doc.blocks) || doc.footnotes.iter().any(|note| blocks(&note.blocks))
}

pub fn from_dom(dom: &Dom) -> Document {
    let mut importer = Importer { dom, notes: Vec::new(), diagnostics: Vec::new() };
    let blocks = importer.blocks(DOCUMENT);
    Document { blocks, footnotes: importer.notes, diagnostics: importer.diagnostics, frontmatter: String::new() }
}

/// Parse Markdown, importing embedded HTML as one body fragment before callers see the document.
pub fn parse_md(source: &str, options: &Options) -> Document {
    let document = crate::parse(source, options);
    if !has_raw_html(&document) { return document; }
    let html = crate::render::encode_with(&document, &crate::render::keep, false, crate::render::Output::Import).unwrap();
    let mut normalized = from_mdhtml(html.trim_end_matches('\n'));
    normalized.frontmatter = document.frontmatter;
    normalized.diagnostics.splice(0..0, document.diagnostics);
    normalized
}

/// The language that a `code` element's `language-*` class names.
pub(crate) fn code_language(dom: &Dom, code: NodeId) -> Option<&str> { dom.attr(code, "class")?.split_whitespace().find_map(|s| s.strip_prefix("language-")) }

fn blank(dom: &Dom, id: NodeId) -> bool { matches!(&dom.get(id).data, NodeData::Text { contents } if contents.trim().is_empty()) }

fn script_lang(dom: &Dom, id: NodeId) -> Option<&str> { dom.attr(id, "type")?.strip_prefix("text/")?.strip_suffix("-block") }

fn is_carrier_tag(tag: &str) -> bool { matches!(tag, "script" | "template" | "base" | "link" | "meta" | "style" | "title") }

fn footnote_ref_label(dom: &Dom, id: NodeId) -> Option<&str> {
    dom.children(id).iter().filter(|&&c| dom.has_class(c, "footnote-ref")).find_map(|&c| dom.attr(c, "href")?.strip_prefix("#fn-"))
}

/// The child of `id`, if it has only one that isn't blank.
fn only_child(dom: &Dom, id: NodeId) -> Option<NodeId> {
    let mut nonblank = dom.children(id).iter().copied().filter(|&c| !blank(dom, c));
    nonblank.next().filter(|_| nonblank.next().is_none())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Ignore, Block, Carrier, Inline }

fn role(dom: &Dom, id: NodeId) -> Role {
    if let NodeData::Text { contents } = &dom.get(id).data { return if contents.trim().is_empty() { Role::Ignore } else { Role::Inline }; }
    let Some(tag) = dom.tag(id) else { return Role::Carrier; };
    match tag {
        "a" if dom.has_class(id, "footnote-backref") => Role::Ignore,
        "p" | "blockquote" | "hr" | "ul" | "ol" | "pre" | "table" | "figure" | "dl" | "div" | "section" | "details" | "h1" | "h2" | "h3" | "h4" | "h5"
        | "h6" => Role::Block, "script" if script_lang(dom, id).is_some() => Role::Block, t if is_carrier_tag(t) => Role::Carrier,
        "br" | "code" | "img" => Role::Inline, "span" if dom.has_class(id, "math") => Role::Inline,
        "input" if dom.attr(id, "type") == Some("checkbox") => Role::Inline, "sup" if footnote_ref_label(dom, id).is_some() => Role::Inline,
        _ if tag.contains('-') || dom.children(id).iter().any(|&c| role(dom, c) == Role::Block) => Role::Block, _ => Role::Inline
    }
}

struct Importer<'a> { dom: &'a Dom, notes: Vec<Footnote>, diagnostics: Vec<Diagnostic> }

fn node_attrs(dom: &Dom, id: NodeId, skip: &[&str]) -> Attr {
    let mut result = Attr::default();
    for (key, value) in dom.attrs(id) { let key = fast5ever::attr_name(key); if !skip.contains(&key.as_ref()) { result.set_pair(key.as_ref(), value); } }
    result
}

impl<'a> Importer<'a> {
    fn attrs(&self, id: NodeId, skip: &[&str]) -> Attr { node_attrs(self.dom, id, skip) }
    fn attr(&self, id: NodeId, name: &str) -> &'a str { self.dom.attr(id, name).unwrap_or("") }
    fn math_attrs(&self, id: NodeId) -> Attr {
        let mut attrs = self.attrs(id, &[]);
        attrs.classes.retain(|c| !matches!(c.as_str(), "math" | "inline" | "display"));
        attrs
    }
    fn payload(&mut self, id: NodeId) -> String {
        let text = self.dom.to_text(id);
        let (value, warning) = crate::resolve::decode_raw(&text, self.dom.attr(id, "data-encoding"));
        if let Some(warning) = warning { self.diagnostics.push(Diagnostic::warning("raw", warning)); }
        value.unwrap_or_default()
    }
    fn blocks(&mut self, id: NodeId) -> Vec<Block> { self.block_nodes(self.dom.children(id), matches!(self.dom.tag(id), Some("td" | "th" | "dd")), false) }
    fn flow_blocks(&mut self, id: NodeId) -> Vec<Block> { self.block_nodes(self.dom.children(id), false, true) }
    fn blocks_without(&mut self, id: NodeId, skip: Option<NodeId>) -> Vec<Block> {
        let body: Vec<_> = self.dom.children(id).iter().copied().filter(|&c| Some(c) != skip).collect();
        self.block_nodes(&body, false, false)
    }
    fn carrier<T>(&mut self, id: NodeId, raw: fn(String, String) -> T, op: fn(Operation) -> T, html: fn(String) -> T) -> T {
        match self.dom.tag(id) {
            Some("script") if self.dom.attr(id, "type") == Some("application/vnd.mdhtml.raw") => raw(self.attr(id, "data-format").into(), self.payload(id)),
            Some("template") if let Some(a) = self.dom.attr(id, "data-op") => self.operation(id, a).map_or_else(|| html(self.dom.to_html(id)), op),
            _ => html(self.dom.to_html(id)),
        }
    }
    fn block_nodes(&mut self, ids: &[NodeId], inline_carriers: bool, plain: bool) -> Vec<Block> {
        let (mut out, mut at) = (Vec::new(), 0);
        while at < ids.len() {
            let first = role(self.dom, ids[at]);
            if first == Role::Ignore { at += 1; continue; }
            if first == Role::Block {
                out.extend(self.block(ids[at]));
                at += 1;
                continue;
            }
            let (start, mut has_inline) = (at, first == Role::Inline);
            at += 1;
            while at < ids.len() {
                match role(self.dom, ids[at]) { Role::Block => break, Role::Inline => has_inline = true, _ => {} }
                at += 1;
            }
            let run = &ids[start..at];
            if !inline_carriers && !has_inline {
                out.extend(
                    run.iter().copied().filter(|&id| role(self.dom, id) == Role::Carrier)
                        .map(|id| self.carrier(id, |format, text| Block::Raw { format, text }, Block::Operation, |raw| Block::Html { raw })));
            } else {
                let children = self.prose(run);
                out.push(if plain || inline_carriers { Block::Plain { children } } else { Block::Paragraph { attrs: Attr::default(), children } });
            }
        }
        out
    }
    fn block(&mut self, id: NodeId) -> Option<Block> {
        let dom = self.dom;
        let tag = dom.tag(id)?;
        let attrs = || node_attrs(dom, id, &[]);
        Some(match tag {
            "p" => Block::Paragraph { attrs: attrs(), children: self.prose_of(id) },
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                Block::Heading { attrs: attrs(), level: tag.as_bytes()[1] - b'0', children: self.prose_of(id), number: None }
            }
            "blockquote" => Block::BlockQuote { attrs: attrs(), children: self.blocks(id) },
            "hr" => Block::ThematicBreak { attrs: attrs() },
            "div" if dom.attr(id, "data-panel").is_some() => {
                let mut panel = Panel::from_attrs(&attrs())?;
                let title = dom.element_children(id).first().copied().filter(|&c| dom.tag(c) == Some("header"));
                panel.title = title.map(|t| PanelTitle { attrs: self.attrs(t, &[]), children: self.prose_of(t) });
                panel.body = self.blocks_without(id, title);
                Block::Panel(panel)
            }
            "div" if dom.has_class(id, "bibliography") => bibliography_block(attrs(), self.blocks(id)),
            "div" if dom.has_class(id, "math") => Block::Math { attrs: self.math_attrs(id), tex: dom.to_text(id), number: None },
            "div" => Block::Div { attrs: attrs(), children: self.flow_blocks(id) },
            "pre" => {
                let code = only_child(dom, id).filter(|&c| dom.tag(c) == Some("code"));
                Block::CodeBlock { attrs: attrs(), lang: code.and_then(|c| code_language(dom, c)).map(str::to_string), text: dom.to_text(code.unwrap_or(id)) }
            }
            "script" if let Some(lang) = script_lang(dom, id) => Block::Script { lang: lang.into(), text: self.payload(id) },
            "ul" | "ol" => {
                let items: Vec<_> = dom.element_children(id).into_iter().filter(|&c| dom.tag(c) == Some("li")).map(|item| {
                    let raw = dom.children(item);
                    let (checked, children) = match &raw[raw.iter().take_while(|&&c| blank(dom, c)).count()..] {
                        [first, rest @ ..] if dom.tag(*first) == Some("input") && dom.attr(*first, "type") == Some("checkbox") => {
                            (Some(dom.attr(*first, "checked").is_some()), rest)
                        }
                        _ => (None, raw),
                    };
                    ListItem { attrs: self.attrs(item, &[]), checked, blocks: self.block_nodes(children, false, true) }
                }).collect();
                let mut attrs = self.attrs(id, &["start"]);
                if items.iter().any(|item| item.checked.is_some()) { attrs.classes.retain(|c| c != "task-list"); }
                Block::List { attrs, ordered: tag == "ol", start: self.attr(id, "start").parse().unwrap_or(1), items }
            }
            "table" => self.table(id),
            "figure" => {
                let title = dom.element_children(id).into_iter().find(|&c| dom.tag(c) == Some("figcaption"));
                let body = self.blocks_without(id, title);
                Block::Figure { attrs: attrs(), caption: title.map(|t| self.prose_of(t)).unwrap_or_default(), body, number: None }
            }
            "dl" => {
                let is_term = |&id: &NodeId| dom.tag(id) == Some("dt");
                let entries: Vec<_> = dom.element_children(id).into_iter().filter(|id| is_term(id) || dom.tag(*id) == Some("dd")).collect();
                // A term after a definition starts the next item.
                let items = entries.chunk_by(|a, b| is_term(a) || !is_term(b)).map(|item| {
                    let (terms, definitions) = item.split_at(item.partition_point(is_term));
                    DefinitionItem { terms: terms.iter().map(|&id| DefinitionTerm { attrs: self.attrs(id, &[]), inlines: self.prose_of(id) }).collect(),
                        definitions: definitions.iter().map(|&id| self.blocks(id)).collect() }
                }).collect();
                Block::DefinitionList { attrs: attrs(), items }
            }
            "section" if dom.has_class(id, "footnotes") => {
                for ol in dom.element_children(id).into_iter().filter(|&c| dom.tag(c) == Some("ol")) {
                    for item in dom.element_children(ol).into_iter().filter(|&c| dom.tag(c) == Some("li")) {
                        if let Some(label) = dom.attr(item, "id").and_then(|s| s.strip_prefix("fn-")) {
                            let blocks = self.flow_blocks(item);
                            self.notes.push(Footnote { label: unescape(label), blocks });
                        }
                    }
                }
                return None;
            }
            tag => Block::Element { tag: tag.into(), attrs: attrs(), children: self.flow_blocks(id) },
        })
    }
    fn table(&mut self, id: NodeId) -> Block {
        let dom = self.dom;
        let (mut head, mut rows, mut foot) = (Vec::new(), Vec::new(), Vec::new());
        let mut push_row = |section: &str, row: NodeId| -> bool {
            let entry = if dom.tag(row) == Some("template") && let Some(op_attr) = dom.attr(row, "data-op") {
                let Some(op) = self.operation(row, op_attr) else { return false };
                TableEntry::Operation(op)
            } else {
                let cells = dom.children(row).iter().copied().filter(|&c| matches!(dom.tag(c), Some("td" | "th"))).map(|cell| {
                    let align = match self.attr(cell, "align") { "left" => Align::Left, "center" => Align::Center, "right" => Align::Right, _ => Align::None };
                    TableCell { attrs: self.attrs(cell, &["align"]), align, content: self.blocks(cell) }
                }).collect();
                TableEntry::Row(TableRow { attrs: self.attrs(row, &[]), cells })
            };
            match section { "thead" => head.push(entry), "tfoot" => foot.push(entry), _ => rows.push(entry) }
            true
        };
        for &child in dom.children(id) {
            match dom.tag(child) {
                Some(section @ ("thead" | "tbody" | "tfoot")) => {
                    for row in dom.element_children(child) {
                        if matches!(dom.tag(row), Some("tr" | "template")) && !push_row(section, row) { return Block::Html { raw: dom.to_html(id) }; }
                    }
                }
                Some("tr" | "template") => { if !push_row("tbody", child) { return Block::Html { raw: dom.to_html(id) }; } }
                _ => {}
            }
        }
        let aligns = head.iter().find_map(|e| match e {
            TableEntry::Row(row) => Some(row.cells.iter().map(|c| c.align).collect()), _ => None
        }).unwrap_or_default();
        let caption = dom.element_children(id).into_iter().find(|&c| dom.tag(c) == Some("caption")).map(|c| self.prose_of(c)).unwrap_or_default();
        Block::Table { attrs: self.attrs(id, &[]), aligns, head, rows, foot, caption, number: None }
    }
    fn inlines(&mut self, id: NodeId) -> Vec<Inline> { self.inline_nodes(self.dom.children(id)) }
    fn prose_of(&mut self, id: NodeId) -> Vec<Inline> { self.prose(self.dom.children(id)) }
    fn prose(&mut self, ids: &[NodeId]) -> Vec<Inline> {
        let mut items = self.inline_nodes(ids);
        let space = |item: &Inline| matches!(item, Inline::Text(text) if text.trim_matches(' ').is_empty());
        let start = items.iter().position(|item| !space(item)).unwrap_or(items.len());
        let end = items.iter().rposition(|item| !space(item)).map_or(start, |i| i + 1);
        items.truncate(end);
        items.drain(..start);
        if let Some(Inline::Text(text)) = items.first_mut() { *text = text.trim_start_matches(' ').into(); }
        if let Some(Inline::Text(text)) = items.last_mut() { *text = text.trim_end_matches(' ').into(); }
        items.retain(|item| !matches!(item, Inline::Text(text) if text.is_empty()));
        items
    }
    fn inline_nodes(&mut self, ids: &[NodeId]) -> Vec<Inline> { ids.iter().filter_map(|&id| self.inline(id)).collect() }
    fn inline(&mut self, id: NodeId) -> Option<Inline> {
        let dom = self.dom;
        if let NodeData::Text { contents } = &dom.get(id).data {
            let text = contents.chars().map(|ch| if matches!(ch, '\t' | '\n' | '\r' | '\x0c') { ' ' } else { ch }).collect();
            return Some(Inline::Text(text));
        }
        let Some(tag) = dom.tag(id) else { return Some(Inline::Html(dom.to_html(id))); };
        let attrs = || node_attrs(dom, id, &[]);
        Some(match tag {
            "em" | "i" => Inline::Emph { attrs: attrs(), children: self.inlines(id) },
            "strong" | "b" => Inline::Strong { attrs: attrs(), children: self.inlines(id) },
            "del" | "s" => Inline::Strike { attrs: attrs(), children: self.inlines(id) },
            "mark" => Inline::Highlight { attrs: attrs(), children: self.inlines(id) },
            "sup" if let Some(note) = footnote_ref_label(dom, id) => Inline::FootnoteRef { label: unescape(note) },
            "sup" => Inline::Superscript { attrs: attrs(), children: self.inlines(id) },
            "sub" => Inline::Subscript { attrs: attrs(), children: self.inlines(id) },
            "code" => Inline::Code { attrs: attrs(), text: dom.to_text(id) },
            "div" | "span" if dom.has_class(id, "math") => {
                // Markdown has no displayed formula inside a paragraph, so TeX says it.
                let display = if tag == "div" || dom.has_class(id, "display") { "\\displaystyle " } else { "" };
                Inline::Math { attrs: self.math_attrs(id), tex: format!("{display}{}", dom.to_text(id)) }
            }
            "a" if dom.has_class(id, "footnote-backref") => return None,
            "a" if dom.attr(id, "data-ref").is_some() => {
                Inline::Reference { attrs: self.attrs(id, &["href", "data-ref", "data-suffix"]), items: vec![self.reference(id)] }
            }
            "span" if dom.attr(id, "data-refs").is_some() => {
                Inline::Reference { attrs: self.attrs(id, &["data-refs"]), items: dom.element_children(id).into_iter().map(|id| self.reference(id)).collect() }
            }
            "a" if let Some(href) = dom.attr(id, "href") => Inline::Link { attrs: self.attrs(id, &["href", "title"]), url: href.into(),
                title: dom.attr(id, "title").map(str::to_string), children: self.inlines(id) },
            "img" => Inline::Image { attrs: self.attrs(id, &["src", "alt", "title"]), alt: self.attr(id, "alt").into(), url: self.attr(id, "src").into(),
                title: dom.attr(id, "title").map(str::to_string) },
            "span" => Inline::Span { attrs: attrs(), children: self.inlines(id) },
            "br" => match attrs() { a if a.is_empty() => Inline::HardBreak, attrs => Inline::Element { tag: "br".into(), attrs, children: Vec::new() } },
            t if is_carrier_tag(t) => self.carrier(id, |format, text| Inline::Raw { format, text }, Inline::Operation, Inline::Html),
            tag => Inline::Element { tag: tag.into(), attrs: attrs(), children: self.inlines(id) },
        })
    }
    fn reference(&self, id: NodeId) -> Reference {
        Reference { target: self.dom.attr(id, "href").unwrap_or("#").trim_start_matches('#').into(),
            tokens: self.attr(id, "data-ref").split_whitespace().map(str::to_string).collect(), prefix: self.dom.to_text(id),
            suffix: self.attr(id, "data-suffix").into() }
    }
    fn operation(&mut self, id: NodeId, op_attr: &str) -> Option<Operation> {
        let (syntax, action) = op_attr.split_once(':').unwrap_or(("", "unknown"));
        let mut args = Vec::new();
        let mut selected = None;
        if let NodeData::Element { template_contents: Some(content), .. } = self.dom.get(id).data {
            let children = self.dom.children(content);
            let marked = children.iter().any(|&id| self.dom.attr(id, "data-arg").is_some() || self.dom.attr(id, "data-content").is_some());
            if marked {
                for &child in children {
                    if blank(self.dom, child) { continue; }
                    if self.dom.attr(child, "data-content").is_some() {
                        if selected.replace(args.len()).is_some() { return None; }
                    } else if self.dom.attr(child, "data-arg").is_none() { return None; }
                    args.push(OperationArg { name: self.dom.attr(child, "data-name").map(str::to_string), content: self.blocks(child) });
                }
            } else if children.iter().any(|&id| !matches!(self.dom.get(id).data, NodeData::Text { .. })) { return None; }
        }
        Some(Operation { syntax: syntax.into(), action: action.into(),
            name: self.dom.attr(id, "data-name").map(str::to_string).unwrap_or_else(|| if args.is_empty() { self.dom.to_text(id) } else { action.into() }),
            args, content: selected })
    }
}

fn unescape(value: &str) -> String {
    let mut bytes = Vec::new();
    let mut at = 0;
    while at < value.len() {
        let hex = |b| match b { b'0'..=b'9' => Some(b - b'0'), b'a'..=b'f' => Some(b - b'a' + 10), b'A'..=b'F' => Some(b - b'A' + 10), _ => None };
        if value.as_bytes()[at] == b'%' && at + 2 < value.len() && let (Some(a), Some(b)) = (hex(value.as_bytes()[at + 1]), hex(value.as_bytes()[at + 2])) {
            bytes.push(a * 16 + b);
            at += 3;
        } else {
            bytes.push(value.as_bytes()[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
