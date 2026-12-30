use crate::scan::{Balance, balanced_end};
use crate::{TemplateDelimiter, TemplateForm};

use crate::ast::Operation;
/// A token's classified kind. `Unknown` is a fact (unregistered sigil, empty body, or sigil without a name), not an error: policy lives in the engine.
pub use crate::ast::TokenKind;

/// A template token as written: `body` is what its delimiters enclose, and `form` is its delimiter's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateToken { pub syntax: String, pub body: String, pub kind: TokenKind, pub name: String, pub form: TemplateForm }

impl From<TemplateToken> for Operation { fn from(t: TemplateToken) -> Self { Operation::token(t.syntax, t.body, t.kind, t.name) } }

pub(crate) fn token_at(src: &str, start: usize, delimiters: &[TemplateDelimiter], block: bool) -> Option<(TemplateToken, usize)> {
    delimiters.iter().filter(|d| !d.open.is_empty() && !d.close.is_empty())
        .filter(|d| !matches!((block, d.form), (true, TemplateForm::Inline) | (false, TemplateForm::Block))).filter(|d| src[start..].starts_with(&d.open))
        .max_by_key(|d| d.open.len()).and_then(|d| scan(src, start, d))
}

pub(crate) fn line_token(line: &str, delimiters: &[TemplateDelimiter]) -> Option<TemplateToken> {
    let trimmed = line.trim();
    let (token, end) = token_at(trimmed, 0, delimiters, true)?;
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
