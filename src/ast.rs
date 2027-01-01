use crate::Diagnostic;
use std::fmt;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attr { pub id: Option<String>, pub classes: Vec<String>, pub pairs: Vec<(String, String)> }

impl Attr {
    pub fn is_empty(&self) -> bool { self.id.is_none() && self.classes.is_empty() && self.pairs.is_empty() }

    pub fn with_class(class: impl Into<String>) -> Self {
        let mut attr = Self::default();
        attr.push_class(class);
        attr
    }

    pub fn push_class(&mut self, class: impl Into<String>) {
        let class = class.into();
        if !class.is_empty() && !self.has_class(&class) { self.classes.push(class) }
    }

    pub fn has_class(&self, class: &str) -> bool { self.classes.iter().any(|item| item == class) }

    /// The value paired with `key`; ids and classes are fields of their own.
    pub fn pair(&self, key: &str) -> Option<&str> { self.pairs.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str()) }

    pub fn pair_mut(&mut self, key: &str) -> Option<&mut String> { self.pairs.iter_mut().find(|(name, _)| name == key).map(|(_, value)| value) }

    /// Remove `key` and return its value.
    pub fn take_pair(&mut self, key: &str) -> Option<String> { self.pairs.iter().position(|(name, _)| name == key).map(|at| self.pairs.remove(at).1) }

    pub fn set_pair(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        if key == "id" { self.id = Some(value); return; }
        if key == "class" { for class in value.split_whitespace() { self.push_class(class) } return; }
        if let Some(current) = self.pair_mut(&key) { *current = value } else { self.pairs.push((key, value)) }
    }

    pub fn merge(&mut self, other: &Attr) {
        if let Some(id) = &other.id { self.id = Some(id.clone()) }
        for class in &other.classes { self.push_class(class.clone()) }
        for (key, value) in &other.pairs { self.set_pair(key.clone(), value.clone()) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align { #[default] None, Left, Center, Right }

impl Align {
    pub fn as_str(self) -> &'static str { match self { Align::None => "", Align::Left => "left", Align::Center => "center", Align::Right => "right" } }
}

impl fmt::Display for Align { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.as_str()) } }

/// Template token classification. Unknown syntax remains explicit so policy stays in the consuming renderer rather than the parser or shared IR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind { Var, Open, OpenInverted, Close, Unknown }

impl TokenKind {
    pub fn as_str(self) -> &'static str {
        match self { Self::Var => "var", Self::Open | Self::OpenInverted => "open", Self::Close => "close", Self::Unknown => "unknown" }
    }
    pub fn inverted(self) -> bool { self == Self::OpenInverted }
    pub fn is_marker(self) -> bool { matches!(self, Self::Open | Self::OpenInverted | Self::Close) }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub blocks: Vec<Block>, pub footnotes: Vec<Footnote>, pub diagnostics: Vec<Diagnostic>,
    /// Complete recognized frontmatter, including its fences.
    pub frontmatter: String,
}

