use mdhtml::ast::{Attr, Block, Document, Footnote, Inline};
#[cfg(feature = "dom")] use mdhtml::export_html::export_html;
use mdhtml::export_html::{HlMode, HtmlExportOptions, export_document};
#[cfg(feature = "dom")] use mdhtml::import::from_mdhtml;
use mdhtml::write_md::{GfmOptions, export_gfm};
use mdhtml::{BlockData, Fence, Options, parse, render};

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
    let ids: Vec<_> = spans.iter().filter_map(|span| span.attrs.as_ref()?.id.as_deref()).collect();
    assert_eq!(ids, ["sec-above", "tbl-below", "sec-below", "eq-above"], "{}", render(&document));
}
#[test]
fn panel_titles_and_nested_panels() {
    let source = ":::: callout-note\n## Outer\n\n::: {.callout-tip collapse=\"true\"}\n### Inner\n\nBody.\n:::\n::::\n";
    let doc = parse(source, &Options::default());
    let html = render(&doc);
    assert!(html.contains("<header>Outer</header>"));
    assert!(html.contains("<header>Inner</header>"));
    assert!(!html.contains("<h2") && !html.contains("<h3"));
    let spans = mdhtml::block_spans("::: callout-note\n[^a]: Note\n\n## Title\n:::\n", &Options { nested_spans: true, ..Default::default() });
    assert!(spans.iter().any(|s| matches!(&s.data, BlockData::PanelTitle { text, .. } if text == "Title")));
}

