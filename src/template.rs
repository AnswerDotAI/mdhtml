use crate::scan::{Balance, balanced_end};
use crate::{TemplateDelimiter, TemplateForm};

use crate::ast::Operation;
/// A token's classified kind. `Unknown` is a fact (unregistered sigil, empty body, or sigil without a name), not an error: policy lives in the engine.
pub use crate::ast::TokenKind;

/// A template token as written: `body` is what its delimiters enclose, and `form` is its delimiter's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateToken { pub syntax: String, pub body: String, pub kind: TokenKind, pub name: String, pub form: TemplateForm }

impl From<TemplateToken> for Operation { fn from(t: TemplateToken) -> Self { Operation::token(t.syntax, t.body, t.kind, t.name) } }

fn match_delimiter<'a>(src: &str, start: usize, delimiters: &'a [TemplateDelimiter], block: bool) -> Option<(usize, &'a TemplateDelimiter)> {
    delimiters.iter().enumerate().filter(|(_, d)| !d.open.is_empty() && !d.close.is_empty())
        .filter(|(_, d)| !matches!((block, d.form), (true, TemplateForm::Inline) | (false, TemplateForm::Block)))
        .filter(|(_, d)| src[start..].starts_with(&d.open)).max_by_key(|(_, d)| d.open.len())
}

pub(crate) struct TemplateScan<'a> { src: &'a str, delimiters: &'a [TemplateDelimiter], last_close: Vec<Option<Option<usize>>> }

impl<'a> TemplateScan<'a> {
    pub(crate) fn new(src: &'a str, delimiters: &'a [TemplateDelimiter]) -> Self { Self { src, delimiters, last_close: vec![None; delimiters.len()] } }

    pub(crate) fn token_at(&mut self, start: usize) -> Option<(TemplateToken, usize)> {
        let (idx, d) = match_delimiter(self.src, start, self.delimiters, false)?;
        let last = (*self.last_close[idx].get_or_insert_with(|| self.src.rfind(&d.close)))?;
        (start + d.open.len() <= last).then(|| scan(self.src, start, d)).flatten()
    }
}

pub(crate) fn line_token(line: &str, delimiters: &[TemplateDelimiter]) -> Option<TemplateToken> {
    let trimmed = line.trim();
    let (_, d) = match_delimiter(trimmed, 0, delimiters, true)?;
    let (token, end) = scan(trimmed, 0, d)?;
    (end == trimmed.len()).then_some(token)
}

fn scan(src: &str, start: usize, delimiter: &TemplateDelimiter) -> Option<(TemplateToken, usize)> {
    let body_start = start + delimiter.open.len();
    let body_end = match delimiter.balance {
        Some((open, close)) => balanced_end(src, body_start, &delimiter.close, Balance::new(open, close))?,
        None => src[body_start..].find(&delimiter.close)? + body_start,
    };
    let end = body_end + delimiter.close.len();
    let body = &src[body_start..body_end];
    let (kind, name) = classify(body, delimiter.sigils.as_ref());
    Some((TemplateToken { syntax: delimiter.syntax.clone(), body: body.to_string(), kind, name, form: delimiter.form }, end))
}

/// Classify a token body against a delimiter's sigil registration. With no sigils every body is an opaque var. With sigils, the trimmed body is
/// `[sigil] name`: a registered sigil prefix picks the kind and the rest is the name; a bare name (or `.`, the implicit iterator) is a var; anything else (unregistered sigil, empty body, sigil without a name) is `Unknown`, left for the engine to judge.
fn classify(body: &str, sigils: Option<&(String, String, String)>) -> (TokenKind, String) {
    let t = body.trim();
    let Some((open, inverted, close)) = sigils else { return (TokenKind::Var, t.to_string()) };
    for (sigil, kind) in [(open, TokenKind::Open), (inverted, TokenKind::OpenInverted), (close, TokenKind::Close)] {
        if let Some(rest) = t.strip_prefix(sigil.as_str()) {
            let name = rest.trim();
            if name.is_empty() { return (TokenKind::Unknown, String::new()); }
            return (kind, name.to_string());
        }
    }
    if t == "." { return (TokenKind::Var, t.to_string()); }
    if t.is_empty() || t.starts_with(|c: char| c.is_ascii_punctuation()) { return (TokenKind::Unknown, String::new()); }
    (TokenKind::Var, t.to_string())
}
