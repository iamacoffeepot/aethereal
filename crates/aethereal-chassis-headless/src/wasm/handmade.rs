//! Modules built by hand, byte by byte, that break the boundary an executor drives them through: what a test hands an
//! executor to see it refuse them (ADR-0064, ADR-0065).

use std::iter;

/// The type of a function a hand-built module defines.
#[derive(Clone, Copy)]
pub enum Signature {
    /// `(i32) -> i32`.
    Narrow,
    /// `(i32) -> i64`.
    Wide,
}

/// A function a hand-built module defines and exports: its name, type, and the instruction its body is.
#[derive(Clone)]
pub struct Function {
    export: &'static str,
    signature: Signature,
    body: Vec<u8>,
}

impl Function {
    /// `name`, answering the 32-bit `0`.
    #[must_use]
    pub fn zero(name: &'static str) -> Self {
        Self { export: name, signature: Signature::Narrow, body: vec![0x41, 0] }
    }

    /// `name`, answering the 64-bit `value`, which is below 2^20.
    #[must_use]
    pub fn constant(name: &'static str, value: usize) -> Self {
        Self { export: name, signature: Signature::Wide, body: [vec![0x42], leb(value)].concat() }
    }
}

/// `value` in unsigned LEB128, which is its signed LEB128 too while its last group's top bit is clear.
#[must_use]
pub fn leb(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value == 0 && low & 0x40 == 0 {
            bytes.push(low);
            return bytes;
        }
        bytes.push(low | 0x80);
    }
}

/// A section of id `id` holding `contents`.
#[must_use]
pub fn wasm_section(id: u8, contents: &[u8]) -> Vec<u8> {
    [vec![id], leb(contents.len()), contents.to_vec()].concat()
}

/// `items` as a vector: its length, then each.
fn vector(items: &[Vec<u8>]) -> Vec<u8> {
    [leb(items.len()), items.concat()].concat()
}

/// A module of one page of memory, exported, and `functions`, beside the custom section `custom`, its name and its
/// contents, when one is handed.
pub fn module(functions: &[Function], custom: Option<(&str, &[u8])>) -> Vec<u8> {
    let types = vector(&[vec![0x60, 1, 0x7f, 1, 0x7f], vec![0x60, 1, 0x7f, 1, 0x7e]]);
    let indices: Vec<Vec<u8>> = functions
        .iter()
        .map(|function| match function.signature {
            Signature::Narrow => vec![0],
            Signature::Wide => vec![1],
        })
        .collect();
    let name = |name: &str| [leb(name.len()), name.as_bytes().to_vec()].concat();
    let exports: Vec<Vec<u8>> = iter::once([name("memory"), vec![2, 0]].concat())
        .chain(functions.iter().enumerate().map(|(at, function)| [name(function.export), vec![0], leb(at)].concat()))
        .collect();
    let bodies: Vec<Vec<u8>> = functions
        .iter()
        .map(|function| {
            let code = [vec![0], function.body.clone(), vec![0x0b]].concat();
            [leb(code.len()), code].concat()
        })
        .collect();
    let sections = [
        wasm_section(1, &types),
        wasm_section(3, &vector(&indices)),
        wasm_section(5, &[1, 0, 1]),
        wasm_section(7, &vector(&exports)),
        wasm_section(10, &vector(&bodies)),
    ];
    let declared = custom.map_or_else(Vec::new, declaring);

    [b"\0asm\x01\0\0\0".to_vec(), sections.concat(), declared].concat()
}

/// A module that imports one function, `env::f`, and has nothing else, beside the custom section `custom`, its name
/// and its contents: what no module an executor runs may be, whatever it declares.
#[must_use]
pub fn importing(custom: (&str, &[u8])) -> Vec<u8> {
    let types = wasm_section(1, &[1, 0x60, 0, 0]);
    let imports = wasm_section(2, &[1, 3, b'e', b'n', b'v', 1, b'f', 0, 0]);

    [b"\0asm\x01\0\0\0".to_vec(), types, imports, declaring(custom)].concat()
}

/// The custom section named `name`, holding `contents`.
fn declaring((name, contents): (&str, &[u8])) -> Vec<u8> {
    wasm_section(0, &[leb(name.len()), name.as_bytes().to_vec(), contents.to_vec()].concat())
}
