use mdhtml::{wiki2gfm, wiki2mdhtml};

#[test]
fn lowers_core_wikitext_structure() {
    let source = r#"== Life ==

'''Alan Turing''' was an [[English people|English]] mathematician.<ref name="bio">citation</ref>

* one
* two with [https://example.com a source]
"#;
    let html = wiki2mdhtml(source);
    assert!(html.contains("<h2>Life</h2>"), "{html}");
    assert!(html.contains("<strong>Alan Turing</strong>"), "{html}");
    assert!(html.contains("<a href=\"./English_people\">English</a>"), "{html}");
    assert!(html.contains("<a href=\"https://example.com\">a source</a>"), "{html}");
    assert!(html.contains("class=\"footnote-ref\"") && html.contains("citation"), "{html}");
    assert!(html.contains("<ul>"), "{html}");
}

#[test]
fn list_items_can_skip_levels() {
    let html = wiki2mdhtml("** deep\n* next\n*** deeper\n* last");
    for text in ["deep", "next", "deeper", "last"] { assert!(html.contains(text), "{html}"); }
    let html = wiki2mdhtml(":* one\n:* two").replace('\n', "");
    assert!(html.starts_with("<blockquote><ul><li>one</li><li>two</li></ul></blockquote>"), "{html}");
    let html = wiki2mdhtml(":: twice").replace('\n', "");
    assert!(html.starts_with("<blockquote><blockquote><p>twice</p>"), "{html}");
}

#[test]
fn templates_are_semantic_instructions() {
    let html = wiki2mdhtml("Distance: {{convert|12|km|abbr=on}}; {{{label|unknown}}}; {{#if:x|yes|no}}; {{a|{{b=c}} d=e}}.");
    assert!(html.contains("<template data-op=\"mediawiki:transclude\" data-name=\"convert\">"), "{html}");
    assert!(html.contains("<div data-arg>12</div><div data-arg>km</div><div data-arg data-name=\"abbr\">on</div>"), "{html}");
    assert!(html.contains("<template data-op=\"mediawiki:parameter\" data-name=\"label\">"), "{html}");
    assert!(html.contains("<template data-op=\"mediawiki:function\" data-name=\"if\">"), "{html}");
    assert!(html.contains("<div data-arg data-name=\"{{b=c}} d\">e</div>"), "{html}");
}
#[test]
fn comments_are_not_content_or_template_names() {
    let html = wiki2mdhtml(
        "Before<!-- hidden --> after {{Multiple image
<!-- Essential parameters -->
|caption=Shown}}",
    );
    assert!(!html.contains("hidden") && !html.contains("Essential parameters"), "{html}");
    assert!(html.contains(r#"data-name="Multiple image""#), "{html}");
}

#[test]
fn simple_tables_lower_and_structural_expansion_falls_back() {
    let source = r#"{| class="wikitable"
! Name
! Value
|-
| a
| <math>x-y</math>
|-
| b
| 2
|}"#;
    let markdown = wiki2gfm(source);
    assert!(markdown.contains("| Name | Value |"), "{markdown}");
    assert!(markdown.contains("| a | $x-y$ |"), "{markdown}");
    let html = wiki2mdhtml(source);
    assert!(html.contains("<table class=\"wikitable\">"), "{html}");
    assert!(html.contains("<th>Name</th><th>Value</th>"), "{html}");
    assert!(html.contains("<td>a</td><td><span class=\"math inline\">x-y</span></td>"), "{html}");

    let cited = wiki2gfm(&source.replace("| 2", "| 2<ref>{{cite web|url=x}}</ref>"));
    assert!(cited.contains("| b | 2[^__note1] |"), "{cited}");

    let raw = wiki2mdhtml("{|\n! a {{!}} b\n|}");
    assert!(raw.contains("data-format=\"wikitext\""), "{raw}");
    assert!(wiki2mdhtml("{|\n! a {{PIPE}} b\n|}").contains("data-format=\"wikitext\""));

    let fallback = wiki2mdhtml("{| style=float:right\n! {{abbr|NASA|National Aeronautics and Space Administration}}\n| {{no}}\n|}");
    assert!(fallback.starts_with("<p>{| style=float:right"), "{fallback}");
    assert!(fallback.contains("data-name=\"abbr\"") && fallback.contains("data-name=\"no\""), "{fallback}");
}

#[test]
fn media_is_a_structured_image() {
    let html = wiki2mdhtml("Before [[File:Plot.png|thumb|Plot]] after");
    assert!(html.contains("<img src=\"./File:Plot.png\" alt=\"Plot\""), "{html}");
    assert!(html.contains("data-mediawiki-source=\"[[File:Plot.png|thumb|Plot]]\""), "{html}");
}

#[test]
fn math_uses_dollars_in_gfm() {
    let markdown = wiki2gfm("Inline <math>x-y</math>.\n\n<math display=\"block\">z^2</math>\n\n:<math>q</math>.");
    assert!(markdown.contains("Inline $x-y$."), "{markdown}");
    assert!(markdown.contains("$$\nz^2\n$$"), "{markdown}");
    assert!(markdown.contains("$$\nq.\n$$"), "{markdown}");
    let html = wiki2mdhtml("Inline <math>x-y</math>.\n\n<math display=\"block\">z^2</math>");
    assert!(html.contains("<span class=\"math inline\">x-y</span>"), "{html}");
    assert!(html.contains("<div class=\"math display\">z^2</div>"), "{html}");

    let multiline = wiki2mdhtml(":<math>\\rho = \\begin{cases}\n  1 & x \\le 0 \\\\\n+  2 & x > 0\n\\end{cases}</math>.");
    assert!(multiline.contains("<div class=\"math display\">\\rho = \\begin{cases}\n  1 &amp; x \\le 0"), "{multiline}");
    assert!(!multiline.contains("<pre>"), "{multiline}");
    assert!(!wiki2mdhtml("See <mathx>x</math> and :<mathx>y</math>").contains("class=\"math"));
    let sc = wiki2mdhtml("<math/> foo </math>");
    assert!(sc.contains("foo") && !sc.contains("class=\"math"), "{sc}");
}

