// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The CSS lexer: [`lex`]. What it reads and why is in the
[module's](crate::css) docs; the notes here are for whoever changes it.

This is the tokenizer of CSS Syntax Level 3, section 4.3, read off the
bytes instead of the code points: every decision the algorithm makes is
made on an ASCII byte, and a byte past ASCII is a name's whatever
character it is part of. The lexer carries no state from one token to
the next, and reads ahead three bytes at most to say what starts.

What the syntax preprocesses away is read in place here, so that offsets
stay the file's: `\r`, `\f` and `\r\n` are each a line break, and a NUL
is the replacement character it would become, which a name may hold.
*/

use std::str::{self, FromStr};

use strum::EnumString;

use crate::css::value::unescape;
use crate::scan::{BLOCK_OPEN, BOM, block_comment_end, space_end};
use crate::token::{Kind, Lexed};

/* ===== consts and statics ===== */

/// What hid a style sheet from a browser that knew none: a token of its
/// own to the syntax, and nothing to a style sheet's top level.
static CDO: &[u8] = b"<!--";
/// The end of that.
static CDC: &[u8] = b"-->";
/// The name of the one function whose argument is no CSS when it is
/// unquoted.
static URL: &[u8] = b"url";

/// The byte order marks of UTF-16, little and big end first: a browser
/// decodes what follows one as UTF-16 whatever else is declared.
static BOM_UTF16: [&[u8]; 2] = [b"\xff\xfe", b"\xfe\xff"];

/// What declares a sheet's encoding, byte for byte and at its very
/// start: no other spelling of it declares anything.
static CHARSET: &[u8] = b"@charset \"";
/// What ends that declaration.
static CHARSET_END: &[u8] = b"\";";
/// How far the end of the declaration is looked for.
const CHARSET_MAX: usize = 1024;

/// How many hex digits an escape reads at most.
pub(crate) const ESCAPE_DIGITS: usize = 6;

/// The token vector's opening reservation, as bytes of source per token.
const BYTES_PER_TOKEN: usize = 4;

/* ===== types ===== */

/**
The encodings of the Encoding Standard in which a byte of ASCII is not
always the character it is in ASCII, by the labels a sheet may name
them with. In the double-byte ones the second byte of a character runs
through `\`, the quotes' neighbours and the braces; ISO-2022-JP spells
whole characters in ASCII bytes; and the last group decodes to nothing
but replacement characters.
*/
#[derive(Debug, Clone, Copy, EnumString)]
#[strum(ascii_case_insensitive)]
enum Moving {
    #[strum(
        serialize = "gbk", serialize = "gb2312", serialize = "chinese", serialize = "csgb2312",
        serialize = "csiso58gb231280", serialize = "gb_2312", serialize = "gb_2312-80",
        serialize = "iso-ir-58", serialize = "x-gbk"
    )]
    Gbk,
    #[strum(serialize = "gb18030")]
    Gb18030,
    #[strum(
        serialize = "big5", serialize = "big5-hkscs", serialize = "cn-big5", serialize = "csbig5",
        serialize = "x-x-big5"
    )]
    Big5,
    #[strum(
        serialize = "shift_jis", serialize = "shift-jis", serialize = "sjis", serialize = "csshiftjis",
        serialize = "ms932", serialize = "ms_kanji", serialize = "windows-31j", serialize = "x-sjis"
    )]
    ShiftJis,
    #[strum(serialize = "iso-2022-jp", serialize = "csiso2022jp")]
    Iso2022Jp,
    #[strum(
        serialize = "replacement", serialize = "csiso2022kr", serialize = "hz-gb-2312",
        serialize = "iso-2022-cn", serialize = "iso-2022-cn-ext", serialize = "iso-2022-kr"
    )]
    Replacement,
}

/* ===== the lexer ===== */

