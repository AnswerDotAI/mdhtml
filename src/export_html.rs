//! Export a semantic document as finished HTML.

use crate::ast::{Attr, Block, ChildMut, Document, Inline};
use crate::render::{EncodeHook, attribute, close_line, escape_attr, escape_text, footnote_id, footnote_ref_id, parse_colwidths, plain_with, write_code};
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

#[derive(Default)]
pub struct HtmlExportOptions<'a> {
    pub reftypes: Option<HashMap<String, (String, String)>>, pub number_headings: Option<NumberHeadings>, pub hl: Option<HlMode>, pub toc: bool,
    pub refs: RefsMode, pub id_prefix: String, pub fn_salt: String, pub hl_lang: Option<HlLangHook<'a>>, pub code_wrap: Option<CodeWrapHook<'a>>,
    /// Add `unlisted` to divs with any of these classes.
    pub unlisted_divs: Vec<String>, pub hl_fn: Option<HlHook<'a>>, pub encode_hook: Option<&'a EncodeHook<'a>>, pub auto_ids: bool, pub gh_ids: bool,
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
    let (html, missing_hl) = crate::render::export_document(&document, opts)?;
    let mut warnings: Vec<_> = document.diagnostics.iter().map(ToString::to_string).collect();
    if missing_hl {
        warnings.push("highlighting requested but no highlighter provided: code blocks render plain (from Python, pip install 'mdhtml[hl]')".into());
    }
    Ok((if toc.is_empty() { html } else { toc + &html }, warnings))
}

pub(crate) fn code_block(
    opts: &HtmlExportOptions<'_>, attrs: &Attr, original: Option<&str>, text: &str, out: &mut String, missing_hl: &mut bool) -> Result<(), String> {
    let corrected;
    let lang = match opts.hl_lang { Some(hook) => { corrected = hook(text, original)?; corrected.as_deref() } None => original };
    let highlighted = if let Some(mode) = opts.hl && let Some(lang) = lang {
        if matches!(lang, "markdown" | "md") { Some(Highlighted::Html(crate::highlight::highlight_md(text, "hl-"))) }
        else if let Some(hook) = opts.hl_fn { hook(text, lang, mode)? }
        else { *missing_hl = true; None }
    } else { None };
    let start = out.len();
    if let Some(Highlighted::Tokens(toks)) = &highlighted {
        out.push_str("<hl-code");
        attribute("toks", toks, out);
        out.push('>');
    }
    let html = match &highlighted { Some(Highlighted::Html(html)) => Some(html.as_str()), _ => None };
    write_code(attrs, lang, html, text, out);
    if matches!(highlighted, Some(Highlighted::Tokens(_))) { out.push_str("</hl-code>"); }
    if let Some(hook) = opts.code_wrap && let Some(wrapped) = hook(&out[start..], lang, text)? { out.replace_range(start.., &wrapped); }
    out.push('\n');
    Ok(())
}

pub(crate) fn colgroup(widths: &str, columns: usize, out: &mut String) -> Result<(), String> {
    let (widths, total) = parse_colwidths(widths, Some(columns))?;
    let fixed = widths.iter().filter(|(_, fraction)| fraction.is_none()).map(|(width, _)| *width).collect::<Vec<_>>().join(" - ");
    out.push_str("<colgroup>");
    for (width, fraction) in widths {
        let style = match fraction {
            Some(v) if fixed.is_empty() => format!("width:{}%", v / total * 100.0), Some(v) => format!("width:calc((100% - {fixed}) * {})", v / total),
            None => format!("width:{width}")
        };
        out.push_str("<col");
        attribute("style", &style, out);
        out.push('>');
    }
    close_line("colgroup", out);
    Ok(())
}

fn css_width(s: &str) -> Option<String> {
    const UNITS: [&str; 13] = ["px", "em", "rem", "%", "ch", "vw", "vh", "pt", "pc", "cm", "mm", "in", "ex"];
    let nonnegative = |n: &str| n.parse::<f64>().is_ok_and(|v| v.is_finite() && v >= 0.0);
    if nonnegative(s) { return Some(format!("{s}px")); }
    UNITS.iter().any(|u| s.strip_suffix(u).is_some_and(nonnegative)).then(|| s.to_string())
}

pub(crate) fn table_layout(attrs: &mut Attr) -> Option<String> {
    fn add_style(attrs: &mut Attr, css: &str) {
        let base = attrs.pair("style").map(|s| s.trim_end_matches([';', ' '])).filter(|s| !s.is_empty());
        let style = match base { Some(s) => format!("{s};{css}"), None => css.into() };
        attrs.set_pair("style", style);
    }
    let widths = attrs.take_pair("colwidths");
    if widths.is_some() { add_style(attrs, "table-layout:fixed;width:100%"); }
    if let Some(width) = attrs.pair("width").and_then(css_width) {
        attrs.take_pair("width");
        add_style(attrs, &format!("width:{width}"));
    }
    widths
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
                _ => {}
            }
            block.visit_mut(|child| match child {
                ChildMut::Attr(attrs) => self.attrs(attrs), ChildMut::Inlines(items) => self.inlines(items),
                ChildMut::Blocks(children, scopes) => self.blocks(children, unlisted || scopes.iter().any(|a| a.has_class("unlisted")))
            });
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