#[test]
fn common_literal_html_uses_document_nodes() {
    let source = "<span class=\"anchor\" id=\"point\">J<sub>e</sub><sup>2</sup></span><br><small>note</small>\n\n<blockquote>\n quoted ''text''\n</blockquote>\n\n<blockquote>hello ''world''</blockquote>\n\nAfter";
    let html = wiki2mdhtml(source);
    assert!(html.contains("<span id=\"point\" class=\"anchor\">J<sub>e</sub><sup>2</sup></span><br />"), "{html}");
    assert!(html.contains("<span class=\"small\">note</span>"), "{html}");
    assert!(html.contains("<blockquote>\n<p>quoted <em>text</em></p>\n</blockquote>"), "{html}");
    assert!(html.contains("<blockquote>\n<p>hello <em>world</em></p>\n</blockquote>\n<p>After</p>"), "{html}");
    assert!(!html.contains("data-format=\"html\""), "{html}");
    assert_eq!(wiki2mdhtml("\"blockquote>hello\n\nAfter"), "<p>\"blockquote&gt;hello</p>\n<p>After</p>\n");
}

#[test]
fn standalone_html_list_items_do_not_open_raw_blocks() {
    let source = "<li style=\"color:red\">one</li>\n<li>broken<li>\n== After ==";
    let html = wiki2mdhtml(source);
    assert!(html.contains("<ul>\n<li>one</li>\n<li>broken</li>\n</ul>"), "{html}");
    assert!(html.contains("<h2>After</h2>"), "{html}");
}

#[test]
fn multiline_templates_and_references_reach_the_inline_scanner_whole() {
    let source = "Before<ref>{{cite web\n|url=x}}</ref>.\n\n{{Infobox\n|name=Example\n|nested={{small|yes}}\n|link=[[d|e]]\n}}\n\nAfter";
    let document = mdhtml::parse_wikitext(source);
    let markdown = mdhtml::render_gfm(&document);
    assert!(!markdown.contains("<ref"), "{markdown}");
    let label = &document.footnotes[0].label;
    assert!(markdown.contains(&format!("Before[^{label}]")) && markdown.contains(&format!("[^{label}]:")), "{markdown}");
    assert!(markdown.contains("data-name=\"cite web\""), "{markdown}");
    assert!(markdown.contains("data-name=\"Infobox\""), "{markdown}");
    assert!(markdown.contains("data-name=\"nested\""), "{markdown}");
    assert!(markdown.contains("data-name=\"link\""), "{markdown}");
    assert!(!markdown.lines().any(|line| line.trim() == "}}"), "{markdown}");
}

#[test]
fn multiline_math_is_not_template_syntax() {
    let html = wiki2mdhtml(":<math>\n\\mathbf{{a}} = 1</math>");
    assert!(html.contains("\\mathbf{{a}} = 1</div>"), "{html}");
    assert!(!html.contains("<template"), "{html}");
}

#[test]
fn block_html_with_wikitext_inside_is_one_raw_island() {
    let html = wiki2mdhtml("<div class=\"thumb\">\n{|\n! image\n| [[File:x.png]]\n|}\n</div>\n\nAfter");
    assert_eq!(html.matches("data-format=\"wikitext\"").count(), 1, "{html}");
    assert!(!html.contains("```"), "{html}");
    assert!(html.ends_with("<p>After</p>\n"), "{html}");
    let html = wiki2mdhtml("<div class=\"x\" />\n\n<gallery />\n\n<div><divider>x</divider></div>\n\nAfter");
    assert!(html.matches("data-format=\"wikitext\"").count() == 3 && html.ends_with("<p>After</p>\n"), "{html}");
}

#[test]
fn behavior_switches_work_mid_line_without_capturing_blank_underscores() {
    let html = wiki2mdhtml("Before __NOTOC__ and ____ and ___NOTOC__ after");
    assert_eq!(html.matches(r#"<span data-mediawiki-behavior="NOTOC"></span>"#).count(), 2, "{html}");
    assert!(html.contains("and ____ and _<span"), "{html}");
}

#[test]
fn balanced_html_tags_handle_comments_prefixes_and_self_closing() {
    let block = wiki2mdhtml("<div><!-- </div> -->\nstill\n</div>\n\nAfter");
    assert_eq!(block.matches("data-format=\"wikitext\"").count(), 1, "{block}");
    assert!(block.contains("still") && block.ends_with("<p>After</p>\n"), "{block}");
    let prefix = wiki2mdhtml("<span><spanned><span>a</span></span>");
    assert!(prefix.starts_with("<p><span>") && prefix.ends_with("</span></p>\n") && prefix.contains("<span>a</span>"), "{prefix}");
    assert_eq!(
        wiki2mdhtml("<span><span/>a</span>"), "<p><span><script type=\"application/vnd.mdhtml.raw\" data-format=\"html\"><span/></script>a</span></p>\n"
    );
}
