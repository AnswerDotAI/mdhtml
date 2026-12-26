//! Import a complete HTML5 body fragment into the semantic document model.
use crate::ast::*;
use crate::html::{self, Node};
use crate::{Diagnostic, Options};
use fast5ever::{DOCUMENT, Dom, NodeData, NodeId, parse_fragment};

pub fn from_mdhtml(source: &str) -> Document { from_dom(&parse_fragment(source, "body")) }

pub fn from_dom(dom: &Dom) -> Document {
    let mut importer = Importer { dom, notes: Vec::new(), diagnostics: Vec::new() };
    let blocks = importer.blocks(DOCUMENT);
    Document { blocks, footnotes: importer.notes, diagnostics: importer.diagnostics, frontmatter: String::new() }
}

/// Parse md, normalizing complete embedded-HTML fragments before semantic export.
pub fn parse_md(source: &str, options: &Options) -> Document {
    let document = crate::parse(source, options);
    if !source.contains('<') { return document; }
    let mut normalized = from_mdhtml(&crate::render(&document));
    normalized.frontmatter = document.frontmatter;
    normalized.diagnostics.splice(0..0, document.diagnostics);
    normalized
}

struct Importer<'a> { dom: &'a Dom, notes: Vec<Footnote>, diagnostics: Vec<Diagnostic> }

fn node_attrs(dom: &Dom, id: NodeId, skip: &[&str]) -> Attr {
    let mut result = Attr::default();
    for (key, value) in dom.attrs(id) { let key = fast5ever::attr_name(key); if !skip.contains(&key.as_ref()) { result.set_pair(key.as_ref(), value); } }
    result
}

