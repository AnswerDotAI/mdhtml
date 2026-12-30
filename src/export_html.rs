//! Export a semantic document as finished HTML.

use crate::ast::{Attr, Block, Content, Document, Inline, TableEntry};
use crate::render::{EncodeNode, Output, escape_attr, escape_text, footnote_id, footnote_ref_id, plain_with};
use crate::resolve::{BakeOptions, CiteStyle, NumberHeadings, RefsMode, bake_document};
use std::collections::{HashMap, HashSet};

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum HlMode { Spans, Api }

pub enum Highlighted {
    /// Inner HTML for the `code` element.
    Html(String),
    /// CSS Highlight API ranges as JSON `[start, end, name]` triples in UTF-16 code units.
    Tokens(String),
}
pub type HlLangHook<'a> = &'a dyn Fn(&str, Option<&str>) -> Result<Option<String>, String>;
pub type CodeWrapHook<'a> = &'a dyn Fn(&str, Option<&str>, &str) -> Result<Option<String>, String>;
/// Return highlighting for `(code, lang, mode)`, or `None` to leave the code plain.
pub type HlHook<'a> = &'a dyn Fn(&str, &str, HlMode) -> Result<Option<Highlighted>, String>;
/// Receives the node, its default HTML and whether an ancestor is a link.
pub type HtmlEncodeHook<'a> = &'a dyn Fn(EncodeNode<'_>, &str, bool) -> Result<Option<String>, String>;

#[derive(Default)]
pub struct HtmlExportOptions<'a> {
    pub reftypes: Option<HashMap<String, (String, String)>>, pub number_headings: Option<NumberHeadings>, pub hl: Option<HlMode>, pub toc: bool,
    pub refs: RefsMode, pub id_prefix: String, pub fn_salt: String, pub hl_lang: Option<HlLangHook<'a>>, pub code_wrap: Option<CodeWrapHook<'a>>,
    /// Add `unlisted` to divs with any of these classes.
    pub unlisted_divs: Vec<String>, pub hl_fn: Option<HlHook<'a>>, pub encode_hook: Option<HtmlEncodeHook<'a>>, pub auto_ids: bool, pub gh_ids: bool,
    pub cite_style: Option<CiteStyle>,
}

/// Lower an MDHTML fragment to finished HTML; returns the markup and the export's warnings.
#[cfg(feature = "dom")]
pub fn export_html(src: &str, opts: &HtmlExportOptions) -> Result<(String, Vec<String>), String> { export_document(&crate::import::from_mdhtml(src), opts) }

/// Bake and export a semantic document. Use `crate::import::parse_md` to interpret embedded HTML before export.
pub fn export_document(document: &Document, opts: &HtmlExportOptions) -> Result<(String, Vec<String>), String> {
    let mut document = document.clone();
    bake_document(
        &mut document, &BakeOptions { reftypes: opts.reftypes.clone(), number_headings: opts.number_headings.clone(), refs: opts.refs, links: true,
            cite_style: opts.cite_style })?;
    let toc = prepare_navigation(&mut document, opts);
    let (html, warnings) = crate::render::encode_with(&document, true, Output::Html(opts))?;
    Ok((if toc.is_empty() { html } else { toc + &html }, warnings))
}

/// Slug for automatic heading ids, Pandoc's derivation rules.
fn slug(text: &str) -> String {
    let kept: String = text.to_lowercase().chars().filter(|&c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '_' | '-' | '.')).collect();
    let out: String = kept.split_whitespace().collect::<Vec<_>>().join("-").chars().skip_while(|c| !c.is_alphabetic()).collect();
    if out.is_empty() { "section".to_string() } else { out }
}

/// Slug for automatic heading ids, GitHub's derivation rules, as `github-slugger` implements them. Its quirks are corpus-verified GitHub behavior, so keep them: only U+0020 hyphenates (other whitespace drops), no trim or collapse, and U+200D/U+FE0F survive to hold emoji sequences together. Uses `char::is_alphanumeric()` rather than full Unicode `Mark` tables (so non-alphabetic combining marks other than U+FE0F are dropped). An empty result mints no id (unaddressable, on GitHub too) but holds its dedupe slot, so repeats still take `-1`, `-2` in step with GitHub.
fn slug_github(text: &str) -> String {
    let keep = |ch: char| ch == '-' || ch == '_' || ch == '\u{200D}' || ch == '\u{FE0F}' || ch.is_alphanumeric();
    text.to_lowercase().chars().filter(|&c| c == ' ' || keep(c)).map(|c| if c == ' ' { '-' } else { c }).collect()
}

impl HtmlExportOptions<'_> {
    pub(crate) fn prefixed(&self, id: &str) -> String {
        let salt = if id.starts_with("fn-") || id.starts_with("fnref-") { &self.fn_salt } else { "" };
        format!("{}{salt}{id}", self.id_prefix)
    }
}

struct Heading<'a> { level: u8, attrs: &'a mut Attr, text: String, number: Option<&'a str> }

// An authored id can occur after a heading with the same slug or a link to it.
// Keep the places that need updating until all ids are known.
struct Navigation<'a> {
    opts: &'a HtmlExportOptions<'a>, ids: HashSet<String>, heads: Vec<Heading<'a>>, links: Vec<(&'a mut String, bool)>, refs: HashMap<&'a str, usize>
}

impl<'a> Navigation<'a> {
    fn attrs(&mut self, attrs: &mut Attr) {
        if let Some(id) = attrs.id.take() {
            self.ids.insert(id.clone());
            attrs.id = Some(self.opts.prefixed(&id));
            attrs.set_pair("data-id", id);
        }
    }