pub(crate) enum NodeMut<'a> { Block(&'a mut Block), Inline(&'a mut Inline) }

impl Document {
    pub fn meta(&self) -> Vec<(&str, &str)> { crate::frontmatter::meta(&self.frontmatter) }

    /// Rewrite nonempty link and image URLs in actual document content, not instruction operands.
    pub fn map_urls(&mut self, mut rewrite: impl FnMut(&str, bool) -> Option<String>) {
        let Ok(()) = self.try_map_urls(|url, image| Ok::<_, std::convert::Infallible>(rewrite(url, image)));
    }

    /// Fallible version of [`Self::map_urls`].
    pub fn try_map_urls<E>(&mut self, mut rewrite: impl FnMut(&str, bool) -> Result<Option<String>, E>) -> Result<(), E> {
        self.transform(&mut |node| {
            let (url, image) = match node {
                NodeMut::Inline(Inline::Link { url, .. }) => (url, false),
                NodeMut::Inline(Inline::Image { url, .. }) => (url, true),
                NodeMut::Block(Block::Element { tag, attrs, .. }) if tag == "a" => {
                    let Some(url) = attrs.pair_mut("href") else { return Ok(()); };
                    (url, false)
                }
                _ => return Ok(()),
            };
            if !url.is_empty() && let Some(replacement) = rewrite(url, image)? { *url = replacement; }
            Ok(())
        })
    }

    /// Rewrite prose without changing code, math, image alt text or operation operands.
    pub fn map_text(&mut self, mut rewrite: impl FnMut(&str) -> Option<String>) {
        let Ok(()) = self.try_map_text(|text| Ok::<_, std::convert::Infallible>(rewrite(text)));
    }

    /// Fallible version of [`Self::map_text`].
    pub fn try_map_text<E>(&mut self, mut rewrite: impl FnMut(&str) -> Result<Option<String>, E>) -> Result<(), E> {
        self.transform(&mut |node| {
            if let NodeMut::Inline(Inline::Text(text)) = node && let Some(new) = rewrite(text)? { *text = new; }
            Ok(())
        })
    }

    /// Transform visible content: blocks preorder (revisiting newly inserted children), inlines postorder.
    pub(crate) fn transform<E>(&mut self, transform: &mut impl FnMut(NodeMut<'_>) -> Result<(), E>) -> Result<(), E> {
        fn inlines<E>(items: &mut [Inline], transform: &mut impl FnMut(NodeMut<'_>) -> Result<(), E>) -> Result<(), E> {
            for inline in items {
                if let Some(children) = inline.children_mut() { inlines(children, transform)?; }
                transform(NodeMut::Inline(inline))?;
            }
            Ok(())
        }
        fn blocks<E>(items: &mut [Block], transform: &mut impl FnMut(NodeMut<'_>) -> Result<(), E>) -> Result<(), E> {
            for block in items {
                transform(NodeMut::Block(block))?;
                block.try_visit_mut(|child| match child {
                    ChildMut::Inlines(items) => inlines(items, transform), ChildMut::Blocks(items, _) => blocks(items, transform), ChildMut::Attr(_) => Ok(())
                })?;
            }
            Ok(())
        }
        blocks(&mut self.blocks, transform)?;
        for note in &mut self.footnotes { blocks(&mut note.blocks, transform)?; }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Footnote { pub label: String, pub blocks: Vec<Block> }

pub(crate) fn define_footnote(labels: &mut std::collections::HashSet<String>, label: &str, diagnostics: &mut Vec<Diagnostic>) -> bool {
    if labels.insert(label.into()) { return true; }
    diagnostics.push(Diagnostic::warning("duplicate-footnote", format!("ignored duplicate footnote '{label}'")));
    false
}

/// A semantic instruction carried by MDHTML, such as a MediaWiki template transclusion. Arguments retain their parsed inline structure.
#[derive(Clone, Debug, PartialEq)]
pub struct Operation { pub syntax: String, pub action: String, pub name: String, pub args: Vec<OperationArg>, pub content: Option<usize> }

impl Operation {
    pub fn token(syntax: String, body: String, kind: TokenKind, name: String) -> Self {
        let action = match kind {
            TokenKind::Var => "value", TokenKind::Open => "section", TokenKind::OpenInverted => "inverted", TokenKind::Close => "end",
            TokenKind::Unknown => "unknown"
        };
        Self { syntax, action: action.into(), name: if kind == TokenKind::Unknown { body.trim().into() } else { name }, args: Vec::new(), content: None }
    }

    pub fn directive(name: String, label: Option<Vec<Inline>>, attrs: Attr) -> Self {
        let mut args = Vec::new();
        let content = label.map(|children| {
            let blocks = if children.is_empty() { Vec::new() } else { vec![Block::Paragraph { attrs: Attr::default(), children }] };
            args.push(OperationArg { name: None, content: blocks });
            0
        });
        let text = |v: String| if v.is_empty() { Vec::new() } else { vec![Block::Paragraph { attrs: Attr::default(), children: vec![Inline::Text(v)] }] };
        if let Some(id) = attrs.id { args.push(OperationArg { name: Some("id".into()), content: text(id) }); }
        if !attrs.classes.is_empty() { args.push(OperationArg { name: Some("class".into()), content: text(attrs.classes.join(" ")) }); }
        for (k, v) in attrs.pairs { args.push(OperationArg { name: Some(k), content: text(v) }); }
        Self { syntax: "directive".into(), action: "text".into(), name, args, content }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OperationArg { pub name: Option<String>, pub content: Vec<Block> }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Disclosure { #[default] Fixed, Open, Closed }

impl Disclosure {
    pub fn as_str(self) -> &'static str { match self { Self::Fixed => "fixed", Self::Open => "open", Self::Closed => "closed" } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelTitle { pub attrs: Attr, pub children: Vec<Inline> }

#[derive(Clone, Debug, PartialEq)]
pub struct Panel { pub attrs: Attr, pub kind: String, pub disclosure: Disclosure, pub title: Option<PanelTitle>, pub body: Vec<Block> }

impl Panel {
    fn callout_kind(attrs: &Attr) -> Option<&str> {
        attrs.pair("data-callout").or_else(|| attrs.classes.iter().find_map(|c| c.strip_prefix("callout-").filter(|k| !k.is_empty())))
    }

    pub fn is_panel(attrs: &Attr) -> bool { attrs.pair("data-panel").is_some() || Self::callout_kind(attrs).is_some() || attrs.has_class("details") }

    pub fn from_attrs(attrs: &Attr) -> Option<Self> {
        let (callout, details) = (Self::callout_kind(attrs), attrs.has_class("details"));
        if !Self::is_panel(attrs) { return None; }
        let disclosure = match attrs.pair("data-disclosure").or_else(|| match attrs.pair("collapse") {
            Some("true") => Some("closed"), Some("false") => Some("open"), _ => None
        }) {
            Some("open") => Disclosure::Open, Some("closed") => Disclosure::Closed,
            None if details => { if attrs.pair("open").is_some() { Disclosure::Open } else { Disclosure::Closed } } _ => Disclosure::Fixed
        };
        let kind = callout.unwrap_or("").into();
        let mut attrs = attrs.clone();
        attrs.classes.retain(|c| c != "details" && !c.starts_with("callout-"));
        attrs.pairs.retain(|(k, _)| !matches!(k.as_str(), "collapse" | "open" | "data-panel" | "data-callout" | "data-disclosure"));
        Some(Self { attrs, kind, disclosure, title: None, body: Vec::new() })
    }

    pub fn label(&self) -> String {
        let mut chars = self.kind.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(), None if self.disclosure != Disclosure::Fixed => "Details".into(), None => String::new()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference { pub target: String, pub tokens: Vec<String>, pub prefix: String, pub suffix: String }

#[derive(Clone, Debug, PartialEq)]
pub struct AssignedNumber { pub display: String, pub reference: String, pub leaf: String }

/// Explicit citation data and the formatted entry. Numbering belongs to reference preparation.
#[derive(Clone, Debug, PartialEq)]
pub struct BibliographyEntry { pub attrs: Attr, pub author: Vec<Inline>, pub year: Option<String>, pub body: Vec<Block> }

/// The block for a `bibliography` div: a `Bibliography` when its content is exactly one definition list with one term per item, else the div as written.
pub fn bibliography_block(mut attrs: Attr, children: Vec<Block>) -> Block {
    let entries = match children.as_slice() {
        [Block::DefinitionList { items, .. }] => items.iter().map(|item| match item.terms.as_slice() {
            [term] => {
                let mut attrs = term.attrs.clone();
                let year = attrs.take_pair("year");
                let body = item.definitions.iter().flatten().map(|block| match block {
                    Block::Plain { children } => Block::Paragraph { attrs: Attr::default(), children: children.clone() }, _ => block.clone()
                }).collect();
                Some(BibliographyEntry { attrs, author: term.inlines.clone(), year, body })
            }
            _ => None,
        }).collect::<Option<Vec<_>>>(),
        _ => None,
    };
    match entries {
        Some(entries) => { attrs.classes.retain(|c| c != "bibliography"); Block::Bibliography { attrs, entries } } None => Block::Div { attrs, children }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem { pub attrs: Attr, pub checked: Option<bool>, pub blocks: Vec<Block> }

#[derive(Clone, Debug, PartialEq)]
pub struct DefinitionTerm { pub attrs: Attr, pub inlines: Vec<Inline> }

#[derive(Clone, Debug, PartialEq)]
pub struct DefinitionItem { pub terms: Vec<DefinitionTerm>, pub definitions: Vec<Vec<Block>> }

pub type TableRow = TableRowData<Vec<Block>>;
pub type TableCell = TableCellData<Vec<Block>>;

#[derive(Clone, Debug, PartialEq)]
pub struct TableRowData<C> { pub attrs: Attr, pub cells: Vec<TableCellData<C>> }

#[derive(Clone, Debug, PartialEq)]
pub struct TableCellData<C> { pub attrs: Attr, pub align: Align, pub header: bool, pub content: C }

impl TableCell {
    pub(crate) fn new(mut attrs: Attr, content: Vec<Block>, header: bool, rows_left: usize) -> Self {
        // Resolve zero and oversized rowspans before joining separate HTML row groups.
        if let Some(value) = attrs.pair_mut("rowspan") && let Ok(span) = value.parse::<usize>() && (span == 0 || span > rows_left) {
            *value = rows_left.to_string();
        }
        let align = match attrs.take_pair("align").as_deref() {
            Some("left") => Align::Left, Some("center") => Align::Center, Some("right") => Align::Right, _ => Align::None
        };
        Self { attrs, align, header, content }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum TableEntry { Row(TableRow), Operation(Operation) }

pub fn table_columns(head: &[TableEntry], rows: &[TableEntry], foot: &[TableEntry]) -> usize { table_layout(head, rows, foot, |_, _, _| {}) }

/// Return the column count, visiting each authored cell with its zero-based column, colspan and rowspan.
pub fn table_layout(head: &[TableEntry], rows: &[TableEntry], foot: &[TableEntry], mut place: impl FnMut(usize, usize, usize)) -> usize {
    let mut max_cols = 1;
    let mut active: Vec<(usize, usize, usize)> = Vec::new();
    for entry in head.iter().chain(rows).chain(foot) {
        let TableEntry::Row(row) = entry else { continue; };
        let mut column = 0usize;
        for cell in &row.cells {
            let span = |key| cell.attrs.pair(key).and_then(|value| value.parse::<usize>().ok()).unwrap_or(1).max(1);
            let width = span("colspan");
            while let Some(&(_, end, _)) = active.iter().find(|&&(s, e, _)| s < column.saturating_add(width) && column < e) { column = end; }
            let end = column.saturating_add(width);
            max_cols = max_cols.max(end);
            let height = span("rowspan");
            place(column, width, height);
            if height > 1 { active.push((column, end, height)); }
            column = end;
        }
        active.retain_mut(|(_, _, rem)| { *rem -= 1; *rem > 0 });
    }
    max_cols
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Panel(Panel), Element { tag: String, attrs: Attr, children: Vec<Block> }, Operation(Operation), Paragraph { attrs: Attr, children: Vec<Inline> },
    Plain { children: Vec<Inline> }, Heading { level: u8, attrs: Attr, children: Vec<Inline>, number: Option<AssignedNumber> },
    BlockQuote { attrs: Attr, children: Vec<Block> }, List { attrs: Attr, ordered: bool, start: usize, items: Vec<ListItem> },
    DefinitionList { attrs: Attr, items: Vec<DefinitionItem> }, Bibliography { attrs: Attr, entries: Vec<BibliographyEntry> },
    CodeBlock { attrs: Attr, lang: Option<String>, text: String }, Html { raw: String }, ThematicBreak { attrs: Attr },
    Table { attrs: Attr, head: Vec<TableEntry>, rows: Vec<TableEntry>, foot: Vec<TableEntry>, caption: Vec<Inline>, number: Option<AssignedNumber> },
    Div { attrs: Attr, children: Vec<Block> }, Math { attrs: Attr, tex: String, number: Option<AssignedNumber> },
    Figure { attrs: Attr, caption: Vec<Inline>, body: Vec<Block>, number: Option<AssignedNumber> }, Raw { format: String, text: String },
    Script { lang: String, text: String }
}

/// One direct child or wrapper attribute of a block in document order (`li`, `tr`, `td`/`th`, panel title, term, bibliography entry).
pub(crate) enum Child<'a, 's> { #[allow(dead_code)] Attr(&'s Attr), Inlines(&'a [Inline]), Blocks(&'a [Block], &'s [&'a Attr]) }

pub(crate) enum ChildMut<'a, 's> { Attr(&'s mut Attr), Inlines(&'a mut Vec<Inline>), Blocks(&'a mut Vec<Block>, &'s [&'a Attr]) }

macro_rules! block_accessors {
    ($attrs:ident, $walk:ident, $child:ident, $iter:ident $(, $mut:tt)?) => {
        pub fn $attrs(&$($mut)? self) -> Option<&$($mut)? Attr> {
            match self {
                Self::Panel(panel) => Some(&$($mut)? panel.attrs), Self::Paragraph { attrs, .. } | Self::Heading { attrs, .. }
                | Self::BlockQuote { attrs, .. } | Self::Element { attrs, .. } | Self::List { attrs, .. } | Self::DefinitionList { attrs, .. }
                | Self::Bibliography { attrs, .. } | Self::CodeBlock { attrs, .. } | Self::ThematicBreak { attrs } | Self::Table { attrs, .. }
                | Self::Div { attrs, .. } | Self::Math { attrs, .. } | Self::Figure { attrs, .. } => Some(attrs), _ => None
            }
        }

        /// Visit direct children and wrapper attributes in document order without allocating. Operation operands are inert and omitted.
        pub(crate) fn $walk<'a, E>(&'a $($mut)? self, mut f: impl FnMut($child<'a, '_>) -> Result<(), E>) -> Result<(), E> {
            match self {
                Self::Paragraph { children, .. } | Self::Plain { children } | Self::Heading { children, .. } => f($child::Inlines(children))?,
                Self::Element { children, .. } | Self::BlockQuote { children, .. } | Self::Div { children, .. } => f($child::Blocks(children, &[]))?,
                Self::Panel(panel) => {
                    if let Some(title) = &$($mut)? panel.title { f($child::Attr(&$($mut)? title.attrs))?; f($child::Inlines(&$($mut)? title.children))?; }
                    f($child::Blocks(&$($mut)? panel.body, &[]))?;
                }
                Self::Figure { caption, body, .. } => { f($child::Blocks(body, &[]))?; f($child::Inlines(caption))?; }
                Self::Table { caption, head, rows, foot, .. } => {
                    f($child::Inlines(caption))?;
                    for entry in head.$iter().chain(rows).chain(foot) {
                        let TableEntry::Row(row) = entry else { continue };
                        f($child::Attr(&$($mut)? row.attrs))?;
                        for cell in &$($mut)? row.cells {
                            f($child::Attr(&$($mut)? cell.attrs))?;
                            f($child::Blocks(&$($mut)? cell.content, &[&row.attrs, &cell.attrs]))?;
                        }
                    }
                }
                Self::List { items, .. } => {
                    for item in items { f($child::Attr(&$($mut)? item.attrs))?; f($child::Blocks(&$($mut)? item.blocks, &[&item.attrs]))?; }
                }
                Self::DefinitionList { items, .. } => {
                    for item in items {
                        for term in &$($mut)? item.terms { f($child::Attr(&$($mut)? term.attrs))?; f($child::Inlines(&$($mut)? term.inlines))?; }
                        for def in &$($mut)? item.definitions { f($child::Blocks(def, &[]))?; }
                    }
                }
                Self::Bibliography { entries, .. } => {
                    for entry in entries {
                        f($child::Attr(&$($mut)? entry.attrs))?;
                        f($child::Inlines(&$($mut)? entry.author))?;
                        f($child::Blocks(&$($mut)? entry.body, &[]))?;
                    }
                }
                _ => {}
            }
            Ok(())
        }
    };
}

impl Block {
    block_accessors!(attrs, try_visit, Child, iter);
    block_accessors!(attrs_mut, try_visit_mut, ChildMut, iter_mut, mut);

    pub(crate) fn visit<'a>(&'a self, mut f: impl FnMut(Child<'a, '_>)) { let Ok(()) = self.try_visit(|c| { f(c); Ok::<_, std::convert::Infallible>(()) }); }
    pub(crate) fn visit_mut<'a>(&'a mut self, mut f: impl FnMut(ChildMut<'a, '_>)) {
        let Ok(()) = self.try_visit_mut(|c| { f(c); Ok::<_, std::convert::Infallible>(()) });
    }

    pub fn prose(children: Vec<Inline>) -> Vec<Self> { vec![Self::Plain { children }] }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Reference { attrs: Attr, items: Vec<Reference> }, Element { tag: String, attrs: Attr, children: Vec<Inline> }, Text(String), SoftBreak, HardBreak,
    Emph { attrs: Attr, children: Vec<Inline> }, Strong { attrs: Attr, children: Vec<Inline> }, Strike { attrs: Attr, children: Vec<Inline> },
    Superscript { attrs: Attr, children: Vec<Inline> }, Subscript { attrs: Attr, children: Vec<Inline> }, Highlight { attrs: Attr, children: Vec<Inline> },
    Code { attrs: Attr, text: String }, Link { attrs: Attr, children: Vec<Inline>, url: String, title: Option<String> },
    Image { attrs: Attr, alt: String, url: String, title: Option<String> }, Html(String), Operation(Operation), Math { attrs: Attr, tex: String },
    FootnoteRef { label: String }, Span { attrs: Attr, children: Vec<Inline> }, Raw { format: String, text: String }
}

macro_rules! inline_accessors {
    ($attrs:ident, $children:ident $(, $mut:tt)?) => {
        pub fn $attrs(&$($mut)? self) -> Option<&$($mut)? Attr> {
            match self {
                Self::Emph { attrs, .. } | Self::Strong { attrs, .. } | Self::Strike { attrs, .. } | Self::Superscript { attrs, .. }
                | Self::Subscript { attrs, .. } | Self::Highlight { attrs, .. } | Self::Code { attrs, .. } | Self::Link { attrs, .. }
                | Self::Image { attrs, .. } | Self::Math { attrs, .. } | Self::Span { attrs, .. } | Self::Reference { attrs, .. }
                | Self::Element { attrs, .. } => Some(attrs), _ => None
            }
        }

        /// The inline content of a node that has any.
        pub fn $children(&$($mut)? self) -> Option<&$($mut)? Vec<Inline>> {
            match self {
                Self::Emph { children, .. } | Self::Strong { children, .. } | Self::Strike { children, .. } | Self::Superscript { children, .. }
                | Self::Subscript { children, .. } | Self::Highlight { children, .. } | Self::Link { children, .. } | Self::Span { children, .. }
                | Self::Element { children, .. } => Some(children), _ => None
            }
        }
    };
}

impl Inline {
    inline_accessors!(attrs, children);
    inline_accessors!(attrs_mut, children_mut, mut);
}
