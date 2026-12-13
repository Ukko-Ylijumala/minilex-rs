// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
What the lexers share below the level of a language: finding things in
bytes, and the few shapes several languages spell alike (a name, a run of
white space, a block comment).

Everything here reads bytes, never characters. Every delimiter of the
languages lexed is ASCII, so in UTF-8 text a range found here starts and
ends between characters, and in bytes that are no text at all it is
those bytes'.
*/

use memchr::memmem;
use memchr::{memchr, memchr2};

use crate::token::Kind;

pub(crate) static BLOCK_OPEN: &[u8] = b"/*";
pub(crate) static BLOCK_CLOSE: &[u8] = b"*/";
pub(crate) static LINE_COMMENT: &[u8] = b"//";
/// The byte order mark in UTF-8: a decoder's to take off the front of a
/// file, and no part of what the file says.
pub(crate) static BOM: &[u8] = b"\xef\xbb\xbf";

/// The byte order marks of UTF-16, little and big end first: what follows
/// one is decoded as UTF-16 whatever else is declared.
static BOM_UTF16: [&[u8]; 2] = [b"\xff\xfe", b"\xfe\xff"];

/// [`is_ident_char`] of every byte: a name is read through it a byte at a
/// time, and a lookup is cheaper there than the comparisons.
static IS_IDENT: [bool; 256] = {
    let mut table = [false; 256];
    let mut c = 0;
    while c < 256 {
        table[c] = is_ident_char(c as u8);
        c += 1;
    }
    table
};

/// The table of the bytes in `set`, made at compile time: a lookup in
/// place of a search, where a set is asked about every byte.
pub(crate) const fn byte_set(set: &[u8]) -> [bool; 256] {
    let mut table = [false; 256];
    let mut k = 0;
    while k < set.len() {
        table[set[k] as usize] = true;
        k += 1;
    }
    table
}

/// Whether `b` opens with a byte order mark of UTF-16.
pub(crate) fn has_utf16_bom(b: &[u8]) -> bool {
    BOM_UTF16.iter().any(|bom| b.starts_with(bom))
}

/// Where the first `needle` at or after `from` starts.
pub(crate) fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    memmem::find(b.get(from..)?, needle).map(|at| from + at)
}

/// Where the first `byte` at or after `from` is.
pub(crate) fn find_byte(b: &[u8], from: usize, byte: u8) -> Option<usize> {
    memchr(byte, b.get(from..)?).map(|at| from + at)
}

/// Where the line `from` is in ends for a reader that takes `\n` alone:
/// at that byte, or at the text's end.
pub(crate) fn newline(b: &[u8], from: usize) -> usize {
    find_byte(b, from, b'\n').unwrap_or(b.len())
}

/// Where the line `from` is in ends for a reader that takes `\n` or `\r`:
/// at that byte, or at the text's end.
pub(crate) fn line_break(b: &[u8], from: usize) -> usize {
    b.get(from..).and_then(|rest| memchr2(b'\n', b'\r', rest)).map_or(b.len(), |at| from + at)
}

/// Past the white space from `from` on.
pub(crate) fn space_end(b: &[u8], from: usize) -> usize {
    let rest = b.get(from..).unwrap_or_default();
    from + rest.iter().take_while(|c| c.is_ascii_whitespace()).count()
}

/// The run of white space at `from` (which is white space): what kind it
/// is, by whether a line breaks in it, and where it ends.
pub(crate) fn whitespace(b: &[u8], from: usize) -> (Kind, usize) {
    let end = space_end(b, from);
    let breaks = b[from..end].iter().any(|&c| c == b'\n' || c == b'\r');
    (if breaks { Kind::Newline } else { Kind::Whitespace }, end)
}

/// Just past the `*/` of the block comment opened at `at`; `None` when it
/// never closes.
pub(crate) fn block_comment_end(b: &[u8], at: usize) -> Option<usize> {
    find(b, at + BLOCK_OPEN.len(), BLOCK_CLOSE).map(|close| close + BLOCK_CLOSE.len())
}

/// A byte a name starts with: a letter, `_`, or any byte of a character
/// past ASCII.
pub(crate) const fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

/// A byte of a name.
pub(crate) const fn is_ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

/// Where the run of name bytes from `from` on ends.
pub(crate) fn ident_end(b: &[u8], from: usize) -> usize {
    let rest = b.get(from..).unwrap_or_default();
    from + rest.iter().take_while(|&&c| IS_IDENT[c as usize]).count()
}

/// Whether `b` starts with `prefix`, letters in either case.
pub(crate) fn starts_with_ignore_case(b: &[u8], prefix: &[u8]) -> bool {
    b.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}