    fn link(&mut self, url: &'a mut String, xref: bool) { if url.starts_with('#') { self.links.push((url, xref)); } }

    fn inlines(&mut self, items: &'a mut [Inline]) {
        for item in items {
            if let Some(attrs) = item.attrs_mut() { self.attrs(attrs); }
            match item {
                Inline::FootnoteRef { label } => {
                    let count = self.refs.entry(label).or_default();
                    *count += 1;
                    self.ids.insert(footnote_ref_id(label, *count));
                }
                Inline::Link { attrs, url, children, .. } => {
                    self.link(url, attrs.has_class("xref"));
                    self.inlines(children);
                }
                _ => { if let Some(children) = item.children_mut() { self.inlines(children); } }
            }
        }
    }

    fn blocks(&mut self, blocks: &'a mut [Block], unlisted: bool) {
        for block in blocks {
            if let Block::Div { attrs, .. } = block && self.opts.unlisted_divs.iter().any(|c| attrs.has_class(c)) { attrs.push_class("unlisted"); }
            if let Some(attrs) = block.attrs_mut() { self.attrs(attrs); }
            let unlisted = unlisted || block.attrs().is_some_and(|a| a.has_class("unlisted"));
            match block {
                Block::Heading { attrs, level, children, number } => {
                    if !unlisted && (self.opts.toc || self.opts.auto_ids && attrs.id.is_none()) {
                        self.heads.push(Heading { level: *level, attrs, text: plain_with(children, false, &|_| String::new()),
                            number: number.as_ref().map(|n| n.display.as_str()) });
                    }
                    self.inlines(children);
                    continue;
                }
                Block::Element { tag, attrs, children } => {
                    let xref = attrs.has_class("xref");
                    if tag == "a" && let Some(url) = attrs.pair_mut("href") { self.link(url, xref); }
                    self.blocks(children, unlisted);
                    continue;
                }
                Block::List { items, .. } => {
                    for item in items {
                        self.attrs(&mut item.attrs);
                        self.blocks(&mut item.blocks, unlisted || item.attrs.has_class("unlisted"));
                    }
                    continue;
                }
                Block::Table { caption, head, rows, foot, .. } => {
                    self.inlines(caption);
                    for entry in head.iter_mut().chain(rows).chain(foot) {
                        let TableEntry::Row(row) = entry else { continue };
                        self.attrs(&mut row.attrs);
                        for cell in &mut row.cells {
                            self.attrs(&mut cell.attrs);
                            self.blocks(&mut cell.content, unlisted || row.attrs.has_class("unlisted") || cell.attrs.has_class("unlisted"));
                        }
                    }
                    continue;
                }
                Block::Panel(panel) => { if let Some(title) = &mut panel.title { self.attrs(&mut title.attrs); } }
                Block::DefinitionList { items, .. } => { for term in items.iter_mut().flat_map(|i| &mut i.terms) { self.attrs(&mut term.attrs); } }
                Block::Bibliography { entries, .. } => { for entry in entries { self.attrs(&mut entry.attrs); } }
                _ => {}
            }
            for content in block.contents_mut() {
                match content { Content::Blocks(children) => self.blocks(children, unlisted), Content::Inlines(items) => self.inlines(items) }
            }
        }
    }
}

fn prepare_navigation(document: &mut Document, opts: &HtmlExportOptions) -> String {
    let mut nav = Navigation { opts, ids: HashSet::new(), heads: Vec::new(), links: Vec::new(), refs: HashMap::new() };
    nav.blocks(&mut document.blocks, false);
    for note in &mut document.footnotes {
        nav.ids.insert(footnote_id(&note.label));
        nav.blocks(&mut note.blocks, false);
    }
    for h in &mut nav.heads {
        if !opts.auto_ids || h.attrs.id.is_some() { continue; }
        let base = if opts.gh_ids { slug_github(&h.text) } else { slug(&h.text) };
        let mut id = base.clone();
        let mut n = 0;
        while !nav.ids.insert(id.clone()) {
            n += 1;
            id = format!("{base}-{n}");
        }
        if !id.is_empty() { h.attrs.id = Some(opts.prefixed(&id)); }
    }
    for (url, xref) in nav.links { let id = &url[1..]; if xref || nav.ids.contains(id) { *url = format!("#{}", opts.prefixed(id)); } }
    if !opts.toc { return String::new(); }
    let mut out = String::from("<nav class=\"toc\">");
    toc_list(&mut &nav.heads[..], 0, &mut out);
    out.push_str("</nav>");
    out
}

fn toc_list(heads: &mut &[Heading<'_>], parent: u8, out: &mut String) {
    out.push_str("<ol>");
    while let Some((h, rest)) = heads.split_first() && h.level > parent {
        *heads = rest;
        out.push_str("<li>");
        if let Some(id) = &h.attrs.id {
            out.push_str("<a href=\"#");
            escape_attr(id, out);
            out.push_str("\">");
        }
        if let Some(number) = h.number {
            escape_text(number, out);
            out.push(' ');
        }
        escape_text(&h.text.split_whitespace().collect::<Vec<_>>().join(" "), out);
        if h.attrs.id.is_some() { out.push_str("</a>"); }
        if heads.first().is_some_and(|next| next.level > h.level) { toc_list(heads, h.level, out); }
        out.push_str("</li>");
    }
    out.push_str("</ol>");
}
