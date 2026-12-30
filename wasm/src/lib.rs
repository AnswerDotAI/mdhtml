//! The JS host keeps structured input values for one synchronous call. Only text crosses linear memory.

#![cfg(all(target_arch = "wasm32", target_os = "unknown"))]

use mdhtml::fill::{FillValue, fill_md};
use mdhtml::{Options, TemplateDelimiter, check_templates, parse, render};
use std::ptr::slice_from_raw_parts_mut;

/// A slot in the current call's JS values array. Slot zero holds the options and data.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct Value(i32);

#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn member(obj: Value, key: *const u8, len: usize) -> i32;
    fn array_len(obj: Value) -> i32;
    fn item(obj: Value, i: i32) -> Value;
    fn is_null(obj: Value) -> bool;
    fn truthy(obj: Value) -> bool;
    fn string(obj: Value, field: *const u8, len: usize) -> u64;
    fn emit(ptr: *const u8, len: usize);
}

impl FillValue for Value {
    type Error = String;
    fn get(&self, key: &str) -> Result<Option<Self>, String> {
        let index = unsafe { member(*self, key.as_ptr(), key.len()) };
        Ok((index >= 0).then_some(Value(index)))
    }
    fn is_null(&self) -> bool { unsafe { is_null(*self) } }
    fn is_truthy(&self) -> Result<bool, String> { Ok(unsafe { truthy(*self) }) }
    fn items(&self) -> Option<impl Iterator<Item = Self>> {
        let len = unsafe { array_len(*self) };
        (len >= 0).then(|| (0..len).map(|i| unsafe { item(*self, i) }))
    }
    fn error(message: String) -> String { message }
}

impl Value {
    fn text(self, field: &str) -> Result<String, String> {
        let buffer = unsafe { string(self, field.as_ptr(), field.len()) };
        if buffer == 0 { return Err(String::new()); } // JavaScript rethrows the callback exception.
        Ok(unsafe { take((buffer >> 32) as *mut u8, buffer as usize) })
    }
    fn option(self, key: &str, default: &str) -> Result<String, String> { self.get(key)?.map_or_else(|| Ok(default.into()), |v| v.text("")) }
    fn array<T>(self, key: &str, f: impl Fn(Value) -> Result<T, String>) -> Result<Vec<T>, String> {
        let Some(v) = self.get(key)? else { return Ok(Vec::new()); };
        v.items().ok_or_else(|| format!("{key} must be an array"))?.map(f).collect()
    }
    fn delimiter(self) -> Result<TemplateDelimiter, String> {
        let parts = |key| self.array(key, |v| v.text(""));
        TemplateDelimiter::new(
            &self.option("syntax", "")?, &self.option("open", "")?, &self.option("close", "")?, &self.option("form", "auto")?, &parts("balance")?,
            &parts("sigils")?)
    }
}

fn send(text: &str) { unsafe { emit(text.as_ptr(), text.len()); } }

fn process(src: &str, args: Value) -> Result<String, String> {
    let templates = args.array("templates", Value::delimiter)?;
    check_templates(&templates)?;
    let options = Options { math: args.option("math", "brackets")?.parse()?, templates, ..Options::default() };
    if let Some(data) = args.get("data")? {
        let filled = fill_md(src, data, &options, |name, value| value.text(name))?;
        for warning in filled.warnings { send(&warning); }
        return Ok(filled.text);
    }
    let document = parse(src, &options);
    for diagnostic in &document.diagnostics { send(&diagnostic.to_string()); }
    Ok(render(&document))
}

/// Allocate a UTF-8 buffer for JavaScript.
#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 { Box::into_raw(vec![0u8; len].into_boxed_slice()).cast() }

unsafe fn take(ptr: *mut u8, len: usize) -> String { unsafe { String::from_utf8_unchecked(Box::from_raw(slice_from_raw_parts_mut(ptr, len)).into_vec()) } }

/// # Safety
/// Takes ownership of a UTF-8 buffer from `alloc`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn can_mark_inline(ptr: *mut u8, len: usize) -> bool { mdhtml::fill::can_mark_inline(&unsafe { take(ptr, len) }) }

/// Emit warnings followed by the result or error message. Returns true on error.
///
/// # Safety
/// The source and all strings supplied by the host must use fresh UTF-8 buffers from `alloc`. The host reads emitted strings synchronously.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn run(ptr: *mut u8, len: usize) -> bool {
    let src = unsafe { take(ptr, len) };
    let result = process(&src, Value(0));
    let text = match &result { Ok(s) | Err(s) => s };
    send(text);
    result.is_err()
}
