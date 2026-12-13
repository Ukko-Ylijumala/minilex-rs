// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
What a CSS token holds: [`unescape`] reads the escapes of a name or a
string, and [`value`] is the short way from a token to what it says.

CSS lets every name be spelled with escapes, the names of at-rules,
properties and functions included: `@\69mport` imports, and
`\75 rl(...)` is an address. A reader that looks for a name has to look
at what it spells.
*/

use std::borrow::Cow;

use memchr::{memchr, memchr2};

use crate::css::lexer::{
    ESCAPE_DIGITS, escape_end, is_newline, is_space, one_space_end, spoils_url, string_end, valid_escape,
};
use crate::scan::space_end;
use crate::token::Kind;

/// The replacement character in UTF-8: what a NUL is read as, and an
/// escape that names no character.
static REPLACEMENT: &[u8] = b"\xef\xbf\xbd";

/**
What the token `raw` of kind `kind` says, escapes read:

- a string: what stands between its quotes;
- a name: what it spells, with the `@` or `#` it was written with;
- an unquoted `url(...)`: its address, or `None` for one the syntax
  refuses (a quote, a `(` or a control character in it, white space
  inside it), which a browser drops with its declaration.

`None` for every other kind.

```
use minilex::Kind;
use minilex::css::{lex, value};

let src = br"@\69mport u\72l( //x/\61.css );";
let said: Vec<_> = lex(src).tokens.iter().filter_map(|t| value(t.kind, t.of(src))).collect();
assert_eq!(said, [&b"@import"[..], &b"//x/a.css"[..]]);
assert_eq!(value(Kind::SingleQuoted, br"'\27 a\'b'").as_deref(), Some(&b"'a'b"[..]));
```
*/
pub fn value(kind: Kind, raw: &[u8]) -> Option<Cow<'_, [u8]>> {
    match kind {
        Kind::SingleQuoted | Kind::DoubleQuoted if !raw.is_empty() => {
            let (end, closed) = string_end(raw, 0);
            let mut held = &raw[1..(end - usize::from(closed)).max(1)];
            /* a backslash the text ends behind does nothing in a string;
               only in a name or an address is it the replacement
               character `unescape` makes of it */
            let backslashes = held.iter().rev().take_while(|&&c| c == b'\\').count();
            if !closed && backslashes % 2 == 1 {
                held = &held[..held.len() - 1];
            }
            Some(unescape(held))
        }
        Kind::Url => url_address(raw).map(unescape),
        Kind::Ident => Some(unescape(raw)),
        _ => None,
    }
}

