//! Lower symbolic MDHTML to finished HTML using fast5ever's DOM.

use crate::render::EncodeNode;
use crate::{Block, Panel, import};
use std::collections::{HashMap, HashSet};

use fast5ever::{DOCUMENT, Dom, NodeId, parse_fragment};

use crate::resolve::{BakeOptions, CiteStyle, HEADS, NumberHeadings, RefsMode, bake_document, elements, norm_text};

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum HlMode { Spans, Api }

/// Per-code-block hooks. Errors short-circuit the export; the pyo3 bridge stores the original Python exception and re-raises it. `HlHook` receives `(code, lang, mode)` and returns highlighted markup: inner spans or a whole `<pre><code>` block for `Spans`, `<hl-code toks=...>` component markup for `Api`. `None` leaves the block plain.
pub type HlLangHook<'a> = &'a (dyn Fn(&str, Option<&str>) -> Result<Option<String>, String> + Send + Sync);
pub type CodeWrapHook<'a> = &'a (dyn Fn(&str, Option<&str>, &str) -> Result<Option<String>, String> + Send + Sync);
pub type HlHook<'a> = &'a (dyn Fn(&str, &str, HlMode) -> Result<Option<String>, String> + Send + Sync);

#[derive(Default)]
pub struct HtmlExportOptions<'a> {
    pub reftypes: Option<HashMap<String, (String, String)>>, pub number_headings: Option<NumberHeadings>, pub hl: Option<HlMode>, pub toc: bool,
    pub refs: RefsMode, pub id_prefix: String, pub fn_salt: String, pub hl_lang: Option<HlLangHook<'a>>, pub code_wrap: Option<CodeWrapHook<'a>>,
    pub hl_fn: Option<HlHook<'a>>, pub auto_ids: bool, pub gh_ids: bool, pub cite_style: Option<CiteStyle>
}

/// Lower an MDHTML fragment to finished HTML; returns the markup and the export's warnings.
pub fn export_html(src: &str, opts: &HtmlExportOptions) -> Result<(String, Vec<String>), String> { export_document(&import::from_mdhtml(src), opts) }

/// Bake and export a semantic document; generated navigation ids are not symbolic reference targets.
pub fn export_document(document: &crate::Document, opts: &HtmlExportOptions) -> Result<(String, Vec<String>), String> {
    let mut document = document.clone();
    bake_document(
        &mut document, &BakeOptions { reftypes: opts.reftypes.clone(), number_headings: opts.number_headings.clone(), refs: opts.refs, links: true,
            cite_style: opts.cite_style })?;
    let warnings = document.diagnostics.iter().map(ToString::to_string).collect();
    let raw_html = |node: EncodeNode<'_>, _: &str| -> Result<Option<String>, String> {
        match node {
            EncodeNode::Block(Block::Raw { format, text }) | EncodeNode::Inline(crate::Inline::Raw { format, text }) => {
                Ok(Some(if format == "html" { text.clone() } else { String::new() }))
            }
            _ => Ok(None),
        }
    };
    let html = crate::render::encode_document_with(&document, &raw_html, true)?;
    let mut ex = Exporter { dom: parse_fragment(&html, "body"), warnings, heads: Vec::new() };
    ex.run(opts)?;
    Ok((ex.dom.to_html(DOCUMENT), ex.warnings))
}

struct Exporter { dom: Dom, warnings: Vec<String>, heads: Vec<NodeId> }

/// A simple CSS length: a non-negative number with a unit or `%`.
fn css_length(s: &str) -> bool {
    const UNITS: [&str; 13] = ["px", "em", "rem", "%", "ch", "vw", "vh", "pt", "pc", "cm", "mm", "in", "ex"];
    UNITS.iter().any(|u| s.strip_suffix(u).is_some_and(|n| !n.is_empty() && n.parse::<f64>().is_ok_and(|v| v >= 0.0)))
}

/// Python `%g` formatting for the widths mdhtml computes.
fn fmt_g(v: f64) -> String {
    if v == 0.0 { return "0".to_string(); }
    let exp = v.abs().log10().floor() as i32;
    if !(-4..6).contains(&exp) {
        let mantissa = v / 10f64.powi(exp);
        let m = trim_zeros(&format!("{mantissa:.5}"));
        return format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    let decimals = (5 - exp).max(0) as usize;
    trim_zeros(&format!("{v:.decimals$}"))
}

fn trim_zeros(s: &str) -> String { if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() } }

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

