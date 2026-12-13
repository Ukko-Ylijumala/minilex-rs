// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
What PHP's string literals hold: the value of a string token, where it
has one without running anything.

A PHP string is bytes, and so is everything here. `"\xe9"` is the one
byte 0xE9 and `"\u{e9}"` the two bytes of that character in UTF-8, as
PHP writes them; what those bytes are as text is the caller's to say.

- [`value`] is the short way: the constant value of a string token of
  any spelling, or `None` for one that interpolates.
- [`single_quoted`], [`double_quoted`], [`heredoc_body`] and [`escape`]
  are the pieces it is made of.
- [`parts`] splits a string that interpolates only plain variables into
  its texts and names, for a reader that knows what those variables
  hold. [`variable_spans`] is where the names stand, for one that only
  shows them.

The escapes are a double-quoted string's: `\n \t \r \v \e \f \\ \$ \"`,
one to three octal digits, `\x` and one or two hex digits, and
`\u{...}` with any number of them, a surrogate's half included (PHP
writes its three bytes). Anything else after a backslash keeps
its backslash, as in PHP. A heredoc differs in one escape, which
[`heredoc_as_double`] accounts for.
*/

use std::borrow::Cow;
use std::mem;
use std::str;

use memchr::{memchr, memchr2, memrchr2};

use crate::scan::{find, ident_end, is_ident_start};
use crate::token::{Kind, Span};

/* ===== consts and statics ===== */

/// What a heredoc token starts with, before its label.
static HEREDOC: &[u8] = b"<<<";
/// A quote behind a backslash: an escape in a double-quoted string, two
/// characters in a heredoc.
static ESCAPED_QUOTE: &[u8] = b"\\\"";

/* ===== types ===== */

/// One piece of an interpolating string, from [`parts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Text as PHP would print it, escapes read.
    Text(Vec<u8>),
    /// The name of a variable whose value goes here, without its `$`.
    Var(String),
}

/* ===== values ===== */

/**
The constant value of the string token `raw` of kind `kind`: a
single-quoted string or a nowdoc always has one, a double-quoted string
or a heredoc only when it interpolates nothing. `None` for those that
do, and for a token that is no string (a backtick string runs a command;
it has no value to read).

```
use minilex::Kind;
use minilex::php::{lex, strings};

let src = br#"<?php $f = "\x73ys" . 'tem';"#;
let values: Vec<_> = lex(src).tokens.iter()
    .filter_map(|t| strings::value(t.kind, t.of(src)))
    .collect();
assert_eq!(values, [&b"sys"[..], &b"tem"[..]]);
assert_eq!(strings::value(Kind::DoubleQuoted, b"\"a $b\""), None);
```
*/
pub fn value(kind: Kind, raw: &[u8]) -> Option<Cow<'_, [u8]>> {
    match kind {
        Kind::SingleQuoted => Some(single_quoted(quoted_inner(raw))),
        Kind::DoubleQuoted => double_quoted(quoted_inner(raw)),
        Kind::Nowdoc => Some(heredoc_body(raw)),
        Kind::Heredoc => match heredoc_as_double(heredoc_body(raw)) {
            Cow::Borrowed(body) => double_quoted(body),
            Cow::Owned(body) => double_quoted(&body).map(|v| Cow::Owned(v.into_owned())),
        },
        _ => None,
    }
}

/// What stands between the quotes of the quoted token `raw`: its first
/// byte is the quote, and so is its last unless the string never closed.
pub fn quoted_inner(raw: &[u8]) -> &[u8] {
    match raw {
        [quote, inner @ .., last] if last == quote => inner,
        [_, inner @ ..] => inner,
        [] => raw,
    }
}

