#[cfg(feature = "dom")] use mdhtml::export_html::{HlMode, HtmlExportOptions, export_html};
use mdhtml::{Options, parse, render, render_md};

#[test]
fn nested_attribute_lists_bind_to_blocks_and_source_metadata() {
    let source = r"::: box
{: #sec-above}
## Heading

| A |
|---|
: Caption {#tbl-caption}
{: #tbl-below}
:::

> ## Quoted
> {: #sec-below}

- item

  {: #eq-above}
  \[
  x = y
  \]
";
    let options = Options { nested_spans: true, ..Default::default() };
    let document = parse(source, &options);
    assert!(document.diagnostics.is_empty());
    let spans = mdhtml::block_spans(source, &options);
    let ids: Vec<_> = spans.iter().filter_map(|span| span.id.as_deref()).collect();
    assert_eq!(ids, ["sec-above", "tbl-below", "sec-below", "eq-above"], "{}", render(&document));
    assert!(spans.iter().all(|span| span.id == span.attrs.as_ref().and_then(|attrs| attrs.id.clone())));
    let canonical = render_md(&document);
    assert_eq!(render(&parse(&canonical, &options)), render(&document), "{canonical}");
}
#[test]
fn panel_titles_and_nested_panels_roundtrip() {
    let source = ":::: callout-note\n## Outer\n\n::: {.callout-tip collapse=\"true\"}\n### Inner\n\nBody.\n:::\n::::\n";
    let doc = parse(source, &Options::default());
    let canonical = render_md(&doc);
    assert_eq!(parse(&canonical, &Options::default()).blocks, doc.blocks);
    let html = render(&doc);
    assert!(html.contains("<header>Outer</header>"));
    assert!(html.contains("<header>Inner</header>"));
    assert!(!html.contains("<h2") && !html.contains("<h3"));
}

#[test]
fn table_dash_widths_roundtrip() {
    let source = "| A | B |\n|:---|---------:|\n| x | y |\n";
    let options = Options::default();
    let document = parse(source, &options);
    let html = render(&document);
    assert!(html.contains(r#"colwidths="3fr 9fr""#));
    let canonical = render_md(&document);
    assert_eq!(render(&parse(&canonical, &options)), html);
}

#[test]
fn canonical_markdown_preserves_mdhtml_tree() {
    let source = r#"---
title: Shared IR
---

# A *literal* heading {#top .lead}

Paragraph with **strong**, ==marked==, `code`{.api}, a [link](https://fast.ai/), <https://fast.ai/docs>, info@fast.ai, and math \(x^2\).
{: .intro}

> Quoted *text*.

- [x] done
- [ ] next

Term {#term}
: A definition.

| Left | Right |
|:-----|------:|
| a | b |
: Caption {#tbl-one}

``` rust {.numberLines}
fn main() {}
```

::: note {#box}
Inside a div.
:::

\[
y = 2
\]

![Plot](plot.png){#fig-plot}
{: data-kind="chart"}

Inline `<w:br/>`{=docx} data.

```{=docx}
<w:p/>
```

```{python}
1 + 1
```

<section>
<p>Raw HTML.</p>
</section>

Text with a note[^n].

[^n]: Note body.
"#;
    let options = Options { implicit_figures: true, ..Options::default() };
    let document = parse(source, &options);
    let canonical = render_md(&document);
    let reparsed = parse(&canonical, &options);
    assert_eq!(render(&reparsed), render(&document), "canonical Markdown:\n{canonical}");
    assert_eq!(reparsed.frontmatter, document.frontmatter);
    #[cfg(feature = "dom")]
    {
        let code = render(&parse("```python\nx = 1\n```\n\n```md\n# Title\n```", &options));
        let (html, warnings) = export_html(&code, &HtmlExportOptions { hl: Some(HlMode::Spans), ..Default::default() }).unwrap();
        assert!(html.contains("<code class=\"language-python\">x = 1\n</code>") && html.contains("hl-markup-heading"));
        assert_eq!(warnings.len(), 1);
    }
}

#[test]
fn diagnostics_are_structured_in_rust() {
    let document = parse("::: note\nunclosed\n", &Options::default());
    let diagnostic = &document.diagnostics[0];
    assert_eq!(diagnostic.code, "unclosed");
    assert_eq!(diagnostic.line, Some(1));
    assert_eq!(diagnostic.to_string(), "line 1: unclosed fenced div (expected ':::')");
}

#[test]
fn thematic_break_has_one_spelling() {
    let options = Options::default();
    let document = parse("before\n\n---\n\nafter\n", &options);
    assert_eq!(render(&document), "<p>before</p>\n<hr />\n<p>after</p>\n");
    assert_eq!(render_md(&document), "before\n\n---\n\nafter\n\n");

    for source in ["***", "___", "----", "- - -", "* * *", "_ _ _", " ---", "--- ", "-*-", "-----"] {
        let document = parse(source, &options);
        assert!(!render(&document).contains("<hr"), "unexpected thematic break for {source:?}");
        let canonical = render_md(&document);
        let reparsed = parse(&canonical, &options);
        assert_eq!(render(&reparsed), render(&document), "source: {source:?}; canonical Markdown: {canonical:?}");
    }
}

#[test]
fn canonical_markdown_escapes_only_syntax_forming_hyphens() {
    let options = Options::default();
    let source = r#"## Post-classical

decision-making stays plain.
\-word
\--
\----

\- list-looking text
\---

> \- quoted list-looking text

- first line
  \- continuation that looks like a nested list
"#;
    let document = parse(source, &options);
    let canonical = render_md(&document);
    assert!(canonical.contains("## Post-classical"));
    assert!(canonical.contains("decision-making stays plain.\n-word\n--\n----"));
    assert!(canonical.contains("\\- list-looking text\n\\---"));
    assert!(canonical.contains("> \\- quoted list-looking text"));
    assert!(canonical.contains("  \\- continuation that looks like a nested list"));
    assert_eq!(render(&parse(&canonical, &options)), render(&document), "canonical Markdown:\n{canonical}");
}

#[test]
fn decodes_named_and_numeric_entities() {
    assert_eq!(mdhtml::decode_entities("&amp; &lt; &gt; &quot; &apos; &nbsp;"), "& < > \" ' \u{00A0}");
    assert_eq!(mdhtml::decode_entities("&AElig;&zwnj;&ngE;&CounterClockwiseContourIntegral;"), "Æ\u{200C}≧\u{0338}∳");
    assert_eq!(mdhtml::decode_entities("&&amp; &unknown; &amp &#0; &#x1F980; &#65;"), "&& &unknown; &amp \u{FFFD} 🦀 A");
}

#[test]
fn scan_balanced_quotes_and_nesting() {
    let src = r#"${make({"x": "}"})} rest"#;
    assert_eq!(mdhtml::scan::balanced_end(src, 2, "}", mdhtml::scan::Balance::new('{', '}')), Some(18));
}

#[test]
fn flanking_punct_covers_ascii_and_unicode_punctuation() {
    let options = Options::default();
    for ch in ['!', '"', '-', '_', '¡', '«', '»', '—', '“', '”', '。', '（', '\u{1E95E}', '\u{1E95F}'] {
        let html = mdhtml::md2mdhtml(&format!("a*{ch}x* "), &options);
        assert!(!html.contains("<em>"), "expected punctuation U+{:04X} to block left-flanking: {html}", ch as u32);
    }
    for ch in ['a', 'Z', '0', 'é', '日', '©', '±', '🦀', '\u{1E95D}', '\u{1E960}'] {
        let html = mdhtml::md2mdhtml(&format!("a*{ch}x* "), &options);
        assert!(html.contains("<em>"), "expected non-punctuation U+{:04X} to allow left-flanking: {html}", ch as u32);
    }
}

#[test]
fn borrowed_block_matches_standalone_document() {
    for source in [
        "# A *heading* {#title}", "> - nested **list**\n> - second item", "| A | B |\n|---|---|\n| a | b |", "::: note\nText with ^[an *inline* note].\n:::",
        "Named[^a], missing[^missing], and ^[inline].\n\n[^a]: A document-level definition.", "<div>raw <b>HTML</b></div>", "```rust\nlet x = 1;\n```",
    ] {
        let doc = parse(source, &Options::default());
        assert!(!doc.blocks.is_empty());
        for block in &doc.blocks {
            let standalone = mdhtml::Document { blocks: vec![block.clone()], ..mdhtml::Document::default() };
            assert_eq!(mdhtml::render_block(block), render(&standalone), "{source}");
        }
    }
}

#[test]
fn selectable_blocks_keep_their_source_and_share_footnotes() {
    let open = "<div markdown=\"1\">\r\n";
    let data = "Café results[^data].\r\n";
    let replication = "A replication[^rep] used the same data[^data].\r\n";
    let close = "</div>\r\n";
    let source = format!("{open}{data}\r\n{replication}{close}\r\n[^rep]: Independent run.\r\n[^data]: Survey records.");
    let (doc, sources) = mdhtml::parse_spanned(&source, &Options::default());
    assert_eq!(sources, [open, data, replication, close]);

    let (parts, endnotes) = mdhtml::render::encode_document_parts_with(&doc, &|_, _| Ok(None), true).unwrap();
    assert_eq!(parts.len(), sources.len());
    assert!(parts[1].contains(">1</a>"));
    assert!(parts[2].split_once(">2</a>").unwrap().1.contains(">1</a>"));
    assert!(endnotes.split_once("Survey records.").unwrap().1.contains("Independent run."));
    assert!(endnotes.contains("href=\"#fnref-data-2\""));
    assert_eq!(parts.concat() + &endnotes, render(&doc));
}

#[test]
fn canonical_frontmatter_retains_yaml() {
    let header = r#"---
"quoted key": [one, two]
title: "001"
# Keep the author's YAML
authors:
- Alice
- Bob
summary: |
  First line.
  Second line.
...
"#;
    let source = format!("{header}\n# Body\n");
    let document = parse(&source, &Options::default());
    let canonical = render_md(&document);
    assert!(canonical.starts_with(header), "canonical Markdown:\n{canonical}");
    assert_eq!(document.meta()[0], ("title".into(), "001".into()));
    assert_eq!(render(&parse(&canonical, &Options::default())), render(&document));
    let (payload, body) = mdhtml::frontmatter::split(&source);
    assert!(payload.contains("- Alice\n") && payload.contains("  Second line.\n"));
    assert_eq!(body, "\n# Body\n");
    for source in ["---\n\nPlain prose.\n---\n", "---\n# Heading\n---\n", "---\nhttps://fast.ai\n---\n"] {
        assert_eq!(mdhtml::frontmatter::split(source), ("", source));
    }
}

#[test]
fn serializes_structure_and_attributes() {
    let doc = mdhtml::Document { blocks: vec![
        mdhtml::Block::Heading {
            level: 2,
            attrs: mdhtml::Attr::with_class("lead"),
            children: vec![mdhtml::Inline::Text("A *literal* title".into())],
            number: None,
        }, mdhtml::Block::Paragraph {
            attrs: mdhtml::Attr { id: Some("intro".into()), ..mdhtml::Attr::default() },
            children: vec![
                mdhtml::Inline::Text("See ".into()),
                mdhtml::Inline::Strong { attrs: mdhtml::Attr::default(), children: vec![mdhtml::Inline::Text("this".into())] },
            ],
        },
    ], ..mdhtml::Document::default() };
    assert_eq!(render_md(&doc), "## A \\*literal\\* title {.lead}\n\nSee **this**\n{: #intro}\n\n");
}

#[test]
fn chooses_fence_longer_than_payload() {
    let doc = mdhtml::Document {
        blocks: vec![mdhtml::Block::CodeBlock { attrs: mdhtml::Attr::default(), lang: Some("rs".into()), text: "let x = ```;\n".into() }],
        ..mdhtml::Document::default() };
    let markdown = render_md(&doc);
    assert!(markdown.starts_with("````rs\n"), "{markdown}");
}

#[cfg(feature = "dom")]
fn mdhtml_roundtrip(source: &str) -> mdhtml::Document {
    let document = mdhtml::import::from_mdhtml(source);
    let markdown = render_md(&document);
    let reparsed = mdhtml::import::parse_md(&markdown, &Default::default());
    assert_eq!(reparsed.blocks, document.blocks, "{markdown}");
    document
}

#[cfg(feature = "dom")]
#[test]
fn complex_table_fallback_keeps_inline_structure() {
    let document = mdhtml_roundtrip(
        "<table><tbody><tr><td><a href=\"https://fast.ai/\"><span class=\"label\">site</span></a> <img src=\"plot.png\" alt=\"plot\"></td></tr></tbody></table>",
    );
    let mdhtml::Block::Table { rows, .. } = &document.blocks[0] else { panic!("expected table") };
    let mdhtml::TableEntry::Row(row) = &rows[0] else { panic!("expected row") };
    let mdhtml::Block::Paragraph { children, .. } = &row.cells[0].content[0] else { panic!("expected cell paragraph") };
    assert!(matches!(&children[0], mdhtml::Inline::Link { children, url, .. }
        if url == "https://fast.ai/" && matches!(&children[0], mdhtml::Inline::Span { attrs, .. } if attrs.classes == ["label"])));
    assert!(matches!(&children[2], mdhtml::Inline::Image { alt, url, .. } if alt == "plot" && url == "plot.png"));
}

#[cfg(feature = "dom")]
#[test]
fn simple_table_uses_markdown_for_math_cells() {
    let document = mdhtml_roundtrip(
        "<table class=\"wikitable\"><caption></caption><thead><tr><th>Object</th><th><span class=\"math inline\">x-y</span></th></tr></thead>\
         <tbody><tr><td>Moon</td><td>0.06</td></tr></tbody></table>",
    );
    let markdown = render_md(&document);
    assert!(markdown.contains(r"| Object | \(x-y\) |"), "{markdown}");
    assert!(markdown.contains("{: .wikitable}"), "{markdown}");
    assert!(!markdown.contains("\n: \n"), "{markdown}");
}

#[cfg(feature = "dom")]
#[test]
fn semantic_templates_preserve_operands_without_guessing_content() {
    let document = mdhtml_roundtrip(
        "<p><template data-op=\"wiki:transclude\" data-name=\"flag\"><div data-arg><em>Algeria</em></div></template></p>\
         <p><template data-op=\"wiki:transclude\" data-name=\"pair\"><div data-arg data-name=\"first\">a</div><div data-arg>b</div></template></p>",
    );
    for (block, count) in document.blocks.iter().zip([1, 2]) {
        let mdhtml::Block::Paragraph { children, .. } = block else { panic!("expected paragraph") };
        let mdhtml::Inline::Operation(operation) = &children[0] else { panic!("expected instruction") };
        assert_eq!(operation.args.len(), count);
        assert_eq!(operation.content, None);
    }
    let mdhtml::Block::Paragraph { children, .. } = &document.blocks[0] else { unreachable!() };
    let mdhtml::Inline::Operation(operation) = &children[0] else { unreachable!() };
    let mdhtml::Block::Paragraph { children, .. } = &operation.args[0].content[0] else { panic!("expected operand prose") };
    assert!(matches!(&children[0], mdhtml::Inline::Emph { .. }));
}

#[cfg(feature = "dom")]
#[test]
fn semantic_templates_keep_ambiguous_or_unmarked_contents_raw() {
    let document = mdhtml_roundtrip(
        "<template data-op=\"wiki:transclude\"><div data-content>a</div><div data-content>b</div></template>\
         <template data-op=\"vendor:unknown\"><em>unmarked</em></template>\
         <template data-op=\"wiki:mixed\"><div data-arg>a</div>tail</template>",
    );
    assert_eq!(document.blocks.len(), 3);
    assert!(document.blocks.iter().all(|block| matches!(block, mdhtml::Block::Html { .. })));
}

#[cfg(feature = "dom")]
#[test]
fn semantic_template_selected_content_preserves_blocks() {
    let document = mdhtml_roundtrip(
        "<template data-op=\"vendor:section\" data-name=\"box\"><div data-arg>option</div><div data-content><p>Hello <em>there</em>.</p><ul><li>One</li></ul></div></template>",
    );
    let mdhtml::Block::Operation(operation) = &document.blocks[0] else { panic!("expected instruction") };
    assert_eq!(operation.content, Some(1));
    assert_eq!(operation.args.len(), 2);
    assert!(matches!(operation.args[1].content.as_slice(), [mdhtml::Block::Paragraph { .. }, mdhtml::Block::List { .. }]));
}

#[test]
fn raw_html_sanitizes_bypasses_and_preserves_trusted_mdhtml() {
    let options = Options::default();
    let escaped_cases = [
        "<div>\n<p \"><script>alert(1)</script><p \">\n</div>\n", "<div>\n<!-- --!><script>alert(1)</script>-->\n</div>\n", "<div><p_bad>x</p_bad></div>\n",
        "Hi <!-- --!><script>alert(1)</script>-->", "Hi <!--><script>alert(1)</script>-->", "Hi <!---><script>alert(1)</script>-->",
        "Hi <p\u{00a0}a=\"><script>alert(1)</script>\"> there", "Hi <p\x0ba=\"><style>body{color:red}</style>\"> there",
        "Hi <p a=\u{00a0}\"><script>alert(1)</script>\"> there",
        "<div>\n<script type=\"application/vnd.mdhtml.raw\" data-format=\"html\" data-encoding=\"base64\">PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==</script>\n</div>\n",
        "<div>\n<script type=\"text/python-block\">print(1)</script>\n</div>\n",
    ];
    for src in escaped_cases {
        let html = mdhtml::md2mdhtml(src, &options);
        assert!(!html.contains("<script") && !html.contains("<style") && !html.contains("<p_bad>") && !html.contains("</p_bad>"), "{src:?} -> {html}");
    }
    let malformed_open_cases = [
        ("<div>\n<p \"a=\"<!--\">text <script>alert(1)</script> -->\n</div>\n", "&lt;p "),
        ("<div>\n<div \"x=\"<!--\"><style>body{color:red}</style>\n</div>\n", "&lt;div "),
    ];
    for (src, escaped) in malformed_open_cases {
        let html = mdhtml::md2mdhtml(src, &options);
        assert!(html.contains(escaped), "{src:?} -> {html}");
    }
    #[cfg(feature = "dom")]
    {
        let check_dom = |src: &str, html: &str| {
            let dom = fast5ever::parse_fragment(html, "body");
            let mut stack = vec![fast5ever::DOCUMENT];
            while let Some(id) = stack.pop() {
                assert!(!matches!(dom.tag(id), Some("script" | "style" | "p_bad")), "{src:?} -> live element in {html}");
                stack.extend_from_slice(dom.children(id));
            }
        };
        for src in escaped_cases.into_iter().chain(malformed_open_cases.into_iter().map(|(s, _)| s)) {
            check_dom(src, &mdhtml::md2mdhtml(src, &options));
            let (exported, _) = export_html(&render(&mdhtml::import::parse_md(src, &options)), &HtmlExportOptions::default()).unwrap();
            check_dom(src, &exported);
        }
        let raw_md = "```{=html}\n<video src=\"x.mp4\"></video><iframe src=\"y\"></iframe>\n```\n";
        let (exported, _) = export_html(&render(&mdhtml::import::parse_md(raw_md, &options)), &HtmlExportOptions::default()).unwrap();
        assert!(exported.contains("<video src=\"x.mp4\"></video>") && exported.contains("<iframe src=\"y\"></iframe>"), "{exported}");
        // Trusted callback/DOM MDHTML elements survive import and HTML export intact.
        let trusted = "<p><iframe src=\"https://y.example\"></iframe></p>\n<details><summary>PDF</summary><embed src=\"a.pdf\"></details>\n<p><math><mi>x</mi></math></p>\n";
        let (exported, _) = export_html(&render(&mdhtml::import::from_mdhtml(trusted)), &HtmlExportOptions::default()).unwrap();
        assert!(
            exported.contains("<iframe src=\"https://y.example\"></iframe>") && exported.contains("<details>")
                && exported.contains("<summary>PDF</summary><embed src=\"a.pdf\">") && exported.contains("<math><mi>x</mi></math>"), "{exported}"
        );
    }
}

#[test]
fn inline_and_canonical_edge_cases_preserve_semantics() {
    let options = Options::default();
    for (src, title) in [(r#"[x](https://a.com "a)b")"#, "a)b"), (r#"[x](https://a.com "a(b")"#, "a(b"), (r#"[x](https://a.com "a<b")"#, "a&lt;b")] {
        assert_eq!(mdhtml::md2mdhtml(src, &options), format!("<p><a href=\"https://a.com\" title=\"{title}\">x</a></p>\n"));
    }
    assert_eq!(mdhtml::md2mdhtml("foo\\\\\nbar", &options), "<p>foo\\\nbar</p>\n");
    assert_eq!(mdhtml::md2mdhtml("foo\\\nbar", &options), "<p>foo<br />\nbar</p>\n");
    assert_eq!(mdhtml::md2mdhtml(".a@b.com", &options), "<p><a href=\"mailto:.a@b.com\">.a@b.com</a></p>\n");
    assert_eq!(mdhtml::md2mdhtml("mailto:.a@b.com", &options), "<p><a href=\"mailto:.a@b.com\">mailto:.a@b.com</a></p>\n");
    assert_eq!(mdhtml::md2mdhtml("2. Not a list\n{: .note}\n", &options), "<p class=\"note\">2. Not a list</p>\n");

    let list_doc = parse("- {: #item1 .hi} [x] done\n\n  second para\n", &options);
    let canonical = render_md(&list_doc);
    assert!(!canonical.contains("  \n"), "trailing spaces on blank loose-list line:\n{canonical:?}");
    assert_eq!(render(&parse(&canonical, &options)), render(&list_doc), "{canonical}");

    assert_eq!(mdhtml::md2mdhtml("[x](url ", &options), "<p>[x](url</p>\n");
    assert_eq!(mdhtml::inlines("[x](url ", &options).len(), 1);
    let brace_list = parse("- {: .hi} use {braces}\n- {: data-a=\"x}y\"} [y]{.c}\n", &options);
    assert!(render(&brace_list).contains("<li class=\"hi\">use {braces}</li>"));
    assert_eq!(render(&parse(&render_md(&brace_list), &options)), render(&brace_list));
    #[cfg(feature = "dom")]
    mdhtml_roundtrip(r#"<ul><li class="hi">use {braces}</li></ul>"#);

    let gfm = mdhtml::write_md::export_markdown(
        &parse("| A |\n|---|\n| 1 |\n: Cap\n\nAfter\n", &options), &mdhtml::write_md::MarkdownOptions { gfm: true, ..Default::default() }).unwrap();
    assert!(!gfm.contains("\n\n\n"), "{gfm:?}");
}

#[test]
fn table_columns_frontmatter_deflist_and_fence_spans() {
    let options = Options::default();
    #[cfg(feature = "dom")]
    {
        let table = mdhtml::import::from_mdhtml(r#"<table><tr><td colspan="1000000000" rowspan="2">a</td></tr><tr><td>b</td></tr></table>"#);
        let mdhtml::Block::Table { aligns, head, rows, foot, .. } = &table.blocks[0] else { panic!("expected table") };
        assert_eq!(mdhtml::ast::table_columns(aligns, head, rows, foot), 1_000_000_001);
    }

    assert_eq!(mdhtml::frontmatter::split("---\rtitle: CR\r---\rbody"), ("title: CR\r", "body"));
    assert_eq!(mdhtml::frontmatter::meta("---\rtitle: CR\r---\r"), vec![("title".into(), "CR".into())]);

    assert_eq!(mdhtml::md2mdhtml("T\n: d1\n{: .a}\n", &options), "<dl class=\"a\">\n<dt>T</dt>\n<dd>d1</dd>\n</dl>\n");
    assert_eq!(mdhtml::md2mdhtml("T\n: d1\n{: .a}\n: d2\n", &options), "<dl class=\"a\">\n<dt>T</dt>\n<dd>d1</dd>\n</dl>\n<p>: d2</p>\n");

    let spans = mdhtml::block_spans("```{=html}\n<p>x</p>\n```\n\n```{python}\nx = 1\n```\n\n```py\nx\n```\n{: #c}\n\n```py\nopen\n", &options);
    assert_eq!((spans[0].kind, spans[0].info.as_deref(), spans[0].lang.as_deref(), spans[0].fence_end), ("raw_block", Some("{=html}"), None, Some(2)));
    assert_eq!(
        (spans[1].kind, spans[1].info.as_deref(), spans[1].lang.as_deref(), spans[1].fence_end), ("code_block", Some("{python}"), Some("python"), Some(6))
    );
    assert_eq!((spans[2].fence_start, spans[2].fence_end, spans[2].end), (Some(8), Some(10), 12));
    assert_eq!((spans[3].fence_start, spans[3].fence_end), (Some(13), None));

    let cr_src = "a\r*b*\r\n# H\r\n";
    let slices: Vec<_> = mdhtml::source_nodes(cr_src, &options).into_iter().map(|n| match n {
        mdhtml::SourceNode::Block { span, range } => (span.kind, &cr_src[range]), mdhtml::SourceNode::Inline(i) => (i.kind, &cr_src[i.range])
    }).collect();
    assert_eq!(slices, [("paragraph", "a\r*b*\r\n"), ("text", "a"), ("emph", "*b*"), ("text", "b"), ("heading", "# H\r\n"), ("text", " H")]);
}

#[test]
fn def_markers_container_blanks_and_canonical_fences() {
    let options = Options::default();
    assert_eq!(mdhtml::md2mdhtml("Term\n:\tdef\n", &options), "<dl>\n<dt>Term</dt>\n<dd>def</dd>\n</dl>\n");
    assert_eq!(mdhtml::md2mdhtml("Term\n:\u{00A0}def\n", &options), "<p>Term\n:\u{00A0}def</p>\n");
    assert!(!mdhtml::md2mdhtml("| a |\n|---|\n| 1 |\n    : indented\n", &options).contains("<caption>"));
    assert_eq!(
        mdhtml::md2mdhtml("T1\n: d1\nT2\n: d2\n{: .foo}\n", &options), "<dl class=\"foo\">\n<dt>T1</dt>\n<dd>d1</dd>\n<dt>T2</dt>\n<dd>d2</dd>\n</dl>\n"
    );
    assert_eq!(
        mdhtml::md2mdhtml("T1\n: d1\n\nT2\n: d2\n{: .a}\n", &options),
        "<dl>\n<dt>T1</dt>\n<dd>d1</dd>\n</dl>\n<dl class=\"a\">\n<dt>T2</dt>\n<dd>d2</dd>\n</dl>\n",
    );

    assert_eq!(mdhtml::md2mdhtml("> para\n>\n> {: .cls}\n", &options), "<blockquote>\n<p>para</p>\n<p>{: .cls}</p>\n</blockquote>\n");
    let nested = Options { nested_spans: true, ..Options::default() };
    let nested_list = mdhtml::block_spans("- > # H\n  >\n  > body\n", &nested);
    assert_eq!((nested_list[2].kind, nested_list[2].start, nested_list[2].end), ("heading", 0, 1));

    let gfm_opts = mdhtml::write_md::MarkdownOptions { gfm: true, raw: &["html"], ..Default::default() };
    for src in ["T1\n: d1\nT2\n: d2\n\nNext\n", "![cap](a.png)\n\nNext\n", "```{=html}\n<div>hi</div>\n```\n\nNext\n", "```{=html}\n```\n\nNext\n"] {
        let doc = parse(src, &Options { implicit_figures: true, ..Options::default() });
        let gfm = mdhtml::write_md::export_markdown(&doc, &gfm_opts).unwrap();
        assert!(!gfm.contains("\n\n\n"), "{src:?} -> {gfm:?}");
    }

    let empty = parse("```py\n```\n", &options);
    assert_eq!(render_md(&empty), "```py\n```\n\n");
    assert_eq!(parse(&render_md(&empty), &options).blocks, empty.blocks);
}