fn is_unlisted(dom: &Dom, mut el: NodeId) -> bool {
    while el != DOCUMENT {
        if dom.has_class(el, "unlisted") { return true; }
        let Some(p) = dom.parent(el) else { break };
        el = p;
    }
    false
}

fn code_child(dom: &Dom, pre: NodeId) -> Option<NodeId> { dom.element_children(pre).into_iter().find(|&c| dom.is_tag(c, "code", None)) }

impl Exporter {
    fn run(&mut self, opts: &HtmlExportOptions) -> Result<(), String> {
        self.lower_panels();
        let els = elements(&self.dom);
        self.heads = els.iter().copied().filter(|&e| self.dom.tag(e).is_some_and(|n| HEADS.contains(&n)) && !is_unlisted(&self.dom, e)).collect();
        // Authored ids (present before `auto_ids` mints any) get a `data-id`
        // marker, which anchor displays key on; auto ids stay unmarked.
        for &e in &els { if let Some(i) = self.dom.attr(e, "id").map(str::to_string) { self.dom.set_attr(e, "data-id", &i).unwrap(); } }
        if opts.auto_ids { self.auto_ids(&els, opts); }
        self.prefix_ids(&els, opts);
        for &e in &els {
            if self.dom.tag(e) == Some("table") {
                self.colgroup(e)?;
                self.table_width(e);
            }
            if self.dom.tag(e) == Some("pre") { self.hl(e, opts)?; }
        }
        if opts.toc {
            let nav = self.toc_nav();
            self.prepend(DOCUMENT, nav);
        }
        Ok(())
    }

    /// Render the explicit panel contract. Titles are already non-heading headers.
    fn lower_panels(&mut self) {
        let els = elements(&self.dom);
        for &e in &els {
            if self.dom.tag(e) != Some("div") || self.dom.attr(e, "data-panel").is_none() { continue; }
            let title = self.dom.element_children(e).first().copied().filter(|&id| self.dom.tag(id) == Some("header"));
            let disclosure = self.dom.attr(e, "data-disclosure").unwrap_or("fixed").to_string();
            let folds = matches!(disclosure.as_str(), "open" | "closed");
            let label = Panel::default_label(self.dom.attr(e, "data-callout").unwrap_or(""), folds);
            if folds {
                self.dom.rename(e, "details").unwrap();
                if disclosure == "open" { self.dom.set_attr(e, "open", "").unwrap(); } else { self.dom.remove_attr(e, "open").unwrap(); }
            }
            if let Some(h) = title { if folds { self.dom.rename(h, "summary").unwrap(); } } else {
                if label.is_empty() { continue; }
                let title = self.dom.create_element(if folds { "summary" } else { "header" }, &[]);
                let text = self.dom.create_text(&label);
                self.dom.append_child(title, text).unwrap();
                self.prepend(e, title);
            }
        }
    }

    /// Ids for headings without one: `slug` rules, or `slug_github` on the verbatim text with `gh_ids`, since GitHub keeps leading and doubled spaces significant. `-1` suffixes on duplicates; explicit ids join duplicate detection and win.
    fn auto_ids(&mut self, els: &[NodeId], opts: &HtmlExportOptions) {
        let mut taken: HashSet<String> = els.iter().filter_map(|&e| self.dom.attr(e, "id").map(str::to_string)).collect();
        for i in 0..self.heads.len() {
            let h = self.heads[i];
            if self.dom.attr(h, "id").is_some() { continue; }
            let text: String = self.dom.children(h).iter().filter(|&&id| !self.dom.has_class(id, "heading-number")).map(|&id| self.dom.to_text(id)).collect();
            let base = if opts.gh_ids { slug_github(&text) } else { slug(&text) };
            let mut id = base.clone();
            let mut n = 0;
            while !taken.insert(id.clone()) {
                n += 1;
                id = format!("{base}-{n}");
            }
            if !id.is_empty() { self.dom.set_attr(h, "id", &id).unwrap(); }
        }
    }