/**
The tokens of `text`, a `&str` or the bytes of a file, read as a style
sheet. Never fails and never panics, whatever the input.

```
use minilex::Kind;
use minilex::css::lex;

// what stands in an unquoted address is no comment
let src = "@import url(/*x*/a.css); a{color:#f00;width:1.5em}";
let lexed = lex(src);
let kinds: Vec<(Kind, &str)> = lexed.tokens.iter().take(4).map(|t| (t.kind, t.text(src))).collect();
assert_eq!(kinds, [
    (Kind::Ident, "@import"),
    (Kind::Whitespace, " "),
    (Kind::Url, "url(/*x*/a.css)"),
    (Kind::Punct, ";"),
]);
assert!(lexed.comment_spans().is_empty());
```
*/
pub fn lex(text: impl AsRef<[u8]>) -> Lexed {
    let b = text.as_ref();
    if Lexed::too_long(b.len()) {
        return Lexed::unaddressable();
    }
    let mut out = Lexed { tagless: true, transcoded: is_utf16(b) || declares_moving(b), ..Lexed::default() };
    out.reserve(b.len() / BYTES_PER_TOKEN);
    let mut at = 0;
    if b.starts_with(BOM) {
        at = BOM.len();
        out.push(Kind::Whitespace, 0, at);
    }
    while at < b.len() {
        at = token(b, at, &mut out);
    }
    out
}

/**
Whether `b` is UTF-16 to a browser: by its byte order mark, which wins
over every header and `@charset`, or without one by its first character,
which in a style sheet is ASCII and so one NUL and one byte that is
none. Its bytes are lexed all the same, and every second one is part of
a name; a sheet can be written whose first character opens a comment
here (the two bytes of U+2A2F are a slash and a star) that nothing in
the text the browser reads closes.
*/
fn is_utf16(b: &[u8]) -> bool {
    BOM_UTF16.iter().any(|bom| b.starts_with(bom)) || matches!(b, [0, c, ..] | [c, 0, ..] if *c != 0)
}

/**
Whether `b` declares an encoding that does not keep ASCII in place
([`Moving`]): `@charset "label";` as the first bytes of the sheet,
which is the one way a sheet names its own. A header may name another
and wins where there is one, so this is what the sheet says, not what
the browser does; a label of UTF-16 here is read as UTF-8 by the
syntax, and is none of them.
*/
fn declares_moving(b: &[u8]) -> bool {
    let Some(rest) = b.strip_prefix(CHARSET) else { return false };
    let rest = &rest[..rest.len().min(CHARSET_MAX)];
    let Some(len) = rest.windows(CHARSET_END.len()).position(|w| w == CHARSET_END) else { return false };
    let label = rest[..len].trim_ascii();
    str::from_utf8(label).is_ok_and(|label| Moving::from_str(label).is_ok())
}

/// The one token at `i`, pushed; where the next one starts.
fn token(b: &[u8], i: usize, out: &mut Lexed) -> usize {
    let c = b[i];
    let rest = &b[i..];
    let (kind, end) = match c {
        _ if is_space(c) => whitespace(b, i),
        b'/' if rest.starts_with(BLOCK_OPEN) => {
            let end = block_comment_end(b, i).unwrap_or_else(|| {
                out.unterminated = true;
                b.len()
            });
            (Kind::BlockComment, end)
        }
        b'"' | b'\'' => {
            let (end, closed) = string_end(b, i);
            out.unterminated |= !closed;
            (if c == b'\'' { Kind::SingleQuoted } else { Kind::DoubleQuoted }, end)
        }
        // a hash: an id or a colour, with whatever a name may hold
        b'#' if b.get(i + 1).is_some_and(|&n| is_name(n)) || valid_escape(b, i + 1) => {
            (Kind::Ident, name_end(b, i + 1))
        }
        b'+' | b'.' if starts_number(b, i) => (Kind::Number, numeric_end(b, i)),
        b'-' if starts_number(b, i) => (Kind::Number, numeric_end(b, i)),
        b'-' if rest.starts_with(CDC) => (Kind::Punct, i + CDC.len()),
        b'-' if starts_ident(b, i) => ident_like(b, i, out),
        b'<' if rest.starts_with(CDO) => (Kind::Punct, i + CDO.len()),
        b'@' if starts_ident(b, i + 1) => (Kind::Ident, name_end(b, i + 1)),
        b'\\' if valid_escape(b, i) => ident_like(b, i, out),
        _ if c.is_ascii_digit() => (Kind::Number, numeric_end(b, i)),
        _ if is_name_start(c) => ident_like(b, i, out),
        // a backslash before a line break, and what no style sheet is written with
        b'\\' | 0x01..=0x1f | 0x7f => {
            out.unknown += 1;
            (Kind::Unknown, i + 1)
        }
        // every other byte is a delimiter of its own
        _ => (Kind::Punct, i + 1),
    };
    out.push(kind, i, end);
    end
}

/// The name at `i`, or the whole `url(...)` it opens when the address
/// is not quoted.
fn ident_like(b: &[u8], i: usize, out: &mut Lexed) -> (Kind, usize) {
    let end = name_end(b, i);
    if b.get(end) != Some(&b'(') || !unescape(&b[i..end]).eq_ignore_ascii_case(URL) {
        return (Kind::Ident, end);
    }
    let address = space_end(b, end + 1);
    // a quoted address: a function like any other, and a string in it
    if matches!(b.get(address), Some(b'"' | b'\'')) {
        return (Kind::Ident, end);
    }
    (Kind::Url, url_end(b, address, out))
}

/* ===== white space ===== */

/// White space, as the syntax has it: a space, a tab and the three line
/// breaks, which is ASCII's white space to the byte.
pub(crate) const fn is_space(c: u8) -> bool {
    c.is_ascii_whitespace()
}

/// A byte that breaks a line: `\n`, `\r`, and the form feed.
pub(crate) const fn is_newline(c: u8) -> bool {
    matches!(c, b'\n' | b'\r' | 0x0c)
}

/// The run of white space at `i`: its kind, by whether a line breaks in
/// it, and where it ends.
fn whitespace(b: &[u8], i: usize) -> (Kind, usize) {
    let end = space_end(b, i);
    let breaks = b[i..end].iter().any(|&c| is_newline(c));
    (if breaks { Kind::Newline } else { Kind::Whitespace }, end)
}

/// Just past the one white space character at `i`, where there is one:
/// `\r\n` is one.
pub(crate) fn one_space_end(b: &[u8], i: usize) -> usize {
    match b.get(i) {
        Some(b'\r') if b.get(i + 1) == Some(&b'\n') => i + 2,
        Some(&c) if is_space(c) => i + 1,
        _ => i,
    }
}

/* ===== names and escapes ===== */

/// A byte a name starts with: a letter, `_`, any byte of a character
/// past ASCII, and the NUL that is read as one.
const fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 || c == 0
}

/// A byte of a name.
const fn is_name(c: u8) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == b'-'
}

/// Whether a backslash at `i` starts an escape: anything but a line
/// break may follow it, the end of the text included.
pub(crate) fn valid_escape(b: &[u8], i: usize) -> bool {
    b.get(i) == Some(&b'\\') && !b.get(i + 1).is_some_and(|&c| is_newline(c))
}

/**
Just past the escape whose backslash is at `i`: one to six hex digits
and one white space character after them, or the one byte that follows.
A character of several bytes is escaped by its first here, and the rest
of it is what stands after an escape; everywhere an escape is read, a
byte past ASCII is taken as it comes anyway.
*/
pub(crate) fn escape_end(b: &[u8], i: usize) -> usize {
    let digits = b[(i + 1).min(b.len())..].iter().take(ESCAPE_DIGITS).take_while(|c| c.is_ascii_hexdigit()).count();
    match digits {
        0 => (i + 2).min(b.len()),
        _ => one_space_end(b, i + 1 + digits),
    }
}

/// Where the name that runs from `from` on ends: its bytes and its
/// escapes.
fn name_end(b: &[u8], from: usize) -> usize {
    let mut end = from;
    loop {
        match b.get(end) {
            Some(&c) if is_name(c) => end += 1,
            Some(b'\\') if valid_escape(b, end) => end = escape_end(b, end),
            _ => return end,
        }
    }
}

/// Whether a name starts at `i`: with a name's first byte, an escape, or
/// a `-` before one of those or before another `-`.
fn starts_ident(b: &[u8], i: usize) -> bool {
    match b.get(i) {
        Some(b'-') => b.get(i + 1).is_some_and(|&c| is_name_start(c) || c == b'-') || valid_escape(b, i + 1),
        Some(b'\\') => valid_escape(b, i),
        Some(&c) => is_name_start(c),
        None => false,
    }
}

/* ===== numbers ===== */

/// Whether a number starts at `i`: a digit, or one behind a sign, a `.`
/// or both.
fn starts_number(b: &[u8], i: usize) -> bool {
    let digit = |k: usize| b.get(i + k).is_some_and(u8::is_ascii_digit);
    match b.get(i) {
        Some(b'+' | b'-') => digit(1) || (b.get(i + 1) == Some(&b'.') && digit(2)),
        Some(b'.') => digit(1),
        _ => digit(0),
    }
}

/// Past the digits from `from` on.
fn digits_end(b: &[u8], from: usize) -> usize {
    from + b[from.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count()
}

/// Where the number at `i` ends with what belongs to it: its unit, which
/// is a name, or its `%`.
fn numeric_end(b: &[u8], i: usize) -> usize {
    let digit = |k: usize| b.get(k).is_some_and(u8::is_ascii_digit);
    let mut end = digits_end(b, i + usize::from(matches!(b[i], b'+' | b'-')));
    if b.get(end) == Some(&b'.') && digit(end + 1) {
        end = digits_end(b, end + 1);
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let signed = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        if digit(end + 1 + signed) {
            end = digits_end(b, end + 1 + signed);
        }
    }
    match b.get(end) {
        _ if starts_ident(b, end) => name_end(b, end),
        Some(b'%') => end + 1,
        _ => end,
    }
}

/* ===== strings and addresses ===== */

/**
Where the string that opens at `i` ends, and whether its quote closed
it. A line break ends it unclosed and is not part of it, as the syntax
has it: what follows is read as the style sheet goes on. A backslash
takes the line break after it, and a hex escape the one white space
character after its digits, which may be a line break too.
*/
pub(crate) fn string_end(b: &[u8], i: usize) -> (usize, bool) {
    let quote = b[i];
    let mut end = i + 1;
    loop {
        match b.get(end) {
            None => return (end, false),
            Some(&c) if c == quote => return (end + 1, true),
            Some(&c) if is_newline(c) => return (end, false),
            Some(b'\\') => {
                end = match b.get(end + 1) {
                    Some(&c) if is_newline(c) => one_space_end(b, end + 1),
                    _ => escape_end(b, end),
                }
            }
            Some(_) => end += 1,
        }
    }
}

/// A byte an unquoted address may not hold: a quote, a `(`, or a control
/// character. A NUL is none of them: it is read as the replacement
/// character.
pub(crate) const fn spoils_url(c: u8) -> bool {
    matches!(c, b'"' | b'\'' | b'(' | 0x01..=0x08 | 0x0b | 0x0e..=0x1f | 0x7f)
}

/**
Where the `url(` whose address starts at `from` ends: at the first `)`
that no backslash stands before, or with the text, which sets
`unterminated`. An address the syntax refuses (a quote or a `(` in it,
white space inside it) ends there as well, and that is where a browser
reads on from.

One shape is ended differently by the engines, and sets `split`: white
space inside an address that was good so far, and a backslash right
behind it. The syntax has that backslash escape what follows, a `)`
too, and so has Blink; Servo's parser, which Firefox reads CSS with,
takes it for a plain byte, so that a `)` behind it closes the address
and a second backslash escapes what the syntax would not.
*/
fn url_end(b: &[u8], from: usize, out: &mut Lexed) -> usize {
    let mut end = from;
    // the syntax has refused the address: only its end is looked for
    let mut refused = false;
    loop {
        match b.get(end) {
            None => {
                out.unterminated = true;
                return end;
            }
            Some(b')') => return end + 1,
            Some(&c) if !refused && is_space(c) => {
                end = space_end(b, end);
                refused = true;
                out.split |= b.get(end) == Some(&b'\\') && matches!(b.get(end + 1), Some(b')' | b'\\'));
            }
            Some(b'\\') if valid_escape(b, end) => end = escape_end(b, end),
            Some(&c) => {
                refused |= spoils_url(c) || c == b'\\';
                end += 1;
            }
        }
    }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// Every token but white space, with its text.
    fn code(text: &str) -> Vec<(Kind, &str)> {
        lex(text).tokens.iter().filter(|t| !t.kind.is_space()).map(|t| (t.kind, t.text(text))).collect()
    }

    /// The tokens of one kind, as text.
    fn of_kind(text: &str, kind: Kind) -> Vec<&str> {
        code(text).into_iter().filter(|(k, _)| *k == kind).map(|(_, s)| s).collect()
    }

    /// Every input is partitioned exactly: in order, without a gap, to
    /// the end, and never inside a character.
    fn check_partition(text: &str) -> Lexed {
        let v = lex(text);
        let mut at = 0usize;
        for t in &v.tokens {
            assert_eq!(t.start as usize, at, "gap or overlap before {t:?} in {text:?}");
            assert!(t.end > t.start, "empty token {t:?}");
            assert!(
                text.is_char_boundary(t.start as usize) && text.is_char_boundary(t.end as usize),
                "{t:?} splits a char in {text:?}"
            );
            at = t.end as usize;
        }
        assert_eq!(at, text.len(), "tokens stop short of the end of {text:?}");
        assert!(v.tagless);
        v
    }

    #[test]
    fn a_rule_lexes_as_expected() {
        use Kind as K;
        let src = "a.b > #c:hover{margin:-1.5em 0 10% auto!important}\n";
        assert_eq!(
            code(src),
            [
                (K::Ident, "a"), (K::Punct, "."), (K::Ident, "b"), (K::Punct, ">"), (K::Ident, "#c"),
                (K::Punct, ":"), (K::Ident, "hover"), (K::Punct, "{"), (K::Ident, "margin"), (K::Punct, ":"),
                (K::Number, "-1.5em"), (K::Number, "0"), (K::Number, "10%"), (K::Ident, "auto"),
                (K::Punct, "!"), (K::Ident, "important"), (K::Punct, "}"),
            ]
        );
        let v = check_partition(src);
        assert_eq!((v.unknown, v.unterminated), (0, false));
        assert_eq!(v.code_regions(), [(0, src.len())]);
        assert_eq!(v.tokens.last().map(|t| t.kind), Some(K::Newline));
        let empty = lex("");
        assert!(empty.tokens.is_empty() && empty.tagless);
        // bytes that are no text
        let raw = b"a{content:'\xff\xfe';\xe9t\xe9:1}";
        let v = lex(raw);
        assert_eq!(v.tokens.last().map(|t| t.end as usize), Some(raw.len()));
        assert!(v.tokens.iter().any(|t| t.kind == K::Ident && t.of(raw) == b"\xe9t\xe9"));
    }

    /// The one comment the language has, and what looks like one in
    /// other languages and is none here.
    #[test]
    fn only_a_block_comment_is_a_comment() {
        use Kind as K;
        let src = "a{b:c}/* x */d{}// e{f:g}\n# h{}\n<!-- i{} -->";
        assert_eq!(of_kind(src, K::BlockComment), ["/* x */"]);
        assert!(of_kind(src, K::LineComment).is_empty());
        assert_eq!(of_kind(src, K::Ident), ["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        assert!(code(src).contains(&(K::Punct, "<!--")) && code(src).contains(&(K::Punct, "-->")));
        // unclosed: to the end, and said
        let v = check_partition("a{} /* b{}");
        assert!(v.unterminated);
        assert_eq!(v.comment_spans(), [(4, 10)]);
        assert_eq!(of_kind("a/**/b", K::Ident), ["a", "b"]);
        assert_eq!(code("/ * */"), [(K::Punct, "/"), (K::Punct, "*"), (K::Punct, "*"), (K::Punct, "/")]);
    }

    /// Names: with `-`, with escapes, with what stands in front of an
    /// at-rule and a hash.
    #[test]
    fn names_hold_their_escapes() {
        use Kind as K;
        for (src, want) in [
            ("--x", vec!["--x"]),
            ("-a", vec!["-a"]),
            ("-\\41", vec!["-\\41"]),
            ("a\\ b", vec!["a\\ b"]),
            ("\\65 val", vec!["\\65 val"]),
            ("\\000065val", vec!["\\000065val"]),
            ("\\0000650", vec!["\\0000650"]),
            ("e\\78\r\npression", vec!["e\\78\r\npression"]),
            ("a\\\nb", vec!["a", "b"]),
            ("@media", vec!["@media"]),
            ("@-x-y", vec!["@-x-y"]),
            ("@\\69mport", vec!["@\\69mport"]),
            ("#fff", vec!["#fff"]),
            ("#-a", vec!["#-a"]),
            ("#1a", vec!["#1a"]),
            ("a\u{e9}\u{2028}b", vec!["a\u{e9}\u{2028}b"]),
            ("a\0b", vec!["a\0b"]),
        ] {
            assert_eq!(of_kind(src, K::Ident), want, "{src:?}");
            check_partition(src);
        }
        assert_eq!(code("@ a"), [(K::Punct, "@"), (K::Ident, "a")]);
        assert_eq!(code("# a"), [(K::Punct, "#"), (K::Ident, "a")]);
        assert_eq!(code("@1"), [(K::Punct, "@"), (K::Number, "1")]);
        assert_eq!(code("- a"), [(K::Punct, "-"), (K::Ident, "a")]);
        // a backslash before a line break escapes nothing
        let v = check_partition("a\\\nb");
        assert_eq!(v.unknown, 1);
        assert_eq!(code("a\\\nb")[1], (K::Unknown, "\\"));
        // and one at the very end is a name
        assert_eq!(code("a \\"), [(K::Ident, "a"), (K::Ident, "\\")]);
        assert_eq!(check_partition("a\u{1}b").unknown, 1);
    }

    #[test]
    fn numbers_take_their_unit() {
        use Kind as K;
        for (src, want) in [
            ("1", vec!["1"]),
            ("+1.5", vec!["+1.5"]),
            ("-.5e3", vec!["-.5e3"]),
            ("1e-3px", vec!["1e-3px"]),
            ("1em", vec!["1em"]),
            ("1e", vec!["1e"]),
            ("1e+", vec!["1e"]),
            ("1.", vec!["1"]),
            ("1.5.5", vec!["1.5", ".5"]),
            ("50%", vec!["50%"]),
            ("1--x", vec!["1--x"]),
            ("1\\70x", vec!["1\\70x"]),
            ("10px/1.2", vec!["10px", "1.2"]),
            ("1+2", vec!["1", "+2"]),
            ("1 - 2", vec!["1", "2"]),
        ] {
            assert_eq!(of_kind(src, K::Number), want, "{src:?}");
            check_partition(src);
        }
        assert_eq!(code("+a"), [(K::Punct, "+"), (K::Ident, "a")]);
        assert_eq!(code(".a"), [(K::Punct, "."), (K::Ident, "a")]);
        assert_eq!(code("1.a"), [(K::Number, "1"), (K::Punct, "."), (K::Ident, "a")]);
    }

    /// A string ends at its quote or with its line, and a backslash takes
    /// a line break with it.
    #[test]
    fn a_string_ends_with_its_line() {
        use Kind as K;
        let src = "a{content:\"x\\\"y\" 'it''s'}";
        assert_eq!(of_kind(src, K::DoubleQuoted), ["\"x\\\"y\""]);
        assert_eq!(of_kind(src, K::SingleQuoted), ["'it'", "'s'"]);
        assert!(!check_partition(src).unterminated);
        // going on over a line break of every kind
        for line in ["\n", "\r", "\r\n", "\u{c}"] {
            let src = format!("'a\\{line}b' c");
            assert_eq!(of_kind(&src, K::SingleQuoted), [format!("'a\\{line}b'")], "{src:?}");
            // and cut by one that no backslash stands before
            let src = format!("'a{line}b' c");
            let v = check_partition(&src);
            assert!(v.unterminated, "{src:?}");
            assert_eq!(of_kind(&src, K::SingleQuoted), ["'a", "' c"], "{src:?}");
            assert_eq!(of_kind(&src, K::Ident), ["b"], "{src:?}");
        }
        // the white space a hex escape takes may be the line break
        let src = "'a\\41\nb' c";
        assert_eq!(of_kind(src, K::SingleQuoted), ["'a\\41\nb'"]);
        assert!(!lex(src).unterminated);
        // but only one of them
        assert!(lex("'a\\41\n\nb'").unterminated);
        // six digits at most, so the seventh is text and the break is one
        assert!(lex("'\\0000411\n'").unterminated);
        assert!(check_partition("'abc").unterminated);
        assert!(check_partition("'abc\\").unterminated);
        // no comment opens in a string, and no string in a comment
        let src = "a{b:'/*'} c{} /* ' */ d{}";
        assert_eq!(of_kind(src, K::BlockComment), ["/* ' */"]);
        assert_eq!(of_kind(src, K::Ident), ["a", "b", "c", "d"]);
    }

    /// An unquoted address is one token, and neither `/*` nor a quote's
    /// partner is looked for inside it.
    #[test]
    fn an_unquoted_address_is_one_token() {
        use Kind as K;
        for (src, want) in [
            ("url(a.png)", "url(a.png)"),
            ("url( a.png )", "url( a.png )"),
            ("URL(a)", "URL(a)"),
            ("u\\72l(a)", "u\\72l(a)"),
            ("\\75 rl(a)", "\\75 rl(a)"),
            ("url()", "url()"),
            ("url(http://x/*.png)b{}/* c */", "url(http://x/*.png)"),
            ("url(a\\)b)c", "url(a\\)b)"),
            ("url(a\\29 b)c", "url(a\\29 b)"),
            // refused by the syntax, and ended where a browser ends it
            ("url(a b)c", "url(a b)"),
            ("url(a'b)c", "url(a'b)"),
            ("url(a(b)c)", "url(a(b)"),
            ("url(a\\\nb)c", "url(a\\\nb)"),
        ] {
            assert_eq!(of_kind(src, K::Url), [want], "{src:?}");
            assert!(!check_partition(src).unterminated, "{src:?}");
        }
        let src = "url(http://x/*.png)b{}/* c */";
        assert_eq!(of_kind(src, K::BlockComment), ["/* c */"]);
        assert_eq!(lex(src).literal_spans(), [(0, 19)]);
        // quoted: a function and a string
        for src in ["url('a')", "url( \"a\" )", "url(\n'a')"] {
            assert!(of_kind(src, K::Url).is_empty(), "{src:?}");
            assert_eq!(code(src)[..2], [(K::Ident, "url"), (K::Punct, "(")], "{src:?}");
        }
        // any other function, and a name that only looks the part
        assert_eq!(code("calc(1px)")[..3], [(K::Ident, "calc"), (K::Punct, "("), (K::Number, "1px")]);
        assert_eq!(code("urls(a)")[..2], [(K::Ident, "urls"), (K::Punct, "(")]);
        assert_eq!(code("url (a)")[..2], [(K::Ident, "url"), (K::Punct, "(")]);
        // where the engines part: the syntax's reading, and the flag
        for (src, want) in [("url(a \\) b)c", "url(a \\) b)"), ("url(a\n\\\\) b)c", "url(a\n\\\\)")] {
            assert_eq!(of_kind(src, K::Url), [want], "{src:?}");
            assert!(lex(src).split, "{src:?}");
        }
        for src in ["url(a\\) b)", "url(a \\41 b)", "url(a b \\) c)", "url(a' \\) c)", "url( \\) c)", "url('a \\) b')"] {
            assert!(!lex(src).split, "{src:?}");
        }
        // a NUL refuses nothing
        assert!(lex("url(a\0 \\) b)").split);
        // never closed
        assert!(check_partition("url(a").unterminated);
        assert!(check_partition("url(a b").unterminated);
        assert!(check_partition("url(").unterminated);
    }

    /// A byte order mark is the decoder's, and only at the start.
    #[test]
    fn a_byte_order_mark_leads() {
        use Kind as K;
        assert_eq!(code("\u{feff}a{}")[0], (K::Ident, "a"));
        assert_eq!(code("a\u{feff}{}")[0], (K::Ident, "a\u{feff}"));
    }

    /// A sheet in UTF-16 is lexed as the bytes it is, and says so: its
    /// names are unreadable, and its comments need not be the browser's.
    #[test]
    fn utf16_is_not_the_text_a_browser_reads() {
        let utf16 = |text: &str, little: bool| -> Vec<u8> {
            let unit = |u: u16| if little { u.to_le_bytes() } else { u.to_be_bytes() };
            text.encode_utf16().flat_map(unit).collect()
        };
        // one comment to the lexer, a rule the browser applies inside it
        let hidden = "\u{feff}\u{2a2f}{}a{background:url(//x/y)}\u{2f2a}{}";
        let v = lex(utf16(hidden, true));
        assert!(v.transcoded && v.comment_spans() == [(2, 58)]);
        assert!(v.literal_spans().is_empty());
        for little in [true, false] {
            assert!(lex(utf16("\u{feff}@import 'a';", little)).transcoded);
            assert!(lex(utf16("@import 'a';", little)).transcoded, "no mark, and a NUL in the first character");
        }
        for src in ["a{}", "\u{feff}a{}", "", "a", "\0", "\0\0a"] {
            assert!(!lex(src).transcoded, "{src:?}");
        }
        assert!(!lex(b"\xff").transcoded && !lex(b"\xfe\xfea").transcoded);
    }

    /// A sheet that declares an encoding whose characters hold ASCII
    /// bytes says so too: a quote may be half a character there.
    #[test]
    fn a_declared_encoding_that_moves_ascii() {
        // in GBK the string is one character, and rule `b` applies
        let src = b"@charset \"gbk\";a{content:\"\x81\x5c\"} b{background:url(//x/y)} /*\"*/";
        let v = lex(src);
        assert!(v.transcoded && v.literal_spans().is_empty());
        for label in ["GBK", "gb2312", " Big5 ", "shift_jis", "SJIS", "windows-31j", "gb18030", "iso-2022-jp", "hz-gb-2312"] {
            assert!(lex(format!("@charset \"{label}\";a{{}}")).transcoded, "{label}");
        }
        for src in [
            "@charset \"utf-8\";a{}",
            "@charset \"windows-1252\";a{}",
            "@charset \"euc-kr\";a{}",
            "@charset \"utf-16le\";a{}",
            "@charset \"nothing known\";a{}",
            // not the declaration: another case, another quote, another place, no end
            "@CHARSET \"gbk\";a{}",
            "@charset 'gbk';a{}",
            "@charset  \"gbk\";a{}",
            " @charset \"gbk\";a{}",
            "@charset \"gbk\" ;a{}",
            "@charset \"gbk",
        ] {
            assert!(!lex(src).transcoded, "{src}");
        }
        let far = format!("@charset \"{}gbk\";", " ".repeat(2000));
        assert!(!lex(far).transcoded);
    }

    /// No input takes more than a pass: every scan here ends where its
    /// token does.
    #[test]
    fn hostile_input_is_linear() {
        for unit in ["url(", "'", "/*", "\\", "\\41 ", "-", "1e", "@", "#", "url( ", "a(", "\"\\\n"] {
            let src = unit.repeat(1_000_000 / unit.len());
            let t0 = Instant::now();
            let v = check_partition(&src);
            assert!(t0.elapsed() < Duration::from_secs(2), "{unit:?} took {:?}", t0.elapsed());
            assert!(!v.tokens.is_empty());
        }
    }
}
