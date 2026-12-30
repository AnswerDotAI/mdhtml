//! Fill Markdown at source positions, before rendering it.
use std::collections::HashSet;
use std::ops::Range;

use crate::{Options, TemplateSpan, TokenKind, template_tokens};

/// Can a preview wrap this single-line Markdown value in an inline element?
pub fn can_mark_inline(text: &str) -> bool { !text.contains(['\r', '\n']) && crate::block::one_paragraph(text, &Options::default()) }

/// Access to the host's values. Lookup and formatting need not convert the whole input to a common data format.
pub trait FillValue: Clone {
    type Error;

    /// Return None for a missing key, Some(null) for an explicit null. Only a missing key permits searching an outer scope.
    fn get(&self, key: &str) -> Result<Option<Self>, Self::Error>;
    fn is_null(&self) -> bool;
    fn is_truthy(&self) -> Result<bool, Self::Error>;
    /// List elements in order, or None for a non-list value.
    fn items(&self) -> Option<impl Iterator<Item = Self>>;
    fn error(message: String) -> Self::Error;
}

#[derive(Default)]
pub struct Filled {
    pub text: String, pub warnings: Vec<String>,
    /// Top-level keys looked up during expansion. Only the caller knows whether unused fields matter.
    pub used: HashSet<String>,
}

/// Expand the delimiters in options.templates. Unresolved markers stay in the source. Render each substituted value with filled(name, value).
pub fn fill_md<V: FillValue>(src: &str, data: V, options: &Options, filled: impl FnMut(&str, &V) -> Result<String, V::Error>) -> Result<Filled, V::Error> {
    let mut fill = Fill { options, frames: vec![data], filled, result: Filled::default(), missing: Vec::new() };
    fill.render(src, "", 0)?;
    if !fill.missing.is_empty() { fill.result.warnings.push(format!("fields not in values: {}", fill.missing.join(", "))); }
    Ok(fill.result)
}

fn note(notes: &mut Vec<String>, warning: String) { if !notes.contains(&warning) { notes.push(warning); } }

struct Source<'a> { src: &'a str, tokens: Vec<TemplateSpan>, close: Vec<Option<usize>> }

impl<'a> Source<'a> {
    fn new(src: &'a str, options: &Options, warnings: &mut Vec<String>) -> Self {
        let tokens = template_tokens(src, options);
        let mut close = vec![None; tokens.len()];
        let mut stack = Vec::<usize>::new();
        let unclosed = |i: usize| format!("unclosed section '{}' at line {}", tokens[i].token.name, tokens[i].line);
        for (i, t) in tokens.iter().enumerate() {
            match t.token.kind {
                TokenKind::Open | TokenKind::OpenInverted => stack.push(i),
                TokenKind::Close => {
                    let name = &t.token.name;
                    let Some(j) = stack.iter().rposition(|&k| tokens[k].token.name == *name) else {
                        note(warnings, format!("unpaired close marker '{}' at line {}", &src[t.range.clone()], t.line));
                        continue;
                    };
                    for k in stack.drain(j + 1..) { note(warnings, unclosed(k)); }
                    let open = stack.pop().unwrap();
                    if tokens[open].group == t.group { close[open] = Some(i); }
                    else { note(warnings, format!("tree-crossing range '{name}' at line {}: markers are not siblings", tokens[open].line)); }
                }
                _ => {}
            }
        }
        for k in stack { note(warnings, unclosed(k)); }
        Self { src, tokens, close }
    }
}

struct Fill<'a, V, F> { options: &'a Options, frames: Vec<V>, filled: F, result: Filled, missing: Vec<String> }

impl<V: FillValue, F: FnMut(&str, &V) -> Result<String, V::Error>> Fill<'_, V, F> {
    fn resolve(&mut self, path: &str) -> Result<Option<V>, V::Error> {
        if path == "." { return Ok(self.frames[1..].last().cloned()); }
        let mut parts = path.split('.');
        let first = parts.next().unwrap();
        for (i, frame) in self.frames.iter().enumerate().rev() {
            let Some(mut value) = frame.get(first)? else { continue };
            if i == 0 { self.result.used.insert(first.to_string()); }
            for key in parts {
                let Some(item) = value.get(key)? else { return Ok(None) };
                value = item;
            }
            return Ok(Some(value));
        }
        Ok(None)
    }

    fn render(&mut self, src: &str, name: &str, depth: usize) -> Result<(), V::Error> {
        let source = Source::new(src, self.options, &mut self.result.warnings);
        if source.tokens.is_empty() { self.result.text.push_str(src); return Ok(()); }
        if depth >= 10 { return Err(V::error(format!("substitution depth cap hit at field '{name}': possible loop in values"))); }
        self.section(&source, 0..source.tokens.len(), 0, depth)
    }

    fn section(&mut self, source: &Source<'_>, range: Range<usize>, nesting: usize, depth: usize) -> Result<(), V::Error> {
        if nesting > self.options.max_block_depth { return Err(V::error("template sections nested too deeply".into())); }
        let Source { src, tokens, close } = source;
        let mut i = range.start;
        let mut pos = if i == 0 { 0 } else { tokens[i - 1].extent.end };
        let end = tokens.get(range.end).map_or(src.len(), |t| t.extent.start);
        while i < range.end {
            let t = &tokens[i];
            let name = &t.token.name;
            let stop = close[i];
            i += 1;
            if t.token.kind == TokenKind::Unknown {
                note(&mut self.result.warnings, format!("unknown template token '{}' at line {}", &src[t.range.clone()], t.line));
            }
            if t.token.kind != TokenKind::Var && stop.is_none() { continue; }
            let value = match self.resolve(name)? {
                Some(value) if !value.is_null() => value,
                None if name == "." && t.token.kind == TokenKind::Var => {
                    note(&mut self.result.warnings, format!("{} outside any section names no frame", &src[t.range.clone()]));
                    continue;
                }
                _ => { note(&mut self.missing, name.clone()); continue; }
            };
            let Some(stop) = stop else {
                self.result.text.push_str(&src[pos..t.range.start]);
                let text = (self.filled)(name, &value)?;
                self.render(&text, name, depth + 1)?;
                pos = t.range.end;
                continue;
            };
            self.result.text.push_str(&src[pos..t.extent.start]);
            pos = tokens[stop].extent.end;
            let truthy = value.is_truthy()?;
            if t.token.kind == TokenKind::OpenInverted { if !truthy { self.section(source, i..stop, nesting + 1, depth)?; } }
            else if truthy {
                let mut expand = |item| -> Result<(), V::Error> {
                    self.frames.push(item);
                    self.section(source, i..stop, nesting + 1, depth)?;
                    self.frames.pop();
                    Ok(())
                };
                if let Some(items) = value.items() { for item in items { expand(item)?; } } else { expand(value.clone())?; }
            }
            i = stop + 1;
        }
        self.result.text.push_str(&src[pos..end]);
        Ok(())
    }
}