impl<'a> Importer<'a> {
    fn node(&self, id: NodeId) -> Node<'a> { Node::new(self.dom, id) }
    fn attrs(&self, id: NodeId, skip: &[&str]) -> Attr { node_attrs(self.dom, id, skip) }
    fn attr(&self, id: NodeId, name: &str) -> &'a str { self.dom.attr(id, name).unwrap_or("") }
    fn math_attrs(&self, id: NodeId) -> Attr {
        let mut attrs = self.attrs(id, &[]);
        attrs.classes.retain(|c| !matches!(c.as_str(), "math" | "inline" | "display"));
        attrs
    }
    fn payload(&mut self, id: NodeId) -> String {
        let (value, warning) = self.node(id).payload();
        if let Some(warning) = warning { self.diagnostics.push(Diagnostic::warning("raw", warning)); }
        value.unwrap_or_default()
    }
    fn blocks(&mut self, id: NodeId) -> Vec<Block> { self.block_nodes(self.dom.children(id), matches!(self.dom.tag(id), Some("td" | "th")), false) }
    fn flow_blocks(&mut self, id: NodeId) -> Vec<Block> { self.block_nodes(self.dom.children(id), false, true) }
    fn block_nodes(&mut self, ids: &[NodeId], inline_carriers: bool, plain: bool) -> Vec<Block> {
        html::blocks(self.dom, ids, inline_carriers).into_iter().filter_map(|block| match block {
            html::Block::Node(id) => self.block(id),
            html::Block::Paragraph(ids) => Some(if plain { Block::Plain { children: self.prose(&ids) } }
            else { Block::Paragraph { attrs: Attr::default(), children: self.prose(&ids) } }),
        }).collect()
    }
    fn block(&mut self, id: NodeId) -> Option<Block> {
        let (dom, node) = (self.dom, self.node(id));
        let kind = node.kind();
        let attrs = || node_attrs(dom, id, &[]);
        Some(match kind {
            "p" => Block::Paragraph { attrs: attrs(), children: self.prose_of(id) },
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                Block::Heading { attrs: attrs(), level: kind.as_bytes()[1] - b'0', children: self.prose_of(id), number: None }
            }
            "blockquote" => Block::BlockQuote { attrs: attrs(), children: self.blocks(id) },
            "hr" => Block::ThematicBreak { attrs: attrs() },
            "panel" => {
                let mut panel = Panel::from_attrs(&attrs())?;
                panel.title = node.title().map(|title| PanelTitle { attrs: self.attrs(title, &[]), children: self.prose_of(title) });
                panel.body = self.block_nodes(&node.body(), false, false);
                Block::Panel(panel)
            }
            "math" => Block::Math { attrs: self.math_attrs(id), tex: self.dom.to_text(id), number: None },
            "code_block" => {
                let code = node.code();
                Block::CodeBlock { attrs: attrs(), lang: code.and_then(|c| html::code_language(dom, c)).map(str::to_string),
                    text: dom.to_text(code.unwrap_or(id)) }
            }
            "active_code" => Block::Script { lang: node.language().unwrap().into(), text: self.payload(id) },
            "raw" => Block::Raw { format: self.attr(id, "data-format").into(), text: self.payload(id) },
            "template" => match self.operation(id) { Some(op) => Block::Operation(op), None => Block::Html { raw: self.dom.to_html(id) } },
            "ul" | "ol" => {
                let mut tight = true;
                let items = self.dom.element_children(id).into_iter().filter(|&id| self.dom.tag(id) == Some("li")).map(|item| {
                    tight &= !self.dom.element_children(item).iter().any(|&id| self.dom.tag(id) == Some("p"));
                    let (checked, children) = match self.dom.children(item) {
                        [first, rest @ ..] if self.node(*first).kind() == "checkbox" => (Some(self.dom.attr(*first, "checked").is_some()), rest),
                        children => (None, children),
                    };
                    ListItem { attrs: self.attrs(item, &[]), checked, blocks: self.block_nodes(children, false, false) }
                }).collect();
                Block::List { attrs: self.attrs(id, &["start"]), ordered: kind == "ol", start: self.attr(id, "start").parse().unwrap_or(1), tight, items }
            }
            "table" => self.table(id),
            "figure" => Block::Figure { attrs: attrs(), caption: self.caption(id), body: self.block_nodes(&node.body(), false, false), number: None },
            "dl" => {
                let is_term = |&id: &NodeId| self.dom.tag(id) == Some("dt");
                let entries: Vec<_> = self.dom.element_children(id).into_iter().filter(|id| is_term(id) || self.dom.tag(*id) == Some("dd")).collect();
                // A term after a definition starts the next item.
                let items = entries.chunk_by(|a, b| is_term(a) || !is_term(b)).map(|item| {
                    let (terms, definitions) = item.split_at(item.partition_point(is_term));
                    DefinitionItem { terms: terms.iter().map(|&id| DefinitionTerm { attrs: self.attrs(id, &[]), inlines: self.prose_of(id) }).collect(),
                        definitions: definitions.iter().map(|&id| self.blocks(id)).collect() }
                }).collect();
                Block::DefinitionList { attrs: attrs(), items }
            }
            "bibliography" => bibliography_block(attrs(), self.blocks(id)),
            "footnotes" => {
                for ol in dom.element_children(id).into_iter().filter(|&c| dom.tag(c) == Some("ol")) {
                    for item in dom.element_children(ol).into_iter().filter(|&c| dom.tag(c) == Some("li")) {
                        if let Some(label) = dom.attr(item, "id").and_then(|s| s.strip_prefix("fn-")) {
                            let blocks = self.blocks(item);
                            self.notes.push(Footnote { label: unescape(label), blocks });
                        }
                    }
                }
                return None;
            }
            "div" => Block::Div { attrs: attrs(), children: self.flow_blocks(id) },
            "backref" => return None,
            "inert" => Block::Html { raw: self.dom.to_html(id) },
            _ => Block::Element { tag: self.dom.tag(id).unwrap_or("div").into(), attrs: attrs(), children: self.flow_blocks(id) },
        })
    }
    fn caption(&mut self, id: NodeId) -> Vec<Inline> { self.node(id).title().map(|title| self.prose_of(title)).unwrap_or_default() }
    fn table(&mut self, id: NodeId) -> Block {
        let (mut head, mut rows, mut foot) = (Vec::new(), Vec::new(), Vec::new());
        for (section, row) in self.node(id).rows() {
            let entry = if self.node(row).kind() == "template" {
                let Some(op) = self.operation(row) else { return Block::Html { raw: self.dom.to_html(id) }; };
                TableEntry::Operation(op)
            } else {
                let cells = self.node(row).cells().into_iter().map(|cell| {
                    let align = match self.attr(cell, "align") { "left" => Align::Left, "center" => Align::Center, "right" => Align::Right, _ => Align::None };
                    TableCell { attrs: self.attrs(cell, &["align"]), align, content: self.blocks(cell) }
                }).collect();
                TableEntry::Row(TableRow { attrs: self.attrs(row, &[]), cells })
            };
            match section { "thead" => head.push(entry), "tfoot" => foot.push(entry), _ => rows.push(entry) }
        }
        let aligns = head.iter().find_map(|e| match e {
            TableEntry::Row(row) => Some(row.cells.iter().map(|c| c.align).collect()), _ => None
        }).unwrap_or_default();
        Block::Table { attrs: self.attrs(id, &[]), aligns, head, rows, foot, caption: self.caption(id), number: None }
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
        if let NodeData::Text { contents } = &self.dom.get(id).data {
            let text = contents.chars().map(|ch| if matches!(ch, '\t' | '\n' | '\r' | '\x0c') { ' ' } else { ch }).collect();
            return Some(Inline::Text(text));
        }
        let (dom, kind) = (self.dom, self.node(id).kind());
        let attrs = || node_attrs(dom, id, &[]);
        Some(match kind {
            "em" => Inline::Emph { attrs: attrs(), children: self.inlines(id) },
            "strong" => Inline::Strong { attrs: attrs(), children: self.inlines(id) },
            "del" => Inline::Strike { attrs: attrs(), children: self.inlines(id) },
            "mark" => Inline::Highlight { attrs: attrs(), children: self.inlines(id) },
            "sup" => Inline::Superscript { attrs: attrs(), children: self.inlines(id) },
            "sub" => Inline::Subscript { attrs: attrs(), children: self.inlines(id) },
            "code" => Inline::Code { attrs: attrs(), text: self.dom.to_text(id) },
            "math" => Inline::Math { attrs: self.math_attrs(id), display: self.node(id).display(), tex: self.dom.to_text(id) },
            "a" if self.dom.attr(id, "data-ref").is_some() => {
                Inline::Reference { attrs: self.attrs(id, &["href", "data-ref", "data-suffix"]), items: vec![self.reference(id)] }
            }
            "span" if self.dom.attr(id, "data-refs").is_some() => Inline::Reference { attrs: self.attrs(id, &["data-refs"]),
                items: self.dom.element_children(id).into_iter().map(|id| self.reference(id)).collect() },
            "a" if self.dom.attr(id, "href").is_some() => Inline::Link { attrs: self.attrs(id, &["href", "title"]),
                url: self.dom.attr(id, "href").unwrap().into(), title: self.dom.attr(id, "title").map(str::to_string), children: self.inlines(id) },
            "img" => Inline::Image { attrs: self.attrs(id, &["src", "alt", "title"]), alt: self.attr(id, "alt").into(), url: self.attr(id, "src").into(),
                title: self.dom.attr(id, "title").map(str::to_string) },
            "span" => Inline::Span { attrs: attrs(), children: self.inlines(id) },
            "br" => match attrs() { a if a.is_empty() => Inline::HardBreak, attrs => Inline::Element { tag: "br".into(), attrs, children: Vec::new() } },
            "footnote_ref" => Inline::FootnoteRef { label: unescape(self.node(id).note()?) },
            "raw" => Inline::Raw { format: self.attr(id, "data-format").into(), text: self.payload(id) },
            "template" => self.operation(id).map(Inline::Operation).unwrap_or_else(|| Inline::Html(self.dom.to_html(id))),
            "backref" => return None,
            "inert" => Inline::Html(self.dom.to_html(id)),
            _ => Inline::Element { tag: self.dom.tag(id).unwrap_or("span").into(), attrs: attrs(), children: self.inlines(id) },
        })
    }
    fn reference(&self, id: NodeId) -> Reference {
        Reference { target: self.dom.attr(id, "href").unwrap_or("#").trim_start_matches('#').into(),
            tokens: self.attr(id, "data-ref").split_whitespace().map(str::to_string).collect(), prefix: self.dom.to_text(id),
            suffix: self.attr(id, "data-suffix").into() }
    }
    fn operation(&mut self, id: NodeId) -> Option<Operation> {
        let (syntax, action) = self.dom.attr(id, "data-op").unwrap().split_once(':').unwrap_or(("", "unknown"));
        let mut args = Vec::new();
        let mut selected = None;
        if let NodeData::Element { template_contents: Some(content), .. } = self.dom.get(id).data {
            let children = self.dom.children(content);
            let marked = children.iter().any(|&id| self.dom.attr(id, "data-arg").is_some() || self.dom.attr(id, "data-content").is_some());
            if marked {
                for &child in children {
                    if html::blank(self.dom, child) { continue; }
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