    /// Namespace ids under `id_prefix`, plus links to in-fragment ids (`data-id` already holds each authored id, unprefixed).
    fn prefix_ids(&mut self, els: &[NodeId], opts: &HtmlExportOptions) {
        if opts.id_prefix.is_empty() && opts.fn_salt.is_empty() { return; }
        let ids: HashSet<String> = els.iter().filter_map(|&e| self.dom.attr(e, "id").map(str::to_string)).collect();
        let prefixed = |lead: &str, id: &str| {
            let salt = if id.starts_with("fn-") || id.starts_with("fnref-") { opts.fn_salt.as_str() } else { "" };
            (!opts.id_prefix.is_empty() || !salt.is_empty()).then(|| format!("{lead}{}{salt}{id}", opts.id_prefix))
        };
        for &e in els {
            if let Some(new) = self.dom.attr(e, "id").and_then(|id| prefixed("", id)) { self.dom.set_attr(e, "id", &new).unwrap(); }
            if self.dom.tag(e) == Some("a") && let Some(new) = self.dom.attr(e, "href").and_then(|h| h.strip_prefix('#'))
                    .filter(|&rest| ids.contains(rest) || self.dom.has_class(e, "xref")).and_then(|rest| prefixed("#", rest)) {
                        self.dom.set_attr(e, "href", &new).unwrap();
                    }
        }
    }

    /// Lower a `colwidths` attribute to a colgroup; `fr` values share the width remaining after fixed lengths.
    fn colgroup(&mut self, el: NodeId) -> Result<(), String> {
        let Some(widths) = self.dom.remove_attr(el, "colwidths").unwrap() else { return Ok(()) };
        let fraction = |width: &str| width.strip_suffix("fr").map(str::parse::<f64>).transpose().map_err(|_| format!("bad colwidths value {width:?}"));
        let widths = widths.split_whitespace().map(|width| Ok((width, fraction(width)?))).collect::<Result<Vec<_>, String>>()?;
        let total: f64 = widths.iter().filter_map(|(_, fraction)| *fraction).sum();
        let fixed = widths.iter().filter(|(_, fraction)| fraction.is_none()).map(|(width, _)| *width).collect::<Vec<_>>().join(" - ");
        let cg = self.dom.create_element("colgroup", &[]);
        for (width, fraction) in &widths {
            let width = match fraction {
                Some(v) if fixed.is_empty() => format!("{}%", fmt_g(v / total * 100.0)), Some(v) => format!("calc((100% - {fixed}) * {})", fmt_g(v / total)),
                None => width.to_string()
            };
            let col = self.dom.create_element("col", &[("style", &format!("width:{width}"))]);
            self.dom.append_child(cg, col).unwrap();
        }
        self.add_style(el, "table-layout:fixed;width:100%");
        self.prepend(el, cg);
        Ok(())
    }

    /// Lower a table `width` attribute to an inline style width. Runs after `colgroup`, and appends last into any existing style, so an explicit width beats `colwidths`' `width:100%`. A bare number means px, mirroring image widths; an invalid value stays as a visible attribute.
    fn table_width(&mut self, el: NodeId) {
        let Some(w) = self.dom.attr(el, "width").map(str::to_string) else { return };
        let val = if w.parse::<f64>().is_ok() { format!("{w}px") } else { w };
        if !css_length(&val) { return; }
        self.dom.remove_attr(el, "width").unwrap();
        self.add_style(el, &format!("width:{val}"));
    }

    fn prepend(&mut self, parent: NodeId, child: NodeId) {
        let first = self.dom.children(parent).first().copied();
        self.dom.insert_before(parent, child, first).unwrap();
    }

    fn add_style(&mut self, el: NodeId, css: &str) {
        let style = self.dom.attr(el, "style").map(|s| format!("{};", s.trim_end_matches([';', ' ']))).unwrap_or_default();
        self.dom.set_attr(el, "style", &format!("{style}{css}")).unwrap();
    }