#[test]
fn table_dash_widths() {
    let source = "| A | B |\n|:---|---------:|\n| x | y |\n";
    let options = Options::default();
    let document = parse(source, &options);
    let html = render(&document);
    assert!(html.contains(r#"colwidths="3fr 9fr""#));
}

#[test]
fn pipe_spans_follow_the_separator_grid() {
    let source = "| {: colspan=2} Names | Title |
|---|---:|---|
| Team || Sam |
|^|^| Jo |
|^|^| Max |
| A || Last |
|^| | ^ |
| {: colspan=3} Heading |";
    let doc = parse(source, &Options::default());
    let prose = mdhtml::inlines(source, &Options::default()).into_iter().map(|node| &source[node.range]).collect::<Vec<_>>();
    assert_eq!(prose, ["Names", "Title", "Team", "Sam", "Jo", "Max", "A", "Last", "^", "^", "Heading"]);
    let html = render(&doc);
    assert!(html.contains(r#"<th colspan="2">Names</th><th>Title</th>"#), "{html}");
    assert!(html.contains(r#"<td colspan="2" rowspan="3">Team</td><td>Sam</td>"#));
    assert!(html.contains("<tr><td>Jo</td></tr>") && html.contains(r#"<td colspan="3">Heading</td>"#));
    assert!(html.contains(r#"<td>^</td><td align="right"></td><td>^</td>"#));
    let gfm = mdhtml::render_gfm(&doc);
    assert!(gfm.contains("<td>\n\nLast") && gfm.contains(r#"rowspan="3""#));
}
#[test]
fn html_export_highlights_markdown_without_a_python_highlighter() {
    let doc = parse("```python\nx = 1\n```\n\n```md\n# Title\n```", &Options::default());
    let (html, warnings) = export_document(&doc, &HtmlExportOptions { hl: Some(HlMode::Spans), ..Default::default() }).unwrap();
    assert!(html.contains("<code class=\"language-python\">x = 1\n</code>") && html.contains("hl-markup-heading"));
    assert_eq!(warnings.len(), 1);
    let hl = mdhtml::highlight_md("---\n# note: foo\n  sub: bar\ntitle: ok\n...\n", "hl-");
    assert!(
        !hl.contains("attribute\"># note:") && !hl.contains("attribute\">  sub:") && hl.contains("attribute\">title:") && hl.contains("special\">...</span>")
    );
    let tbl = parse("| A | B |\n|---|---|\n| 1 | 2 |\n{: width=\"inf\" style=\"\" colwidths=\"1fr 1fr\"}\n\n```md\n# H\n```\n", &Options::default());
    let (html, _) = export_document(&tbl, &HtmlExportOptions { hl: Some(HlMode::Spans), hl_lang: Some(&|_, _| Ok(None)), ..Default::default() }).unwrap();
    assert!(html.contains("width=\"inf\"") && !html.contains("infpx") && html.contains("style=\"table-layout:fixed;width:100%\""), "{html}");
    assert!(!html.contains("language-md") && !html.contains("hl-markup-heading"), "{html}");
}

#[test]
fn diagnostics_are_structured_in_rust() {
    let document = parse("::: note\nunclosed\n", &Options::default());
    let diagnostic = &document.diagnostics[0];
    assert_eq!(diagnostic.code, "unclosed");
    assert_eq!(diagnostic.line, Some(1));
    assert_eq!(diagnostic.to_string(), "line 1: unclosed fenced div (expected ':::')");

    let table = parse("| Title |\n| --- |\n| A | |\n| A | B |\n", &Options::default());
    assert_eq!(table.diagnostics.len(), 1);
    assert_eq!(table.diagnostics[0].line, Some(4));

    let notes =
        parse("See[^n] [x]\n\n[^n]: First\n\n    [^n]: Second\n\n[^n]: Third ^[ghost]\n\n    [x]: /evil\n\n    <div>x</div><!-- open\n", &Options::default());
    assert!(render(&notes).contains("First") && render(&notes).contains("[x]</p>") && notes.footnotes.len() == 1);
    assert!(notes.diagnostics.iter().any(|d| d.code == "duplicate-footnote") && !notes.diagnostics.iter().any(|d| d.code == "unclosed"));
}

#[test]
fn thematic_break_has_one_spelling() {
    let options = Options::default();
    let document = parse("before\n\n---\n\nafter\n", &options);
    assert_eq!(render(&document), "<p>before</p>\n<hr />\n<p>after</p>\n");

    for source in ["***", "___", "----", "- - -", "* * *", "_ _ _", " ---", "--- ", "-*-", "-----"] {
        let document = parse(source, &options);
        assert!(!render(&document).contains("<hr"), "unexpected thematic break for {source:?}");
    }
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
    let fig = Block::Figure { attrs: Default::default(), caption: vec![Inline::Text("Cap".into())], number: None,
        body: vec![Block::Paragraph { attrs: Attr::with_class("box"), children: vec![Inline::Text("x".into())] }] };
    assert!(!mdhtml::render_block(&fig).contains("\n\n<figcaption>"));
    let gap = Document { blocks: vec![Block::Paragraph {
        attrs: Default::default(),
        children: vec![Inline::FootnoteRef { label: "missing".into() }, Inline::FootnoteRef { label: "b".into() }],
    }], footnotes: vec![Footnote { label: "b".into(), blocks: Block::prose(vec![Inline::Text("Ok".into())]) }], ..Default::default() };
    assert!(render(&gap).contains("<li value=\"2\" id=\"fn-b\">"));
}

#[test]
fn selectable_blocks_keep_their_source_and_share_footnotes() {
    let container = "<div markdown=\"1\" title=\"A &amp; B\">\r\nCafé results[^data].\r\n</div>\r\n";
    let replication = "A replication[^rep] used the same data[^data].\r\n";
    let source = format!("{container}\r\n{replication}\r\n[^rep]: Independent run.\r\n[^data]: Survey records.");
    let (doc, sources) = mdhtml::parse_spanned(&source, &Options::default());
    assert_eq!(sources, [container, replication]);

    let (parts, endnotes) = mdhtml::render::encode_document_parts_with(&doc, &|_, _, _| Ok(None)).unwrap();
    assert_eq!(parts.len(), sources.len());
    assert!(parts[0].starts_with("<div title=\"A &amp; B\">\n<p>Café") && parts[0].contains(">1</a>") && parts[0].ends_with("</div>\n"));
    assert!(parts[1].split_once(">2</a>").unwrap().1.contains(">1</a>"));
    assert!(endnotes.split_once("Survey records.").unwrap().1.contains("Independent run."));
    assert!(endnotes.contains("href=\"#fnref-data-2\""));
    assert_eq!(parts.concat() + &endnotes, render(&doc));
}

#[test]
fn frontmatter_retains_yaml() {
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
    assert_eq!(document.meta()[0], ("title", "001"));
    let (payload, body) = mdhtml::frontmatter::split(&source);
    assert!(payload.contains("- Alice\n") && payload.contains("  Second line.\n"));
    assert_eq!(body, "\n# Body\n");
    for source in ["---\n\nPlain prose.\n---\n", "---\n# Heading\n---\n", "---\nhttps://fast.ai\n---\n"] {
        assert_eq!(mdhtml::frontmatter::split(source), ("", source));
    }
}

#[test]
fn gfm_preserves_literal_asterisks_and_empty_code_blocks() {
    let doc = parse("## A \\*literal\\* title\n\n```py\n```\n", &Options::default());
    let gfm = export_gfm(&doc, &Default::default()).unwrap();
    assert!(gfm.contains(r"A \*literal\* title"), "{gfm}");
    assert!(gfm.contains("```py\n```"), "{gfm}");
}

#[cfg(feature = "dom")]
#[test]
fn complex_table_import_keeps_inline_structure() {
    let document = from_mdhtml(
        "<table><tbody><tr><td><a href=\"https://fast.ai/\"><span class=\"label\">site</span></a> <img src=\"plot.png\" alt=\"plot\"></td></tr></tbody></table>",
    );
    let mdhtml::Block::Table { rows, .. } = &document.blocks[0] else { panic!("expected table") };
    let mdhtml::TableEntry::Row(row) = &rows[0] else { panic!("expected row") };
    let mdhtml::Block::Plain { children } = &row.cells[0].content[0] else { panic!("expected bare cell content") };
    assert!(matches!(&children[0], mdhtml::Inline::Link { children, url, .. }
        if url == "https://fast.ai/" && matches!(&children[0], mdhtml::Inline::Span { attrs, .. } if attrs.classes == ["label"])));
    assert!(matches!(&children[2], mdhtml::Inline::Image { alt, url, .. } if alt == "plot" && url == "plot.png"));
}

#[cfg(feature = "dom")]
#[test]
fn simple_table_uses_markdown_for_math_cells() {
    let document = from_mdhtml(
        "<table class=\"wikitable\"><caption></caption><thead><tr><th>Object</th><th><span class=\"math inline\">x-y</span></th></tr></thead>\
         <tbody><tr><td>Moon</td><td>0.06</td></tr></tbody></table>",
    );
    let gfm = export_gfm(&document, &Default::default()).unwrap();
    assert!(gfm.contains("| Object | $x-y$ |"), "{gfm}");
}

#[cfg(feature = "dom")]
#[test]
fn semantic_templates_preserve_operands_without_guessing_content() {
    let document = from_mdhtml(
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
    let document = from_mdhtml(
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
    let document = from_mdhtml(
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
        let first = r#"<section class="footnotes"><ol><li id="fn-n">First</li></ol></section>"#;
        let both = format!("{first}\n\n> {}", first.replace("First", "Second"));
        assert!(render(&mdhtml::import::parse_md(&both, &options)).contains("First"));
        let mixed = "first\nsecond[^n]\n\n> <div><b>Quoted</b></div>\n\n[^n]: <div><b>Note</b></div>\n\n<section class=\"footnotes\"><ol><li id=\"fn-n\">Duplicate</li></ol></section>";
        let doc = mdhtml::import::parse_md(mixed, &options);
        assert_eq!(doc.footnotes.len(), 1);
        assert!(doc.diagnostics.iter().any(|d| d.code == "duplicate-footnote"));
        let html = render(&doc);
        assert!(html.contains("first\nsecond") && html.contains("<strong>Quoted</strong>") && html.contains("<strong>Note</strong>"), "{html}");
        let raw_md = "```{=html}\n<video src=\"x.mp4\"></video><iframe src=\"y\"></iframe>\n```\n";
        let (exported, _) = export_html(&render(&mdhtml::import::parse_md(raw_md, &options)), &HtmlExportOptions::default()).unwrap();
        assert!(exported.contains("<video src=\"x.mp4\"></video>") && exported.contains("<iframe src=\"y\"></iframe>"), "{exported}");
        // Trusted callback/DOM MDHTML elements survive import and HTML export intact.
        let trusted = "<p><iframe src=\"https://y.example\"></iframe></p>\n<details><summary>PDF</summary><embed src=\"a.pdf\"></details>\n<p><math><mi>x</mi></math></p>\n";
        let (exported, _) = export_html(&render(&from_mdhtml(trusted)), &HtmlExportOptions::default()).unwrap();
        assert!(
            exported.contains("<iframe src=\"https://y.example\"></iframe>") && exported.contains("<details>")
                && exported.contains("<summary>PDF</summary><embed src=\"a.pdf\">") && exported.contains("<math><mi>x</mi></math>"), "{exported}"
        );
    }
}

#[test]
fn inline_and_list_edge_cases() {
    let options = Options::default();
    for (src, title) in [(r#"[x](https://a.com "a)b")"#, "a)b"), (r#"[x](https://a.com "a(b")"#, "a(b"), (r#"[x](https://a.com "a<b")"#, "a&lt;b")] {
        assert_eq!(mdhtml::md2mdhtml(src, &options), format!("<p><a href=\"https://a.com\" title=\"{title}\">x</a></p>\n"));
    }
    assert_eq!(mdhtml::md2mdhtml("foo\\\\\nbar", &options), "<p>foo\\\nbar</p>\n");
    assert_eq!(mdhtml::md2mdhtml("foo\\\nbar", &options), "<p>foo<br />\nbar</p>\n");
    assert_eq!(mdhtml::md2mdhtml(".a@b.com", &options), "<p><a href=\"mailto:.a@b.com\">.a@b.com</a></p>\n");
    assert_eq!(mdhtml::md2mdhtml("mailto:.a@b.com", &options), "<p><a href=\"mailto:.a@b.com\">mailto:.a@b.com</a></p>\n");
    assert_eq!(mdhtml::md2mdhtml("2. Not a list\n{: .note}\n", &options), "<p class=\"note\">2. Not a list</p>\n");

    assert_eq!(mdhtml::md2mdhtml("[x](url ", &options), "<p>[x](url</p>\n");
    assert_eq!(mdhtml::inlines("[x](url ", &options).len(), 1);
    let brace_list = parse("- {: .hi} use {braces}\n- {: data-a=\"x}y\"} [y]{.c}\n", &options);
    assert!(render(&brace_list).contains("<li class=\"hi\">use {braces}</li>"));

    let gfm = export_gfm(&parse("| A |\n|---|\n| 1 |\n: Cap\n\nAfter\n", &options), &Default::default()).unwrap();
    assert!(!gfm.contains("\n\n\n"), "{gfm:?}");

    for (src, want) in [
        (r#"[x](/a "t"){href="/b" title="u" .c} [y](/a){href="/b" title="u"}"#,
            "<p><a href=\"/a\" title=\"t\" class=\"c\">x</a> <a href=\"/a\" title=\"u\">y</a></p>\n"),
        (r#"![a](/i "t"){src="/j" alt="b" title="u" width="9"}"#, "<p><img src=\"/i\" alt=\"a\" title=\"t\" width=\"9\" /></p>\n"),
        (r##"[@s, p. 1]{href="#x" data-ref="x" data-suffix="x" .c}"##, "<p><a href=\"#s\" data-ref=\"\" data-suffix=\", p. 1\" class=\"c\"></a></p>\n"),
        (r#"[@a; @b]{data-refs="x" .c}"#, "<p><span data-refs class=\"c\"><a href=\"#a\" data-ref=\"\"></a><a href=\"#b\" data-ref=\"\"></a></span></p>\n"),
        (r#"<a href="/x">[@sec-a]{.c}</a>"#, "<p><a href=\"/x\"><span class=\"c\">@sec-a</span></a></p>\n"),
        ("<code><span>x</code>", "<p><code>&lt;span&gt;x</code></p>\n"),
    ] { assert_eq!(mdhtml::md2mdhtml(src, &options), want, "{src}"); }
    let quoted = mdhtml::block_spans("> [a]: /u\n> Hello\n", &Options { nested_spans: true, ..Default::default() });
    assert_eq!((quoted[1].data.kind(), quoted[1].start, quoted[1].end), ("paragraph", 1, 2));
    for src in ["    code\n[a]: /u\n", "Term\n: def\n[a]: /u\n"] {
        assert!(mdhtml::block_spans(src, &options).iter().any(|s| matches!(s.data, BlockData::LinkRef)), "{src:?}");
    }
}

#[test]
fn table_columns_frontmatter_deflist_and_fence_spans() {
    let options = Options::default();
    #[cfg(feature = "dom")]
    {
        let table = from_mdhtml(r#"<table><tr><td colspan="1000000000" rowspan="2">a</td></tr><tr><td>b</td></tr></table>"#);
        let Block::Table { head, rows, foot, .. } = &table.blocks[0] else { panic!("expected table") };
        assert_eq!(mdhtml::ast::table_columns(head, rows, foot), 1_000_000_001);
        let mut tdoc = from_mdhtml("<table><tr class=\"unnumbered\"><td><h2>Skip</h2></td></tr></table><h2>Keep</h2>");
        let bake = mdhtml::resolve::BakeOptions { number_headings: Some(mdhtml::resolve::NumberHeadings::parse("decimal").unwrap()), ..Default::default() };
        mdhtml::resolve::bake_document(&mut tdoc, &bake).unwrap();
        assert!(render(&tdoc).contains("<h2>Skip</h2>") && render(&tdoc).contains("<span class=\"heading-number\">1.</span> Keep"));
    }

    assert_eq!(mdhtml::frontmatter::split("---\rtitle: CR\r---\rbody"), ("title: CR\r", "body"));
    assert_eq!(mdhtml::frontmatter::meta("---\rtitle: CR\r---\r"), vec![("title", "CR")]);

    assert_eq!(mdhtml::md2mdhtml("T\n: d1\n{: .a}\n", &options), "<dl class=\"a\">\n<dt>T</dt>\n<dd>d1</dd>\n</dl>\n");
    assert_eq!(mdhtml::md2mdhtml("T\n: d1\n{: .a}\n: d2\n", &options), "<dl class=\"a\">\n<dt>T</dt>\n<dd>d1</dd>\n</dl>\n<p>: d2</p>\n");

    let spans = mdhtml::block_spans("```{=html}\n<p>x</p>\n```\n\n```{python}\nx = 1\n```\n\n```py\nx\n```\n{: #c}\n\n```py\nopen\n", &options);
    let [raw, script, code, open] = spans.as_slice() else { panic!("expected four spans") };
    assert!(matches!(&raw.data, BlockData::Raw { fence: Fence { start: 0, end: Some(2) }, format, .. } if format == "html"));
    assert!(
        matches!(&script.data, BlockData::Code { fence: Some(Fence { end: Some(6), .. }), info, lang: Some(lang), .. } if info == "{python}" && lang == "python")
    );
    assert!(matches!(code.data, BlockData::Code { fence: Some(Fence { start: 8, end: Some(10) }), .. }));
    assert_eq!(code.end, 12);
    assert!(matches!(open.data, BlockData::Code { fence: Some(Fence { start: 13, end: None }), .. }));

    let cr_src = "a\r*b*\r\n# H\r\n";
    let slices: Vec<_> = mdhtml::source_nodes(cr_src, &options).into_iter().map(|n| (n.kind(), &cr_src[n.range()])).collect();
    assert_eq!(slices, [("paragraph", "a\r*b*\r\n"), ("text", "a"), ("emph", "*b*"), ("text", "b"), ("heading", "# H\r\n"), ("text", "H")]);
}

#[test]
fn def_markers_container_blanks_and_gfm_spacing() {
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
    assert_eq!((nested_list[2].data.kind(), nested_list[2].start, nested_list[2].end), ("heading", 0, 1));

    let gfm_opts = GfmOptions { raw: &["html"], ..Default::default() };
    for src in ["T1\n: d1\nT2\n: d2\n\nNext\n", "![cap](a.png)\n\nNext\n", "```{=html}\n<div>hi</div>\n```\n\nNext\n", "```{=html}\n```\n\nNext\n"] {
        let doc = parse(src, &Options { implicit_figures: true, ..Options::default() });
        let gfm = export_gfm(&doc, &gfm_opts).unwrap();
        assert!(!gfm.contains("\n\n\n"), "{src:?} -> {gfm:?}");
    }
    for src in ["1. a\n\n>\n\n1. b\n", "1. a\n\n```{python}\nx = 1\n```\n\n2. b\n", "::: box\n1. a\n:::\n\n1. b\n"] {
        assert!(mdhtml::render_gfm(&parse(src, &options)).contains("<!-- -->\n\n"), "{src:?}");
    }
    assert_eq!(mdhtml::render_gfm(&parse("*a)*<x-foo>b</x-foo>", &options)), "<em>a)</em>b\n");
    assert_eq!(mdhtml::render_gfm(&parse("`a`<code>b*c</code>", &options)), "`a`<code>b&#42;c</code>\n");
    assert!(mdhtml::render_gfm(&parse("> ::: {.callout-my*note*}\n> Body\n> :::\n", &options)).contains(r"**My\*note\***"));
    #[cfg(feature = "dom")]
    {
        let dl_gfm = mdhtml::render_gfm(&from_mdhtml("<ol><li>a</li></ol><dl><dt>T</dt><dd><ol><li>b</li></ol></dd></dl><ol><li>c</li></ol>"));
        assert_eq!(dl_gfm, "1. a\n\n**T**\n\n1. b\n\n<!-- -->\n\n1. c\n");
        let fig_gfm = mdhtml::render_gfm(&from_mdhtml("<figure><ol><li>a</li></ol></figure><ol><li>b</li></ol>"));
        assert_eq!(fig_gfm, "1. a\n\n<!-- -->\n\n1. b\n");
    }
}

#[test]
fn markdown_html_keeps_inline_structure_without_dom() {
    let src = r##"See <kbd title="a > b &amp; c"><i>**key**</i></kbd>, <a href="/go">https://fast.ai [inner](/nested)</a> and <a data-ref href="#sec-x"></a>.

## H {#sec-x}

<a href="/docs"><template><template>[@missing]</template>^[inert]</template>**Docs**</a>
Before <b>open

After"##;
    let doc = parse(src, &Options::default());
    let (html, _) = export_document(&doc, &HtmlExportOptions::default()).unwrap();
    assert!(html.contains("<kbd title=\"a &gt; b &amp; c\"><em><strong>key</strong></em></kbd>"), "{html}");
    assert!(html.contains("<a href=\"/go\">https://fast.ai [inner](/nested)</a>") && html.contains("Section 1") && !html.contains("data-ref"), "{html}");
    assert!(html.contains("<strong>open</strong></p>\n<p>After</p>"), "{html}");
    assert!(html.contains("<template>[@missing]</template>") && html.contains("<strong>Docs</strong></a>") && doc.footnotes.is_empty(), "{html}");
}

#[test]
fn inline_entity_decoding_preserves_pua_and_escaped_amps() {
    let opts = Options::default();
    assert_eq!(mdhtml::md2mdhtml("*hello* \u{E000} world", &opts), "<p><em>hello</em> \u{E000} world</p>\n");
    assert_eq!(mdhtml::md2mdhtml(r#"[a](\&amp; "\&lt;")"#, &opts), "<p><a href=\"&amp;amp;\" title=\"&amp;lt;\">a</a></p>\n");
    assert_eq!(mdhtml::md2mdhtml("[a]: /\\&amp; \"\\&lt;\"\n\n[a]", &opts), "<p><a href=\"/&amp;amp;\" title=\"&amp;lt;\">a</a></p>\n");
    assert_eq!(mdhtml::md2mdhtml("foo&#32;\nbar", &opts), "<p>foo \nbar</p>\n");
    assert_eq!(mdhtml::md2mdhtml("foo&#32;  \nbar", &opts), "<p>foo \nbar</p>\n");
}

#[test]
fn gfm_verbatim_block_avoids_blank_line_drift() {
    let opts = Options { templates: vec![mdhtml::TemplateDelimiter::new("mustache", "{{", "}}", "auto", &[] as &[&str], &[] as &[&str]).unwrap()],
        ..Default::default() };
    let doc = parse("A\n\n{{x}}\n\n{{y}}\n\nB\n", &opts);
    let render = |op: &mdhtml::Operation, _: &str| Ok(if op.name == "x" { String::new() } else { "hi\n".into() });
    assert_eq!(export_gfm(&doc, &GfmOptions { template: Some(&render), ..Default::default() }).unwrap(), "A\n\nhi\n\nB\n");
}