/// The value of a single-quoted string's inside: `\'` and `\\` are its
/// only two escapes, and every other backslash is itself.
pub fn single_quoted(inner: &[u8]) -> Cow<'_, [u8]> {
    if memchr(b'\\', inner).is_none() {
        return Cow::Borrowed(inner);
    }
    let mut out = Vec::with_capacity(inner.len());
    let mut bytes = inner.iter().copied().peekable();
    while let Some(c) = bytes.next() {
        match bytes.peek() {
            Some(&e @ (b'\\' | b'\'')) if c == b'\\' => {
                out.push(e);
                bytes.next();
            }
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

/**
The value of a double-quoted string's inside, its escapes read as PHP
reads them; `None` when it interpolates, and so has no constant value: at
a `$` before a name's first byte or a `{`, and at `{$`. Any other `$` is
itself, as in a password.
*/
pub fn double_quoted(inner: &[u8]) -> Option<Cow<'_, [u8]>> {
    if !inner.iter().any(|c| matches!(c, b'\\' | b'$')) {
        return Some(Cow::Borrowed(inner));
    }
    let mut out = Vec::with_capacity(inner.len());
    let mut i = 0usize;
    while i < inner.len() {
        match inner[i] {
            b'\\' => i = escape(inner, i, &mut out),
            b'$' | b'{' if opens_interpolation(inner, i) => return None,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Some(Cow::Owned(out))
}

/// Whether PHP interpolates at `at`: `$` before a name or a `{`, or `{$`.
fn opens_interpolation(inner: &[u8], at: usize) -> bool {
    match (inner[at], inner.get(at + 1)) {
        (b'$', Some(&next)) => next == b'{' || is_ident_start(next),
        (b'{', Some(b'$')) => true,
        _ => false,
    }
}

/**
One escape sequence of a double-quoted string, `at` being its backslash:
what it stands for goes to `out`, and the index after it comes back. An
escape PHP does not know keeps its backslash.

Its own function because whoever walks a string for another reason
([`parts`]) has to step over whole escapes too: `\x73` read as a
backslash and three characters puts those into a name that was to say
`s`.
*/
pub fn escape(inner: &[u8], at: usize, out: &mut Vec<u8>) -> usize {
    let Some(&e) = inner.get(at + 1) else {
        out.push(b'\\');
        return at + 1;
    };
    let mut i = at + 2;
    match e {
        b'n' => out.push(b'\n'),
        b't' => out.push(b'\t'),
        b'r' => out.push(b'\r'),
        b'v' => out.push(0x0b),
        b'e' => out.push(0x1b),
        b'f' => out.push(0x0c),
        b'\\' | b'$' | b'"' => out.push(e),
        b'0'..=b'7' => {
            // up to three octal digits; the value is a byte, and what is past one is dropped
            let mut value = u32::from(e - b'0');
            while i < at + 4 && matches!(inner.get(i), Some(b'0'..=b'7')) {
                value = value * 8 + u32::from(inner[i] - b'0');
                i += 1;
            }
            out.push(value as u8);
        }
        b'x' | b'X' => {
            // one or two hex digits; with none, the backslash and the x are themselves
            let digits = hex_run(inner, i).min(2);
            match parse_hex(&inner[i..i + digits]) {
                Some(value) => out.push(value as u8),
                None => out.extend_from_slice(&[b'\\', e]),
            }
            i += digits;
        }
        b'u' if inner.get(i) == Some(&b'{') => {
            /* `\u{`, hex digits, `}`: PHP takes any number of digits, and
               anything else between the braces makes it no escape at all.
               The digits are counted, not the `}` searched for: looking
               for it anywhere in the rest of the literal reads to its end
               at every `\u{` of a long string of them. */
            let digits = hex_run(inner, i + 1);
            let closed = inner.get(i + 1 + digits) == Some(&b'}');
            let point = closed.then(|| parse_hex(&inner[i + 1..i + 1 + digits])).flatten();
            match point.filter(|&p| p <= u32::from(char::MAX)) {
                Some(p) => {
                    match char::from_u32(p) {
                        // PHP writes the code point as its UTF-8 bytes
                        Some(ch) => out.extend_from_slice(ch.encode_utf8(&mut [0u8; 4]).as_bytes()),
                        /* by arithmetic, so half a surrogate pair gets
                           the three bytes UTF-8 has no character for */
                        None => out.extend_from_slice(&[
                            0xe0 | (p >> 12) as u8,
                            0x80 | (p >> 6 & 0x3f) as u8,
                            0x80 | (p & 0x3f) as u8,
                        ]),
                    }
                    i += digits + 2;
                }
                None => out.extend_from_slice(b"\\u"),
            }
        }
        _ => out.extend_from_slice(&[b'\\', e]),
    }
    i
}

/// How many hex digits stand at `from`.
fn hex_run(b: &[u8], from: usize) -> usize {
    b.get(from..).unwrap_or_default().iter().take_while(|c| c.is_ascii_hexdigit()).count()
}

/// The number `digits` spell in hex; `None` for none, or for more than a
/// `u32` holds.
fn parse_hex(digits: &[u8]) -> Option<u32> {
    u32::from_str_radix(str::from_utf8(digits).ok()?, 16).ok()
}

/* ===== heredocs ===== */

/**
The body of the heredoc or nowdoc token `raw`: what follows its header
line, up to the line that holds the closing label.

PHP 7.3's flexible form indents the closing label, and that indentation
is removed from every line of the body: an indented nowdoc that spells
`system` holds the name `system`, not two spaces and a name. Only as
much is taken as each line has, and only spaces and tabs.

A token that never closed (the lexer ran it to the end of the text) has
no closing line: its last line is body, and nothing is removed.
*/
pub fn heredoc_body(raw: &[u8]) -> Cow<'_, [u8]> {
    let empty = Cow::Borrowed(&raw[..0]);
    let (Some((head_end, head_break)), Some((last, last_break))) = (first_break(raw), last_break(raw)) else {
        return empty;
    };
    let body_start = head_end + head_break;
    if last < body_start {
        return empty;
    }
    /* The last line is the closing label only when it is the label and
       nothing else: the lexer ends a closed token right after it. Read
       as the closer, the last line of a token that never closed would be
       dropped, and its leading spaces taken from every line above it. */
    let header = raw.get(HEREDOC.len()..head_end).unwrap_or_default();
    let label = trim(trim(header, b" \t"), b"'\"");
    let last_line = &raw[last + last_break..];
    let indent = last_line.iter().take_while(|c| matches!(c, b' ' | b'\t')).count();
    if &last_line[indent..] != label {
        // a line end the text stops on is not body
        let end = if last_line.is_empty() { last } else { raw.len() };
        return Cow::Borrowed(&raw[body_start..end.max(body_start)]);
    }
    // the line end before the closing line is not body, whichever it is
    let body = &raw[body_start..last];
    if indent == 0 {
        return Cow::Borrowed(body);
    }
    let mut out = Vec::with_capacity(body.len());
    let mut rest = body;
    loop {
        let (line_end, line_break) = first_break(rest).unwrap_or((rest.len(), 0));
        let lead = rest[..line_end].iter().take(indent).take_while(|c| matches!(c, b' ' | b'\t')).count();
        out.extend_from_slice(&rest[lead..line_end + line_break]);
        if line_break == 0 {
            break;
        }
        rest = &rest[line_end + line_break..];
    }
    Cow::Owned(out)
}

/// Where the first line end of `b` is and how many bytes it takes: `\n`,
/// a bare `\r`, or `\r\n` as one, which are PHP's three.
fn first_break(b: &[u8]) -> Option<(usize, usize)> {
    let at = memchr2(b'\n', b'\r', b)?;
    Some((at, if b[at..].starts_with(b"\r\n") { 2 } else { 1 }))
}

/// The last line end of `b`, as [`first_break`] gives the first.
fn last_break(b: &[u8]) -> Option<(usize, usize)> {
    let at = memrchr2(b'\n', b'\r', b)?;
    match at.checked_sub(1) {
        Some(before) if b[before..].starts_with(b"\r\n") => Some((before, 2)),
        _ => Some((at, 1)),
    }
}

/// `b` without the bytes of `set` at either end.
fn trim<'a>(b: &'a [u8], set: &[u8]) -> &'a [u8] {
    let start = b.iter().take_while(|c| set.contains(c)).count();
    let end = b.len() - b[start..].iter().rev().take_while(|c| set.contains(c)).count();
    &b[start..end]
}