    fn hl(&mut self, pre: NodeId, opts: &HtmlExportOptions) -> Result<(), String> {
        if opts.hl_lang.is_none() && opts.hl.is_none() && opts.code_wrap.is_none() { return Ok(()); }
        let Some(code) = code_child(&self.dom, pre) else { return Ok(()) };
        let mut lang = import::code_language(&self.dom, code).map(str::to_string);
        let text = self.dom.to_text(code);
        if let Some(hook) = opts.hl_lang {
            let new = hook(&text, lang.as_deref())?;
            if new != lang && let Some(l) = &new { self.dom.set_attr(code, "class", &format!("language-{l}")).unwrap(); }
            lang = new;
        }
        let mut block = pre;
        if let Some(mode) = opts.hl && let Some(l) = &lang && let Some(markup) = self.highlighted(&text, l, mode, opts)? {
            // The markup is a component with `toks`, a whole `<pre><code>`, or only its spans. Our own `<pre>` and `<code>` keep their attributes in every case.
            let markup = parse_fragment(&markup, "body");
            let root = match markup.element_children(DOCUMENT)[..] { [root] => Some(root), _ => None };
            if let Some(toks) = root.and_then(|root| markup.attr(root, "toks")) {
                block = self.dom.create_element("hl-code", &[("toks", toks)]);
                self.dom.replace(pre, block).unwrap();
                self.dom.append_child(block, pre).unwrap();
            } else {
                let spans = root.filter(|&root| markup.is_tag(root, "pre", None)).and_then(|pre| code_child(&markup, pre)).unwrap_or(DOCUMENT);
                self.dom.clear_children(code);
                for &span in markup.children(spans) {
                    let span = self.dom.import(&markup, span);
                    self.dom.append_child(code, span).unwrap();
                }
            }
        }
        if let Some(hook) = opts.code_wrap && let Some(wrapped) = hook(&self.dom.to_html(block), lang.as_deref(), &text)? {
            let wrapped = self.dom.import(&parse_fragment(&wrapped, "body"), DOCUMENT);
            self.dom.replace(block, wrapped).unwrap();
        }
        Ok(())
    }

    /// Markup for `text`: the dialect highlights itself, and every other language goes to the `hl_fn` hook.
    fn highlighted(&mut self, text: &str, lang: &str, mode: HlMode, opts: &HtmlExportOptions) -> Result<Option<String>, String> {
        const MISSING: &str = "highlighting requested but no highlighter provided: code blocks render plain (from Python, pip install 'mdhtml[hl]')";
        if matches!(lang, "markdown" | "md") { return Ok(Some(crate::highlight::highlight_md(text, "hl-"))); }
        if let Some(hook) = opts.hl_fn { return hook(text, lang, mode); }
        if !self.warnings.iter().any(|w| w == MISSING) { self.warnings.push(MISSING.into()); }
        Ok(None)
    }

    fn toc_nav(&mut self) -> NodeId {
        let nav = self.dom.create_element("nav", &[("class", "toc")]);
        let ol = self.dom.create_element("ol", &[]);
        self.dom.append_child(nav, ol).unwrap();
        let mut stack = vec![ol];
        let mut levels: Vec<Option<usize>> = vec![None];
        for &el in &self.heads.clone() {
            let lvl = self.dom.tag(el).unwrap()[1..].parse::<usize>().unwrap();
            if levels.last().unwrap().is_none() { *levels.last_mut().unwrap() = Some(lvl); }
            while lvl < levels.last().unwrap().unwrap() && stack.len() > 1 {
                stack.pop();
                levels.pop();
            }
            if lvl > levels.last().unwrap().unwrap() {
                let sub = self.dom.create_element("ol", &[]);
                let host = self.dom.children(*stack.last().unwrap()).last().copied().unwrap_or(*stack.last().unwrap());
                self.dom.append_child(host, sub).unwrap();
                stack.push(sub);
                levels.push(Some(lvl));
            }
            let li = self.dom.create_element("li", &[]);
            let text = norm_text(&self.dom, el);
            let child = match self.dom.attr(el, "id").map(str::to_string) {
                Some(id) => {
                    let a = self.dom.create_element("a", &[("href", &format!("#{id}"))]);
                    let t = self.dom.create_text(&text);
                    self.dom.append_child(a, t).unwrap();
                    a
                }
                None => self.dom.create_text(&text),
            };
            self.dom.append_child(li, child).unwrap();
            self.dom.append_child(*stack.last().unwrap(), li).unwrap();
        }
        nav
    }
}