/**
`text` with its escapes read: a name as the browser compares it, or what
stands between a string's quotes.

`\` and one to six hex digits is that character in UTF-8, with the one
white space character after the digits gone; a number that is no
character (zero, a surrogate, past U+10FFFF) is the replacement
character, and so is a NUL. `\` and anything else is that byte, less a
line break, which a string continues over. A text without a backslash is
handed back as it is.

```
use minilex::css::unescape;

assert_eq!(&*unescape(br"\65 xpres\73ion"), b"expression");
assert_eq!(&*unescape(br"@\69mport"), b"@import");
assert_eq!(&*unescape(b"a\\\"b\\\nc"), b"a\"bc");
```
*/
pub fn unescape(text: &[u8]) -> Cow<'_, [u8]> {
    if memchr2(b'\\', 0, text).is_none() {
        return Cow::Borrowed(text);
    }
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while let Some(&c) = text.get(at) {
        at += 1;
        match c {
            0 => out.extend_from_slice(REPLACEMENT),
            b'\\' => at = escaped(text, at, &mut out),
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// What the escape whose backslash stands before `at` spells, pushed;
/// where the text goes on.
fn escaped(text: &[u8], at: usize, out: &mut Vec<u8>) -> usize {
    let digits = text[at..].iter().take(ESCAPE_DIGITS).take_while(|c| c.is_ascii_hexdigit()).count();
    if digits > 0 {
        let code = text[at..at + digits].iter().fold(0u32, |n, &d| n * 16 + (d as char).to_digit(16).unwrap_or(0));
        match char::from_u32(code).filter(|&c| c != '\0') {
            Some(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            None => out.extend_from_slice(REPLACEMENT),
        }
        return one_space_end(text, at + digits);
    }
    match text.get(at) {
        // the end of the text behind a backslash
        None => {
            out.extend_from_slice(REPLACEMENT);
            at
        }
        // a string going on over a line break
        Some(&c) if is_newline(c) => one_space_end(text, at),
        Some(&c) => {
            out.push(c);
            at + 1
        }
    }
}

/// The address of the unquoted `url(...)` token `raw`, escapes unread:
/// between the white space inside its parentheses. `None` for one the
/// syntax refuses.
fn url_address(raw: &[u8]) -> Option<&[u8]> {
    // a name that spells `url` holds no `(`, escaped or not
    let start = space_end(raw, memchr(b'(', raw)? + 1);
    let mut end = start;
    loop {
        match raw.get(end) {
            None | Some(b')') => return Some(&raw[start..end]),
            Some(b'\\') if valid_escape(raw, end) => end = escape_end(raw, end),
            // white space may only stand before the `)`
            Some(&c) if is_space(c) => {
                let after = space_end(raw, end);
                return matches!(raw.get(after), None | Some(b')')).then_some(&raw[start..end]);
            }
            Some(&c) if spoils_url(c) || c == b'\\' => return None,
            Some(_) => end += 1,
        }
    }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_are_read() {
        assert_eq!(&*unescape(b"plain"), b"plain");
        assert!(matches!(unescape(b"plain"), Cow::Borrowed(_)));
        assert_eq!(&*unescape(b"\\75 \\72\tl"), b"url");
        assert_eq!(&*unescape(b"\\000075rl"), b"url");
        assert_eq!(&*unescape(b"\\0000750"), b"u0");
        assert_eq!(&*unescape(b"\\e9"), "\u{e9}".as_bytes());
        assert_eq!(&*unescape(b"\\1F600 x"), "\u{1f600}x".as_bytes());
        assert_eq!(&*unescape(b"a\\\r\nb\\\nc"), b"abc");
        assert_eq!(&*unescape(b"a\\41\r\nb"), b"aAb");
        assert_eq!(&*unescape(b"\\(\\'\\g"), b"('g");
        for none in [&b"\\0"[..], b"\\d800", b"\\110000", b"\0", b"\\"] {
            assert_eq!(&*unescape(none), REPLACEMENT, "{none:?}");
        }
        assert_eq!(&*unescape(b"\\\xc3\xa9"), "\u{e9}".as_bytes());
    }

    #[test]
    fn a_token_says_what_it_holds() {
        let said = |kind, raw: &'static [u8]| value(kind, raw).map(Cow::into_owned);
        let some = |text: &[u8]| Some(text.to_vec());
        assert_eq!(said(Kind::DoubleQuoted, b"\"a\\\"b\""), some(b"a\"b"));
        assert_eq!(said(Kind::SingleQuoted, b"'a\\\nb'"), some(b"ab"));
        assert_eq!(said(Kind::SingleQuoted, b"''"), some(b""));
        // a string that never closed: all there is of it
        assert_eq!(said(Kind::SingleQuoted, b"'ab"), some(b"ab"));
        assert_eq!(said(Kind::SingleQuoted, b"'ab\\'"), some(b"ab'"));
        assert_eq!(said(Kind::SingleQuoted, b"'"), some(b""));
        // nor does the backslash it ends in add anything, unless it is escaped itself
        assert_eq!(said(Kind::SingleQuoted, b"'a\\"), some(b"a"));
        assert_eq!(said(Kind::DoubleQuoted, b"\"\\"), some(b""));
        assert_eq!(said(Kind::SingleQuoted, b"'a\\\\"), some(b"a\\"));
        assert_eq!(said(Kind::SingleQuoted, b"'a\\\\\\"), some(b"a\\"));
        assert_eq!(said(Kind::Ident, b"a\\"), some("a\u{fffd}".as_bytes()));
        assert_eq!(said(Kind::SingleQuoted, b""), None);
        assert_eq!(said(Kind::Ident, b"e\\78pression"), some(b"expression"));
        assert_eq!(said(Kind::Ident, b"#\\66 ff"), some(b"#fff"));
        assert_eq!(said(Kind::Url, b"url(a.png)"), some(b"a.png"));
        assert_eq!(said(Kind::Url, b"URL(\n a\\29 b\t)"), some(b"a)b"));
        assert_eq!(said(Kind::Url, b"\\75 rl(java\\73 cript:x)"), some(b"javascript:x"));
        assert_eq!(said(Kind::Url, b"url()"), some(b""));
        assert_eq!(said(Kind::Url, b"url(a\0b)"), some("a\u{fffd}b".as_bytes()));
        assert_eq!(said(Kind::Url, b"url(a"), some(b"a"));
        assert_eq!(said(Kind::Url, b"url(a "), some(b"a"));
        for refused in [&b"url(a b)"[..], b"url(a'b)", b"url(a(b)", b"url(a\x01)", b"url(a\\\nb)", b"url"] {
            assert_eq!(said(Kind::Url, refused), None, "{refused:?}");
        }
        assert_eq!(said(Kind::Number, b"1px"), None);
        assert_eq!(said(Kind::Punct, b"{"), None);
    }
}
