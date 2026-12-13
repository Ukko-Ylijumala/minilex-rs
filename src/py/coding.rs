// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The encoding a Python source file declares: [`coding`].

A lexer reads bytes, and Python reads text: a comment on the first or
second line (`# -*- coding: latin-1 -*-`) names the codec the file is
decoded with before one token of it is made. For UTF-8 and every codec
that keeps ASCII in place the two agree on where the tokens are. For one
that does not (UTF-7, UTF-16, and in Python 2 codecs that are no
character sets at all) the file's bytes are not the program, and
whoever reads them should know.
*/

use memchr::memmem;

use crate::scan::{BOM, line_break};

/// What the declaration is recognised by.
static CODING: &[u8] = b"coding";

/**
The name of the encoding `text` declares, as it is written there, or
`None` where it declares none and is UTF-8 by default.

This is PEP 263 as CPython reads it: the declaration is a comment on the
first line, or on the second when the first holds nothing but a comment
or white space, and it is `coding`, then `:` or `=`, then the name. The
name is not looked up, and not normalised: `utf8`, `UTF-8` and `utf_8`
are one codec to Python.

A text with a NUL in it has no lines that every CPython agrees on (up to
3.10 the rest of the NUL's line is dropped, and a later line moves up
into reach), and this reads the lines as they stand: [`lex`](crate::py::lex)
says of such a text that its bytes are not the program
([`Lexed::transcoded`](crate::Lexed::transcoded)).

```
use minilex::py::coding;

assert_eq!(coding(b"#!/usr/bin/python\n# -*- coding: utf-7 -*-\nimport os\n"), Some(&b"utf-7"[..]));
assert_eq!(coding(b"# vim: set fileencoding=latin-1 :\n"), Some(&b"latin-1"[..]));
assert_eq!(coding(b"import os\n# coding: utf-7\n"), None);
```
*/
pub fn coding(text: &[u8]) -> Option<&[u8]> {
    let text = text.strip_prefix(BOM).unwrap_or(text);
    let end = line_break(text, 0);
    let first = &text[..end];
    if let Some(name) = declared(first) {
        return Some(name);
    }
    // a second line counts only behind a first that is no code
    if !matches!(blank_end(first), None | Some(b'#')) {
        return None;
    }
    let from = match text.get(end..) {
        Some([b'\r', b'\n', ..]) => end + 2,
        Some([_, ..]) => end + 1,
        _ => return None,
    };
    declared(&text[from..line_break(text, from)])
}

/// The first byte of `line` that is no white space, if it has one.
fn blank_end(line: &[u8]) -> Option<u8> {
    line.iter().copied().find(|c| !matches!(c, b' ' | b'\t' | 0x0c))
}

/// The encoding the one line `line` declares: it has to be a comment,
/// and to hold `coding:` or `coding=` with a name behind it.
fn declared(line: &[u8]) -> Option<&[u8]> {
    if blank_end(line) != Some(b'#') {
        return None;
    }
    memmem::find_iter(line, CODING).find_map(|at| {
        let rest = &line[at + CODING.len()..];
        let [b':' | b'=', rest @ ..] = rest else { return None };
        let rest = &rest[rest.iter().take_while(|c| matches!(c, b' ' | b'\t')).count()..];
        let len = rest.iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')).count();
        (len > 0).then_some(&rest[..len])
    })
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declaration_is_a_comment_on_the_first_two_lines() {
        for (text, want) in [
            ("# coding: utf-8\n", Some("utf-8")),
            ("# -*- coding: latin-1 -*-\nx = 1\n", Some("latin-1")),
            ("#coding=utf_8", Some("utf_8")),
            ("  \t# vim: set fileencoding=iso-8859-15 :\n", Some("iso-8859-15")),
            ("#!/usr/bin/python\n# coding: cp1252\n", Some("cp1252")),
            ("\n# coding: cp1252\n", Some("cp1252")),
            ("#!/usr/bin/python\r\n# coding: cp1252\r\n", Some("cp1252")),
            ("#!/usr/bin/python\r# coding: cp1252\r", Some("cp1252")),
            ("\u{feff}# coding: utf-8\n", Some("utf-8")),
            // the first spelling on the line that has a name
            ("# coding: , coding=ascii, coding: big5\n", Some("ascii")),
            ("# encoding:\tutf-7.x\n", Some("utf-7.x")),
            // not a comment, not in reach, not a declaration
            ("coding = 'utf-7'\n", None),
            ("x = 1 # coding: utf-7\n", None),
            ("import os\n# coding: utf-7\n", None),
            ("#\n#\n# coding: utf-7\n", None),
            ("# coding utf-7\n", None),
            ("# coding : utf-7\n", None),
            ("# coding:\n", None),
            ("# decoding\n", None),
            ("", None),
            ("#", None),
            ("\n", None),
        ] {
            assert_eq!(coding(text.as_bytes()), want.map(str::as_bytes), "{text:?}");
        }
        assert_eq!(coding(b"# coding: \xff\n"), None);
    }
}
