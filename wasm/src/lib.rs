//! The browser's calls into `mdhtml`, through the plain C ABI, which `mdhtml.js` wraps. Strings cross as UTF-8 in the module's memory: JavaScript writes its argument into a buffer from `alloc`, and reads each result from the pointer and length it gets back, then frees it.

#![cfg(all(target_arch = "wasm32", target_os = "unknown"))]

use mdhtml::{Options, TemplateDelimiter, check_templates, md2mdhtml as render_md};
use std::ptr::slice_from_raw_parts_mut;

/// A buffer of `len` bytes for JavaScript to write into.
#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 { Box::into_raw(vec![0u8; len].into_boxed_slice()).cast() }

/// Free a result.
///
/// # Safety
/// `ptr` and `len` must be a result's pointer and length, not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn free(ptr: *mut u8, len: usize) { drop(unsafe { Box::from_raw(slice_from_raw_parts_mut(ptr, len)) }) }

/// Take back a buffer that JavaScript filled with UTF-8.
unsafe fn take(ptr: *mut u8, len: usize) -> String { unsafe { String::from_utf8_unchecked(Box::from_raw(slice_from_raw_parts_mut(ptr, len)).into_vec()) } }

/// One template delimiter, from the six strings that `delimiterFields` in `mdhtml.js` makes. `balance` and `sigils` separate their parts with U+001F.
fn delimiter([syntax, open, close, form, balance, sigils]: &[&str; 6]) -> Result<TemplateDelimiter, String> {
    TemplateDelimiter::new(syntax, open, close, form, &parts(balance), &parts(sigils))
}

fn parts(list: &str) -> Vec<&str> { if list.is_empty() { Vec::new() } else { list.split('\u{1f}').collect() } }

/// The options that `math` and `templates` name, or why they don't make any.
fn options(math: &str, templates: &str) -> Result<Options, String> {
    let fields: Vec<&str> = templates.split('\0').collect();
    let templates = fields.as_chunks().0.iter().map(delimiter).collect::<Result<Vec<_>, _>>()?;
    check_templates(&templates)?;
    Ok(Options { math: math.parse()?, templates, ..Options::default() })
}

/// Render Markdown to an MDHTML fragment. `math` is a mode's name, as in Python. `templates` holds each delimiter's fields, all separated by NULs. Returns the result's pointer in the high 32 bits and its length in the low 31 bits. Bit 31 is set when the result is an error message instead.
///
/// # Safety
/// `ptr` and `len`, `mptr` and `mlen`, and `tptr` and `tlen` must each be a buffer from `alloc` holding UTF-8, which this takes and frees.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn md2mdhtml(ptr: *mut u8, len: usize, mptr: *mut u8, mlen: usize, tptr: *mut u8, tlen: usize) -> u64 {
    let (src, math, templates) = unsafe { (take(ptr, len), take(mptr, mlen), take(tptr, tlen)) };
    let (text, failed) = match options(&math, &templates) { Ok(options) => (render_md(&src, &options), false), Err(error) => (error, true) };
    let text = text.into_bytes().into_boxed_slice();
    let len = text.len() as u64;
    ((Box::into_raw(text).cast::<u8>() as u64) << 32) | (u64::from(failed) << 31) | len
}
