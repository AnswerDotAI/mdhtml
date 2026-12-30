use mdhtml::wrap_md;

#[test]
fn unwraps_only_paragraphs() {
    let source = "---\ntitle: A long title\n---\n\n# A long heading stays put\n\nA prose paragraph\nthat was wrapped.\n{: .lead}\n\n```python\nx = 'code block'\n```\n\n| A | B |\n|---|---|\n| a | b |\n";
    let expected = "---\ntitle: A long title\n---\n\n# A long heading stays put\n\nA prose paragraph that was wrapped.\n{: .lead}\n\n```python\nx = 'code block'\n```\n\n| A | B |\n|---|---|\n| a | b |\n";
    assert_eq!(wrap_md(source, None, &Default::default()), expected);
    let heading = "{: .lead}\n# A long heading stays put\n";
    assert_eq!(wrap_md(heading, Some(10), &Default::default()), heading);
}

#[test]
fn wraps_nested_paragraphs_and_preserves_hard_breaks() {
    let source = "> - Alpha beta gamma delta epsilon\n\n- [ ] Alpha beta gamma delta\n\n[^n]: Alpha beta gamma delta\n\nAlpha beta\\\ngamma delta epsilon\n";
    let expected = "> - Alpha beta\n>   gamma delta\n>   epsilon\n\n- [ ] Alpha beta\n  gamma delta\n\n[^n]: Alpha beta\n    gamma delta\n\nAlpha beta\\\ngamma delta\nepsilon\n";
    assert_eq!(wrap_md(source, Some(16), &Default::default()), expected);
    assert_eq!(wrap_md("x <code>\t123</code> y", Some(22), &Default::default()), "x <code>\t123</code>\ny");
}

#[test]
fn inline_atoms_are_not_split() {
    let source = "Use `hello world` and [the docs](https://example.com/a \"long title\") near <a href=\"a  b\">here</a>.\n";
    let wrapped = wrap_md(source, Some(18), &Default::default());
    assert!(wrapped.contains("`hello world`"));
    assert!(wrapped.contains("(https://example.com/a \"long title\")"));
    assert!(wrapped.contains(r#"<a href="a  b">"#));
    assert_eq!(wrap_md(&wrapped, Some(18), &Default::default()), wrapped);
    let math = "> See \\(x % comment\n> \ty\\).";
    assert_eq!(wrap_md(math, None, &Default::default()), math);
    let html = "See <code>a  b</code> and <span class=\"math\">x\t + y</span>";
    assert_eq!(wrap_md(&format!("{html}\nhere"), None, &Default::default()), format!("{html} here"));
    let reflowed = wrap_md(html, Some(5), &Default::default());
    assert_eq!(wrap_md(&reflowed, None, &Default::default()), html);
    let lines = "See <code>a  b\nc</code>";
    assert_eq!(wrap_md(lines, None, &Default::default()), lines);
}

#[test]
fn wrapping_does_not_create_blocks() {
    let source = "alpha beta - item gamma delta # heading epsilon zeta {: .x}\n";
    let wrapped = wrap_md(source, Some(10), &Default::default());
    assert!(!wrapped.contains("\n- "));
    assert!(!wrapped.contains("\n# "));
    assert!(!wrapped.contains("\n{: "));
    assert_eq!(wrap_md("one two ![a](u) three\n", Some(8), &Default::default()), "one two ![a](u)\nthree\n");
    // Joining these lines would open a div.
    let source = ":::\nmore\n";
    assert_eq!(wrap_md(source, None, &Default::default()), source);
    for (open, close) in [("::: note", ":::"), (r#"<x-panel markdown="1">"#, "</x-panel>")] {
        let wrapped = wrap_md(&format!("{open}\nbefore {close} after\n{close}"), Some(6), &Default::default());
        assert!(!wrapped.contains(&format!("\n{close}\n")), "{wrapped}");
    }
}

#[test]
fn preserves_crlf_and_final_newline_state() {
    assert_eq!(wrap_md("One two\r\nthree four\r\n", None, &Default::default()), "One two three four\r\n");
    assert_eq!(wrap_md("One two\nthree four", None, &Default::default()), "One two three four");
}

#[test]
fn preserves_nonbreaking_spaces() {
    let source = "e.g.\u{a0}this stays together\n\n\u{a0}edge\u{a0}\n";
    assert_eq!(wrap_md(source, None, &Default::default()), source);
    assert!(wrap_md(source, Some(8), &Default::default()).contains("e.g.\u{a0}this"));
}

#[test]
fn preserves_raw_html_regions() {
    let source = "<style>\n.x { color: red }\n</style>\n\n<details>\n\n<summary>\n\nThinking\n</summary>\n\nMore details\n</details>\n";
    assert_eq!(wrap_md(source, None, &Default::default()), source);
    assert_eq!(wrap_md("<https://example.com>\ncontinues\n", None, &Default::default()), "<https://example.com> continues\n");
}