/**
A heredoc's body spelled so that a double-quoted string's rules read it
as PHP reads a heredoc. The two differ in one escape: `\"` is a quote in
a double-quoted string, and a backslash and a quote in a heredoc, which
has no quote to escape. The backslash is doubled here, once, and every
reader of the result ([`double_quoted`], [`parts`]) gets PHP's answer.
*/
pub fn heredoc_as_double(body: Cow<'_, [u8]>) -> Cow<'_, [u8]> {
    if find(&body, 0, ESCAPED_QUOTE).is_none() {
        return body;
    }
    let mut out = Vec::with_capacity(body.len() + 8);
    let mut bytes = body.iter().copied();
    while let Some(c) = bytes.next() {
        out.push(c);
        if c != b'\\' {
            continue;
        }
        // an escape is the backslash and what follows it, whatever that is
        match bytes.next() {
            Some(b'"') => out.extend_from_slice(ESCAPED_QUOTE),
            Some(e) => out.push(e),
            None => {}
        }
    }
    Cow::Owned(out)
}

/* ===== interpolation ===== */

/**
The pieces of an interpolating string's inside, or `None` when a piece is
more than a reader of names can stand behind.

`"{$a}tem"` is `'sys' . 'tem'` written as one token, for whoever knows
what `$a` holds. Only the plain references are read: `$name`, `{$name}`
and `${name}`. One that indexes or dereferences (`$a[0]`, `$a->b`,
`{$o->p}`) or holds an expression refuses the whole string, never just
itself: half a string would spell a name out of the source and not out
of the value, and a wrong name is worse than none. So does a `$` that
starts nothing this walk can read.

The pieces alternate, text first and last, a text that may be empty
between two names. `None` also when nothing is interpolated: that string
has a value already ([`double_quoted`]).
*/
pub fn parts(inner: &[u8]) -> Option<Vec<Part>> {
    let mut out: Vec<Part> = Vec::new();
    let mut text: Vec<u8> = Vec::new();
    let mut i = 0usize;
    while i < inner.len() {
        let (name, next) = match (inner[i], inner.get(i + 1)) {
            (b'\\', _) => {
                i = escape(inner, i, &mut text);
                continue;
            }
            // `${name}` and `{$name}`: the name is all the braces hold
            (b'$', Some(b'{')) | (b'{', Some(b'$')) => {
                let close = find(inner, i + 2, b"}")?;
                let (name, end) = plain_name(inner, i + 2)?;
                if end != close {
                    return None;
                }
                (name, close + 1)
            }
            (b'$', _) => plain_name(inner, i + 1)?,
            (c, _) => {
                text.push(c);
                i += 1;
                continue;
            }
        };
        out.push(Part::Text(mem::take(&mut text)));
        out.push(Part::Var(name));
        i = next;
    }
    out.push(Part::Text(text));
    out.iter().any(|p| matches!(p, Part::Var(_))).then_some(out)
}

/**
The plain variable name at `at` and where it ends; `None` when there is
no name there, when what follows it indexes or dereferences, or when the
name is no text. A name takes every byte past ASCII, as PHP's do:
`"$a\xc3\xa9"` names one variable, and cut at the `a` it would name
another.
*/
fn plain_name(inner: &[u8], at: usize) -> Option<(String, usize)> {
    if !is_ident_start(*inner.get(at)?) {
        return None;
    }
    let end = ident_end(inner, at);
    if matches!(inner.get(end), Some(b'[' | b'-' | b'?')) {
        return None;
    }
    Some((str::from_utf8(&inner[at..end]).ok()?.to_owned(), end))
}

/**
Where the variables stand that the interpolating token `raw` names by
`$name`, as ranges of `raw`, in order: what a viewer shows in another
colour inside a double-quoted string, a backtick string or a heredoc. An
escaped `\$` names nothing.
*/
pub fn variable_spans(raw: &[u8]) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        match raw[i] {
            b'\\' => i += 2,
            b'$' if raw.get(i + 1).is_some_and(|&c| is_ident_start(c)) => {
                let end = ident_end(raw, i + 1);
                out.push((i, end));
                i = end;
            }
            _ => i += 1,
        }
    }
    out
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::php::lex;

    /// The values of the string tokens of `src`, as text.
    fn values(src: &str) -> Vec<Option<String>> {
        lex(src)
            .tokens
            .iter()
            .filter(|t| t.kind.is_literal())
            .map(|t| value(t.kind, t.of(src.as_bytes())).map(|v| String::from_utf8_lossy(&v).into_owned()))
            .collect()
    }

    fn double(inner: &str) -> Option<Vec<u8>> {
        double_quoted(inner.as_bytes()).map(Cow::into_owned)
    }

    #[test]
    fn strings_decode() {
        assert_eq!(
            values(r#"<?php 'it\'s'; "\x65\166al"; "a$b"; "\$x"; "{$y}"; "#),
            [Some("it's".into()), Some("eval".into()), None, Some("$x".into()), None]
        );
        assert_eq!(
            values("<?php $s = <<<'EOT'\nsys\ntem\nEOT;\n$t = <<<X\n  a$b\nX;\n$u = <<<X\n a\\x41\nX;\n"),
            [Some("sys\ntem".into()), None, Some(" aA".into())]
        );
        assert_eq!(value(Kind::Backtick, b"`id`"), None);
        assert_eq!(value(Kind::Ident, b"'x'"), None);
        // nothing to decode is nothing copied
        assert!(matches!(value(Kind::SingleQuoted, b"'plain'"), Some(Cow::Borrowed(b"plain"))));
        assert!(matches!(value(Kind::DoubleQuoted, b"\"plain\""), Some(Cow::Borrowed(b"plain"))));
    }

    #[test]
    fn what_stands_between_the_quotes() {
        assert_eq!(quoted_inner(b"'a'"), b"a");
        assert_eq!(quoted_inner(b"\"\""), b"");
        assert_eq!(quoted_inner(b"'open"), b"open", "a string that never closed");
        assert_eq!(quoted_inner(b"'"), b"");
        assert_eq!(quoted_inner(b""), b"");
    }

    #[test]
    fn single_quotes_know_two_escapes() {
        assert_eq!(&*single_quoted(br"it\'s\\ x"), br"it's\ x");
        assert_eq!(&*single_quoted(br"a\nb"), br"a\nb");
        assert_eq!(&*single_quoted(br"end\"), br"end\");
        assert_eq!(&*single_quoted(b"caf\xe9\\'"), b"caf\xe9'");
    }

    #[test]
    fn double_quotes_and_their_escapes() {
        assert_eq!(double(r#"a\"b\\c\$d\n"#).as_deref(), Some(&b"a\"b\\c$d\n"[..]));
        for interpolating in [r"$var/x", r"{$var}", r"${var}", r"a $_x", "$\u{e9}"] {
            assert_eq!(double(interpolating), None, "{interpolating}");
        }
        // a `$` PHP does not take for a variable is itself: a password's
        for literal in [r"pa$5w0rd$", r"cost: $ 5", r"a{b}$", r"$$", r"{ $"] {
            assert_eq!(double(literal).as_deref(), Some(literal.as_bytes()), "{literal}");
        }
        // an escaped brace is no interpolation, and what follows it still is one
        assert_eq!(double(r"\{$x}"), None);
        assert_eq!(double(r"\{x}").as_deref(), Some(&br"\{x}"[..]));
        // every escape, and the ones that are none
        assert_eq!(
            double(r"\x41\101\X42\u{e9}\e\v\f\0\x4g\xg\u{}\8\400").as_deref(),
            Some(&b"AAB\xc3\xa9\x1b\x0b\x0c\0\x04g\\xg\\u{}\\8\0"[..])
        );
        // a byte is a byte: no character is made of it
        assert_eq!(double(r"\xe9\351").as_deref(), Some(&b"\xe9\xe9"[..]));
        assert_eq!(double("end\\").as_deref(), Some(&b"end\\"[..]));
    }

    /**
    The braces hold hex digits and nothing else, as many as are written:
    `\u{+41}` is no escape, and a literal of 300,000 `\u{` that never
    closes costs one pass, where a search for the `}` from each one takes
    seconds.
    */
    #[test]
    fn a_unicode_escape_is_hex_digits_between_braces() {
        assert_eq!(double(r"\u{0000041}").as_deref(), Some(&b"A"[..]));
        assert_eq!(double(r"\u{1F600}").as_deref(), Some("\u{1F600}".as_bytes()));
        for none in [r"\u{+41}", r"\u{41 }", r"\u{}", r"\u{110000}", r"\u41", r"\u{fffffffff}"] {
            assert_eq!(double(none).as_deref(), Some(none.as_bytes()), "{none}");
        }
        assert_eq!(double(r"\u{}\u{42}").as_deref(), Some(&b"\\u{}B"[..]));
        // a surrogate is an escape to PHP too, written as its three bytes
        assert_eq!(double(r"\u{d800}\u{DFFF}").as_deref(), Some(&b"\xed\xa0\x80\xed\xbf\xbf"[..]));
        let long = "\\u{".repeat(300_000);
        let t0 = Instant::now();
        assert_eq!(double(&long).map(|v| v.len()), Some(3 * 300_000));
        assert!(t0.elapsed() < Duration::from_secs(10), "{:?}", t0.elapsed());
    }

    /// The closing label's indentation is taken from every line.
    #[test]
    fn a_flexible_heredoc_loses_its_indentation() {
        let body = |raw: &str| String::from_utf8(heredoc_body(raw.as_bytes()).into_owned()).unwrap();
        assert_eq!(body("<<<X\n  system\n  X"), "system");
        assert_eq!(body("<<<'X'\n    a\n      b\n    X"), "a\n  b");
        assert_eq!(body("<<<X\nsystem\nX"), "system");
        assert_eq!(body("<<<X\r\n  sys\r\n  X"), "sys");
        assert_eq!(body("<<< \"X\"\n\ta\n  b\n\tX"), "a\n b", "one byte of indentation, of either sort");
        assert_eq!(body("<<<X\n    a\nb\n    X"), "a\nb", "only as much as a line has");
        assert_eq!(body("<<<X\nX"), "");
        assert_eq!(body("<<<X"), "");
        assert_eq!(body(""), "");
        // a bare carriage return is a line end to PHP's heredoc as well
        assert_eq!(body("<<<X\rsystem\rX"), "system");
        assert_eq!(body("<<<X\r  a\r   b\r\n  c\n  X"), "a\r b\r\nc");
        assert_eq!(body("<<<X\r\nX"), "");
        assert_eq!(body("<<<X\rsys\r"), "sys");
    }

    /// A heredoc that never closes keeps its last line: it is body, not
    /// the closing label, and its indentation is nobody's to take.
    #[test]
    fn an_unterminated_heredoc_keeps_its_last_line() {
        let body = |raw: &str| String::from_utf8(heredoc_body(raw.as_bytes()).into_owned()).unwrap();
        assert_eq!(body("<<<'X'\nsys\n  tem"), "sys\n  tem");
        assert_eq!(body("<<<'X'\nsys\n  tem\n"), "sys\n  tem");
        assert_eq!(body("<<<\"X\"\n  a\n  XY\n"), "  a\n  XY");
        assert_eq!(body("<<<X\nsys\r\n"), "sys");
        // through the lexer: the closed forms, and one that runs to the end
        assert_eq!(values("<?php $s = <<<X\n  a\n  X;"), [Some("a".into())]);
        assert_eq!(values("<?php $s = <<<X\nX;"), [Some(String::new())]);
        assert_eq!(values("<?php $s = <<<'X'\nsys\n  tem"), [Some("sys\n  tem".into())]);
    }

    /// A heredoc has no quote to escape: `\"` is two characters there,
    /// and one in a double-quoted string.
    #[test]
    fn a_heredoc_keeps_the_backslash_before_a_quote() {
        assert_eq!(
            values("<?php $s = <<<X\n{\"a\":\\\"b\\\"} \\x41\\\\\nX;"),
            [Some("{\"a\":\\\"b\\\"} A\\".into())]
        );
        assert_eq!(values("<?php $s = \"{\\\"a\\\"}\";"), [Some("{\"a\"}".into())]);
        let texts = |inner: Cow<'_, [u8]>| -> Vec<Vec<u8>> {
            parts(&inner)
                .unwrap()
                .into_iter()
                .filter_map(|p| match p {
                    Part::Text(t) => Some(t),
                    Part::Var(_) => None,
                })
                .collect()
        };
        let heredoc = heredoc_as_double(heredoc_body(b"<<<X\n\\\"$v\\\"\nX"));
        assert_eq!(texts(heredoc), [b"\\\"".to_vec(), b"\\\"".to_vec()]);
        assert_eq!(texts(Cow::Borrowed(b"\\\"$v\\\"")), [b"\"".to_vec(), b"\"".to_vec()]);
        assert!(matches!(heredoc_as_double(Cow::Borrowed(b"no quote \\n")), Cow::Borrowed(_)));
    }

    #[test]
    fn an_interpolating_string_splits_into_its_pieces() {
        let text = |t: &str| Part::Text(t.as_bytes().to_vec());
        let var = |v: &str| Part::Var(v.to_owned());
        assert_eq!(parts(b"{$a}tem"), Some(vec![text(""), var("a"), text("tem")]));
        assert_eq!(parts(b"${a}tem"), Some(vec![text(""), var("a"), text("tem")]));
        assert_eq!(parts(b"$a$b c"), Some(vec![text(""), var("a"), text(""), var("b"), text(" c")]));
        // an escape is one escape, and an escaped `$` names nothing
        assert_eq!(parts(b"\\x73$a"), Some(vec![text("s"), var("a"), text("")]));
        assert_eq!(parts(b"\\$a$b"), Some(vec![text("$a"), var("b"), text("")]));
        // a name runs on through bytes past ASCII, as PHP's names do
        assert_eq!(
            parts("$a\u{e9} {$\u{e9}}".as_bytes()),
            Some(vec![text(""), var("a\u{e9}"), text(" "), var("\u{e9}"), text("")])
        );
        // a reference this walk cannot read refuses the whole string
        for refused in
            [&b"$this->m$a"[..], b"$a[0]", b"{$o->p}", b"{$a", b"${a b}", b"$a?->b", b"$\xe9", b"$a\xe9", b"cost $"]
        {
            assert_eq!(parts(refused), None, "{}", String::from_utf8_lossy(refused));
        }
        // nothing interpolated: the caller has a constant already
        assert_eq!(parts(b"plain"), None);
        assert_eq!(parts(b""), None);
    }

    #[test]
    fn where_the_variables_stand() {
        let raw = br#""a $b and {$c[1]} \$d ${e} $ $1 $f""#;
        let names: Vec<&[u8]> = variable_spans(raw).into_iter().map(|(s, e)| &raw[s..e]).collect();
        assert_eq!(names, [&b"$b"[..], b"$c", b"$f"]);
        assert!(variable_spans(b"'no' \\").is_empty());
    }
}
