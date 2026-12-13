// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The Python lexer: [`lex`]. What it reads and why is in the
[module's](crate::py) docs; the notes here are for whoever changes it.

Python needs no knowledge of what came before to lex what comes next,
with one exception: the f-string, which since 3.12 holds code between
its braces, strings with its own quote and further f-strings included.
`strings` is the stack of the f-strings that are open, and each entry
says how deep in brackets the code of its replacement field is, which is
what tells the `}` and the `:` that belong to the field from those that
belong to a dictionary or a slice inside it.

The walk follows CPython's tokenizer (`Parser/lexer/lexer.c`), state for
state, and is compared against it; where the two could differ, the
choice here is CPython's and a test says which.
*/

use memchr::{memchr, memchr_iter, memchr2};

use crate::py::coding::{built_in, coding, keeps_ascii};
use crate::scan::{BOM, ident_end, is_ident_start, line_break, whitespace};
use crate::token::{Kind, Lexed};

/* ===== consts and statics ===== */

/// A line break behind a backslash, as two bytes.
static CRLF: &[u8] = b"\r\n";

/// One-byte punctuation; the longer operators are `operator_len`'s. The
/// backtick is Python 2's `repr`.
const PUNCT1: &[u8] = b"()[]{},:;.+-*/|&<>=%~^@!`";
/// [`PUNCT1`] by byte: looked up once per operator, where `contains`
/// would search the set each time.
static IS_PUNCT1: [bool; 256] = byte_set(PUNCT1);

/// The token vector's opening reservation, as bytes of source per token.
const BYTES_PER_TOKEN: usize = 5;

/* ===== types ===== */

/// What a string literal starts with before its quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Prefix {
    /// How many letters it is.
    len: usize,
    /// `f` or `t` is among them: code stands between the string's braces.
    format: bool,
    /// `r` is among them.
    raw: bool,
}

/// An f-string that is open.
#[derive(Debug, Clone, Copy)]
struct Fstring {
    quote: u8,
    /// Opened with three quotes, and closed by three.
    triple: bool,
    raw: bool,
    /// How many of its replacement fields are open: one, and one more
    /// for each that is nested in a format specification.
    fields: u32,
    /// How many brackets are open in it, the `{` of each open field
    /// counted: equal to `fields` where the code of a field is not
    /// inside a bracket of its own.
    depth: u32,
}

/// The text being lexed and what the walk carries along.
struct Lexer<'a> {
    b: &'a [u8],
    out: Lexed,
    /// The f-strings open at this point, innermost last. While one is,
    /// the walk is in the code of its innermost field.
    strings: Vec<Fstring>,
}

/* ===== the lexer ===== */

/**
The tokens of `text`, a `&str` or the bytes of a file, read as Python
source. Never fails and never panics, whatever the input.

```
use minilex::Kind;
use minilex::py::lex;

let src = "x = f'{d['k']!r:>{w}}' # done";
let lexed = lex(src);
let code: Vec<(Kind, &str)> =
    lexed.tokens.iter().filter(|t| !t.kind.is_space()).map(|t| (t.kind, t.text(src))).collect();
assert_eq!(code, [
    (Kind::Ident, "x"), (Kind::Punct, "="),
    (Kind::Template, "f'{"), (Kind::Ident, "d"), (Kind::Punct, "["), (Kind::SingleQuoted, "'k'"),
    (Kind::Punct, "]"), (Kind::Punct, "!"), (Kind::Ident, "r"),
    (Kind::Template, ":>{"), (Kind::Ident, "w"), (Kind::Template, "}}'"),
    (Kind::LineComment, "# done"),
]);
```
*/
pub fn lex(text: impl AsRef<[u8]>) -> Lexed {
    let b = text.as_ref();
    if Lexed::too_long(b.len()) {
        return Lexed::unaddressable();
    }
    /* No CPython reads a NUL as text. Up to 3.10 the line it stands in
       ends at it for a script, and what is left of that line is gone
       with its line break, so that the next line goes on where the NUL
       stood; later ones refuse the file. Inside a string or a comment
       nothing else would say so. */
    let nul = memchr(0, b).is_some();
    /* and Python decodes the file before it reads it: by a codec that
       does not keep ASCII in place, a quote or a line break here may be
       half a character there, and a comment's text a line of code */
    let codec = coding(b);
    let transcoded = nul || codec.is_some_and(|name| !keeps_ascii(name));
    /* Python 2 reads a file that declares a codec other than its two
       own through that codec's lines, and a `\r` alone ends none of
       them: what follows it on a comment's line is comment there, and
       code to Python 3 and here */
    let split = codec.is_some_and(|name| !built_in(name)) && lone_return(b);
    let mut lexer =
        Lexer { b, out: Lexed { tagless: true, transcoded, split, ..Lexed::default() }, strings: Vec::new() };
    lexer.out.reserve(b.len() / BYTES_PER_TOKEN);
    lexer.run()
}

impl Lexer<'_> {
    fn run(mut self) -> Lexed {
        let end = self.b.len();
        let mut at = 0;
        if self.b.starts_with(BOM) {
            at = BOM.len();
            self.out.push(Kind::Whitespace, 0, at);
        }
        while at < end {
            at = self.token(at);
        }
        // a replacement field still open: its string never closed
        self.out.unterminated |= !self.strings.is_empty();
        self.out
    }

    /// The one token at `i`; where the next one starts.
    fn token(&mut self, i: usize) -> usize {
        let b = self.b;
        let c = b[i];
        let (kind, end) = match c {
            _ if c.is_ascii_whitespace() => whitespace(b, i),
            b'#' => (Kind::LineComment, line_break(b, i)),
            b'\'' | b'"' => return self.string(i, i),
            // the line goes on behind its break, or the backslash is nothing
            b'\\' if matches!(b.get(i + 1), Some(b'\n' | b'\r')) => (Kind::Punct, i + 1),
            _ if is_ident_start(c) => match string_prefix(b, i) {
                Some(prefix) if prefix.format => return self.fstring(i, prefix),
                Some(prefix) => return self.string(i, i + prefix.len),
                None => (Kind::Ident, ident_end(b, i)),
            },
            _ if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) => {
                (Kind::Number, number_end(b, i))
            }
            b'}' | b':' if self.ends_code(c) => return self.piece(i, i + 1),
            _ if IS_PUNCT1[c as usize] => {
                self.bracket(c);
                (Kind::Punct, i + operator_len(&b[i..]).max(1))
            }
            /* anything else: one byte, counted. A byte past ASCII is part
               of a name, so what gets here is ASCII, and a token never
               ends inside a character. */
            _ => {
                self.out.unknown += 1;
                (Kind::Unknown, i + 1)
            }
        };
        self.out.push(kind, i, end);
        end
    }

    /**
    Whether the `}` or `:` at hand ends the code of a replacement field:
    the `}` closes the field, the `:` opens its format specification.
    Either does so only where no bracket of the field's own code is
    open, and a `:` there does whatever follows it: `f"{x:=5}"` formats
    `x` with `=5`, as CPython has it. A `}` that closes the field is
    counted out here.
    */
    fn ends_code(&mut self, c: u8) -> bool {
        let Some(open) = self.strings.last_mut().filter(|s| s.depth == s.fields) else { return false };
        if c == b'}' {
            open.fields -= 1;
            open.depth -= 1;
        }
        true
    }

    /// A bracket in the code of a replacement field, counted.
    fn bracket(&mut self, c: u8) {
        let Some(open) = self.strings.last_mut() else { return };
        match c {
            b'(' | b'[' | b'{' => open.depth += 1,
            // one that closes nothing of the field's is left to the parser
            b')' | b']' | b'}' if open.depth > open.fields => open.depth -= 1,
            _ => {}
        }
    }

    /**
    The string whose token starts at `start` and whose first quote is at
    `quote`, the prefix between them. With one quote it ends with its
    line at the latest, which sets `unterminated`: Python allows no line
    break there, and reading on for the quote would make one string of
    everything up to the next one, anywhere. A backslash takes what
    follows it in a raw string too, so `r'\'` is not closed.
    */
    fn string(&mut self, start: usize, quote: usize) -> usize {
        let b = self.b;
        let q = b[quote];
        let triple = b[quote..].starts_with(&[q; 3]);
        let mut at = quote + if triple { 3 } else { 1 };
        let closed = loop {
            if triple {
                // nothing but the quote and the backslash matters in between
                at = memchr2(q, b'\\', &b[at.min(b.len())..]).map_or(b.len(), |next| at + next);
            }
            match b.get(at) {
                None => break false,
                Some(&c) if c == q && (!triple || b[at..].starts_with(&[q; 3])) => {
                    at += if triple { 3 } else { 1 };
                    break true;
                }
                Some(b'\n' | b'\r') if !triple => break false,
                Some(b'\\') => at += escaped_len(b, at),
                Some(_) => at += 1,
            }
        };
        self.out.unterminated |= !closed;
        let end = at.min(b.len());
        self.out.push(if q == b'\'' { Kind::SingleQuoted } else { Kind::DoubleQuoted }, start, end);
        end
    }

    /// The f-string that opens at `i`: its first piece, to the first
    /// replacement field or to its end.
    fn fstring(&mut self, i: usize, prefix: Prefix) -> usize {
        let b = self.b;
        let quote = b[i + prefix.len];
        let triple = b[i + prefix.len..].starts_with(&[quote; 3]);
        self.strings.push(Fstring { quote, triple, raw: prefix.raw, fields: 0, depth: 0 });
        self.piece(i, i + prefix.len + if triple { 3 } else { 1 })
    }

    /**
    A piece of the innermost open f-string: the token starts at `start`
    (the string's prefix, the `}` that closed a field, or the `:` that
    opens a format specification) and its text is read from `from`. It
    ends behind the `{` that opens the next field, or with the string.

    A format specification is text too, and is read here: it runs to
    the `}` of its field, which is text of the same piece, and what
    follows that `}` is the string again. A `{` in it opens a nested
    field whatever follows; outside one, `{{` and `}}` are a brace each.

    One place is read two ways by CPython itself. In a specification,
    behind a nested field that has closed, `{{` opens another field up
    to 3.12.3, as it did before f-strings were tokenized at all; later
    versions read an escaped brace there. The field is the reading
    made here, and `split` says that there is another. Neither reading
    shows all that runs: inside the field the string's own quote opens
    a string, and to the later versions it closes the f-string, with
    code behind it. So the place is a recovery as well, and no literal
    of the text is vouched for.
    */
    fn piece(&mut self, start: usize, from: usize) -> usize {
        let b = self.b;
        let Some(mut s) = self.strings.pop() else {
            // not reached: only an open f-string leads here
            self.out.push(Kind::Punct, start, from);
            return from;
        };
        let quotes = if s.triple { 3 } else { 1 };
        let mut at = from;
        // inside the braces of a `\N{...}`, whose `}` closes no field
        let mut named = false;
        // a field has closed behind the specification being read
        let mut closed = b[start] == b'}';
        let open = loop {
            let Some(&c) = b.get(at) else {
                self.out.unterminated = true;
                break false;
            };
            match c {
                _ if c == s.quote && (!s.triple || b[at..].starts_with(&[c; 3])) => {
                    at += quotes;
                    break false;
                }
                /* the line ends a string of one quote: unclosed, unless a
                   format specification was being read, which ends with
                   the line while its field goes on as code */
                b'\n' | b'\r' if !s.triple => {
                    self.out.unterminated |= s.fields == 0;
                    break s.fields > 0;
                }
                b'{' if s.fields == 0 && b.get(at + 1) == Some(&b'{') => at += 2,
                b'{' => {
                    if closed && b.get(at + 1) == Some(&b'{') {
                        self.out.split = true;
                        self.out.unterminated = true;
                    }
                    s.fields += 1;
                    s.depth += 1;
                    at += 1;
                    break true;
                }
                b'}' => {
                    if named {
                        named = false;
                    } else if s.fields > 0 {
                        s.fields -= 1;
                        s.depth -= 1;
                        closed = true;
                    }
                    at += 1;
                }
                b'\\' => match b.get(at + 1) {
                    // a brace is one behind a backslash too
                    Some(b'{' | b'}') => at += 1,
                    Some(b'N') if !s.raw && b.get(at + 2) == Some(&b'{') => {
                        named = true;
                        at += 3;
                    }
                    _ => at += escaped_len(b, at),
                },
                _ => at += 1,
            }
        };
        if open {
            self.strings.push(s);
        }
        let end = at.min(b.len());
        self.out.push(Kind::Template, start, end);
        end
    }
}

/// Whether a `\r` stands in `b` with no `\n` behind it.
fn lone_return(b: &[u8]) -> bool {
    memchr_iter(b'\r', b).any(|at| b.get(at + 1) != Some(&b'\n'))
}

/* ===== strings ===== */

/// How many bytes the backslash at `at` and what it takes are: the byte
/// after it, and both bytes of a line break of two.
fn escaped_len(b: &[u8], at: usize) -> usize {
    if b[at + 1..].starts_with(CRLF) { 3 } else { 2 }
}

/**
The string prefix at `i`, where the letters there are one and a quote
follows them: `r`, `b`, `u`, `f` and `t` in either case, and the pairs
Python reads (`rb`, `br`, `rf`, `fr`, `rt`, `tr`). Anything else before
a quote is a name: Python 2's `ur` is, to Python 3 and here.
*/
fn string_prefix(b: &[u8], i: usize) -> Option<Prefix> {
    let (mut bytes, mut unicode, mut raw, mut format, mut template) = (false, false, false, false, false);
    let mut at = i;
    loop {
        match b.get(at)?.to_ascii_lowercase() {
            b'b' if !(bytes || unicode || format || template) => bytes = true,
            b'u' if !(bytes || unicode || raw || format || template) => unicode = true,
            b'r' if !(raw || unicode) => raw = true,
            b'f' if !(format || bytes || unicode || template) => format = true,
            b't' if !(template || bytes || unicode || format) => template = true,
            _ => return None,
        }
        at += 1;
        if matches!(b.get(at), Some(b'\'' | b'"')) {
            return Some(Prefix { len: at - i, format: format || template, raw });
        }
    }
}

/* ===== numbers and operators ===== */

/// Where the digits from `from` on end: `ok` says what a digit is, and
/// one `_` may stand between two of them.
fn digits_end(b: &[u8], from: usize, ok: fn(&u8) -> bool) -> usize {
    let mut end = from;
    loop {
        let digit = end + usize::from(end > from && b.get(end) == Some(&b'_'));
        if !b.get(digit).is_some_and(ok) {
            return end;
        }
        end = digit + 1;
    }
}

/**
Where the number at `i` ends, which starts with a digit or with a `.`
before one. A number ends where its grammar does and not where the
letters do: `1if x else 2` and `0x1for` are a number and a keyword each,
and Python reads them so. Python 2's `10L` is a number and a name.
*/
fn number_end(b: &[u8], i: usize) -> usize {
    let radix: Option<fn(&u8) -> bool> = match (b[i], b.get(i + 1).map(u8::to_ascii_lowercase)) {
        (b'0', Some(b'x')) => Some(u8::is_ascii_hexdigit),
        (b'0', Some(b'o')) => Some(|c| matches!(c, b'0'..=b'7')),
        (b'0', Some(b'b')) => Some(|c| matches!(c, b'0' | b'1')),
        _ => None,
    };
    if let Some(ok) = radix {
        let from = i + 2 + usize::from(b.get(i + 2) == Some(&b'_'));
        let end = digits_end(b, from, ok);
        if end > from {
            return end;
        }
    }
    let decimal: fn(&u8) -> bool = u8::is_ascii_digit;
    let mut end = digits_end(b, i, decimal);
    if b.get(end) == Some(&b'.') {
        end = digits_end(b, end + 1, decimal);
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let signed = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        if b.get(end + 1 + signed).is_some_and(decimal) {
            end = digits_end(b, end + 1 + signed, decimal);
        }
    }
    end + usize::from(matches!(b.get(end), Some(b'j' | b'J')))
}

/// How long the operator at the start of `b` is when it is longer than
/// one byte, or 0. Longest first; `<>` is Python 2's `!=`.
fn operator_len(b: &[u8]) -> usize {
    let at = |k: usize| b.get(k).copied().unwrap_or(0);
    match (at(0), at(1), at(2)) {
        (b'*', b'*', b'=') | (b'/', b'/', b'=') | (b'>', b'>', b'=') | (b'<', b'<', b'=') | (b'.', b'.', b'.') => 3,
        (b'*', b'*', _) | (b'/', b'/', _) | (b'>', b'>', _) | (b'<', b'<' | b'>', _) | (b'-', b'>', _)
        | (b':', b'=', _)
        | (b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'@' | b'=' | b'!' | b'<' | b'>', b'=', _) => 2,
        _ => 0,
    }
}

/// Which bytes are in `set`, as a table of all 256: made at compile time.
const fn byte_set(set: &[u8]) -> [bool; 256] {
    let mut table = [false; 256];
    let mut k = 0;
    while k < set.len() {
        table[set[k] as usize] = true;
        k += 1;
    }
    table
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

    /// The text of every token but white space.
    fn texts(text: &str) -> Vec<&str> {
        code(text).into_iter().map(|(_, s)| s).collect()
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
    fn the_shapes_that_matter_lex_as_expected() {
        use Kind as K;
        let src = "def f(a, b=1):\n    return a ** b  # power\n";
        assert_eq!(
            lex(src).tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                K::Ident, K::Whitespace, K::Ident, K::Punct, K::Ident, K::Punct, K::Whitespace, K::Ident,
                K::Punct, K::Number, K::Punct, K::Punct, K::Newline, K::Ident, K::Whitespace, K::Ident,
                K::Whitespace, K::Punct, K::Whitespace, K::Ident, K::Whitespace, K::LineComment, K::Newline,
            ]
        );
        let v = check_partition(src);
        assert_eq!((v.unknown, v.unterminated), (0, false));
        assert_eq!(v.code_regions(), [(0, src.len())]);
        assert_eq!(v.comment_spans(), [(src.find('#').unwrap(), src.len() - 1)]);
        let empty = lex("");
        assert!(empty.tokens.is_empty() && empty.tagless);
        // bytes that are no text
        let raw = b"a = '\xff\xfe'; \xe9t\xe9()";
        let v = lex(raw);
        assert_eq!(v.tokens.last().map(|t| t.end as usize), Some(raw.len()));
        assert!(v.tokens.iter().any(|t| t.kind == K::Ident && t.of(raw) == b"\xe9t\xe9"));
    }

    /// A comment runs to the end of its line, of either kind, and opens
    /// nowhere inside a string.
    #[test]
    fn a_comment_ends_with_its_line() {
        use Kind as K;
        assert_eq!(code("a # b\nc"), [(K::Ident, "a"), (K::LineComment, "# b"), (K::Ident, "c")]);
        assert_eq!(code("# b\rc"), [(K::LineComment, "# b"), (K::Ident, "c")]);
        assert_eq!(code("#!/usr/bin/python\nx")[0], (K::LineComment, "#!/usr/bin/python"));
        // no other line break: the separators JavaScript ends a line at are a name's here
        assert_eq!(code("# b\u{2028}c\nd").len(), 2);
        let src = "a = '#' + \"#\" # c\n'''\n# d\n'''\n";
        assert_eq!(of_kind(src, K::LineComment), ["# c"]);
        // a backslash continues no comment
        assert_eq!(texts("# a \\\nb"), ["# a \\", "b"]);
        let view = lex(src).code_view(src);
        assert_eq!(view.text, "a = '#' + \"#\" \n'''\n# d\n'''\n");
    }

    #[test]
    fn strings_of_one_quote_and_of_three() {
        use Kind as K;
        for (src, want) in [
            ("'a' \"b\"", vec!["'a'", "\"b\""]),
            ("'a\\'b' c", vec!["'a\\'b'"]),
            ("'' \"\"", vec!["''", "\"\""]),
            ("'''a\n'b''\n''' c", vec!["'''a\n'b''\n'''"]),
            ("\"\"\"a\\\"\"\"b\"\"\" c", vec!["\"\"\"a\\\"\"\"b\"\"\""]),
            ("\"\"\"x\"\"\"\"\"", vec!["\"\"\"x\"\"\"", "\"\""]),
            ("'''''' a", vec!["''''''"]),
            ("'a\\\nb' c", vec!["'a\\\nb'"]),
            ("'a\\\r\nb' c", vec!["'a\\\r\nb'"]),
            ("r'\\n' R\"x\" b'y' Rb'z' bR'w' u'v' BR'q'", vec!["r'\\n'", "R\"x\"", "b'y'", "Rb'z'", "bR'w'", "u'v'", "BR'q'"]),
            ("r'\\'' + x", vec!["r'\\''"]),
            ("rb'''a\n''' b", vec!["rb'''a\n'''"]),
        ] {
            let strings: Vec<&str> =
                code(src).into_iter().filter(|(k, _)| matches!(k, K::SingleQuoted | K::DoubleQuoted)).map(|(_, s)| s).collect();
            assert_eq!(strings, want, "{src:?}");
            assert!(!check_partition(src).unterminated, "{src:?}");
        }
        // prefixes Python does not read are names
        assert_eq!(code("ur'x'")[..2], [(K::Ident, "ur"), (K::SingleQuoted, "'x'")]);
        assert_eq!(code("bu'x'")[0], (K::Ident, "bu"));
        assert_eq!(code("bf'x'")[0], (K::Ident, "bf"));
        assert_eq!(code("rr'x'")[0], (K::Ident, "rr"));
        assert_eq!(code("rbx'x'")[0], (K::Ident, "rbx"));
        assert_eq!(code("x = r")[2], (K::Ident, "r"));
        assert_eq!(code("rb")[0], (K::Ident, "rb"));
    }

    /// A string of one quote ends with its line: what follows is the
    /// code it would be were the quote closed.
    #[test]
    fn a_string_cut_by_its_line() {
        use Kind as K;
        for src in ["x = 'abc\nevil()", "x = 'abc\revil()", "x = r'\\'\nevil()", "x = 'abc\\"] {
            let v = check_partition(src);
            assert!(v.unterminated, "{src:?}");
            assert!(v.literal_spans().is_empty(), "{src:?}");
        }
        assert_eq!(of_kind("x = 'abc\nevil()", K::Ident), ["x", "evil"]);
        assert_eq!(of_kind("x = r'\\'\nevil()", K::Ident), ["x", "evil"]);
        // three quotes run on to the end
        let src = "x = '''abc\nevil()";
        assert!(check_partition(src).unterminated);
        assert_eq!(of_kind(src, K::Ident), ["x"]);
    }

    /// The code between an f-string's braces is code, and the rest of it
    /// is `Template` pieces: CPython's reading, case for case.
    #[test]
    fn an_f_string_is_lexed_through_its_fields() {
        for (src, want) in [
            ("f\"a{x}b\"", vec!["f\"a{", "x", "}b\""]),
            ("f\"{x:>10}\"", vec!["f\"{", "x", ":>10}\""]),
            ("f\"{x:{w}.{p}}!\"", vec!["f\"{", "x", ":{", "w", "}.{", "p", "}}!\""]),
            ("f\"{x!r:>{w}}\"", vec!["f\"{", "x", "!", "r", ":>{", "w", "}}\""]),
            ("f\"{{x}}{y}}}\"", vec!["f\"{{x}}{", "y", "}}}\""]),
            ("f\"{x:{{}}}\"", vec!["f\"{", "x", ":{", "{", "}", "}}\""]),
            ("f\"{d[\"k\"]}\"", vec!["f\"{", "d", "[", "\"k\"", "]", "}\""]),
            ("f\"{a!=b}\"", vec!["f\"{", "a", "!=", "b", "}\""]),
            ("f\"{x:=5}\"", vec!["f\"{", "x", ":=5}\""]),
            ("f\"{(x:=5)}\"", vec!["f\"{", "(", "x", ":=", "5", ")", "}\""]),
            ("f\"{lambda x: 1}\"", vec!["f\"{", "lambda", "x", ": 1}\""]),
            ("f\"{(lambda x: 1)}\"", vec!["f\"{", "(", "lambda", "x", ":", "1", ")", "}\""]),
            ("f\"{x[1:2]}\"", vec!["f\"{", "x", "[", "1", ":", "2", "]", "}\""]),
            ("f\"{ {1: 2}[1] }\"", vec!["f\"{", "{", "1", ":", "2", "}", "[", "1", "]", "}\""]),
            ("f\"{x = !r}\"", vec!["f\"{", "x", "=", "!", "r", "}\""]),
            ("f\"\\N{BULLET}{x}\"", vec!["f\"\\N{BULLET}{", "x", "}\""]),
            ("rf\"\\N{x}\"", vec!["rf\"\\N{", "x", "}\""]),
            ("f\"\\{x}\"", vec!["f\"\\{", "x", "}\""]),
            ("rf\"\\\"{x}\"", vec!["rf\"\\\"{", "x", "}\""]),
            ("f\"a\\\nb{x}\"", vec!["f\"a\\\nb{", "x", "}\""]),
            ("f\"{x\n}\"", vec!["f\"{", "x", "}\""]),
            ("f\"{x # c\n}\"", vec!["f\"{", "x", "# c", "}\""]),
            ("f\"\"\"a\n{x:\n>3}\"\"\"", vec!["f\"\"\"a\n{", "x", ":\n>3}\"\"\""]),
            ("f'{x:{y:{z}}}'", vec!["f'{", "x", ":{", "y", ":{", "z", "}}}'"]),
            ("f\"{f\"{f\"{x}\"}\"}\"", vec!["f\"{", "f\"{", "f\"{", "x", "}\"", "}\"", "}\""]),
            ("f\"{\"}\"}\"", vec!["f\"{", "\"}\"", "}\""]),
            ("f'{x:\\'}'", vec!["f'{", "x", ":\\'}'"]),
            ("f\"{x:\\{y}}\"", vec!["f\"{", "x", ":\\{", "y", "}}\""]),
            ("f\"{x:\\N{y}}\"", vec!["f\"{", "x", ":\\N{y}}\""]),
            ("F\"x\" fR\"y\" Rf'z'", vec!["F\"x\"", "fR\"y\"", "Rf'z'"]),
            ("t'{x}' rt'{y}' Tr'z'", vec!["t'{", "x", "}'", "rt'{", "y", "}'", "Tr'z'"]),
            ("f'' f''''''", vec!["f''", "f''''''"]),
            ("f'{x}' 'y{z}'", vec!["f'{", "x", "}'", "'y{z}'"]),
        ] {
            assert_eq!(texts(src), want, "{src:?}");
            let v = check_partition(src);
            assert_eq!((v.unterminated, v.unknown, v.split), (false, 0, false), "{src:?}");
        }
        // the pieces are the string, and the code between them is not
        let src = "f'{eval(x)}'";
        let v = lex(src);
        assert_eq!(v.literal_spans(), [(0, 3), (10, 12)]);
        assert_eq!(of_kind(src, Kind::Template), ["f'{", "}'"]);
    }

    /**
    `{{` in a format specification behind a nested field: a field to
    Python up to 3.12.3 and an escaped brace since. Read as the field,
    so that what one of them runs is code, and flagged.
    */
    #[test]
    fn the_braces_two_pythons_read_differently() {
        for (src, want) in [
            ("f\"{x:{w}{{y}}}\"", vec!["f\"{", "x", ":{", "w", "}{", "{", "y", "}", "}}\""]),
            ("f\"{x:{w}a{{evil()}}}\"", vec!["f\"{", "x", ":{", "w", "}a{", "{", "evil", "(", ")", "}", "}}\""]),
            ("f'{x:{a:{b}}{{c}}}'", vec!["f'{", "x", ":{", "a", ":{", "b", "}}{", "{", "c", "}", "}}'"]),
        ] {
            assert_eq!(texts(src), want, "{src:?}");
            let v = check_partition(src);
            assert!(v.split && v.unterminated, "{src:?}");
        }
        /* 3.12.9 and 3.13 run the call; to the reading made it is inside
           a string, which is why no literal is vouched for */
        let src = "y = f\"{x:{w}{{}\"; evil() #\"}}\"";
        let v = check_partition(src);
        assert!(v.split && v.literal_spans().is_empty());
        // every Python reads these one way
        for src in ["f\"{x:a{{y}}}\"", "f\"{x:{w}}{{y}}\"", "f\"{x}{{y}}\"", "f\"{x:{{y}}}\"", "f\"{x:{w}{y}}\"", "'{x:{w}{{y}}}'"] {
            assert!(!lex(src).split, "{src:?}");
        }
    }

    /// An f-string the interpreter refuses, read as far as it reads it.
    #[test]
    fn an_f_string_that_does_not_close() {
        // a format specification ends with its line, and the field goes on
        let src = "f\"{x:a\nb}\"";
        assert_eq!(texts(src), ["f\"{", "x", ":a", "b", "}\""]);
        assert!(!check_partition(src).unterminated);
        // the string's quote ends it inside a specification too
        let src = "f\"{x:a\"b";
        assert_eq!(texts(src), ["f\"{", "x", ":a\"", "b"]);
        assert!(!check_partition(src).unterminated);
        for (src, want) in [
            ("f\"{x", vec!["f\"{", "x"]),
            ("f\"abc\nd", vec!["f\"abc", "d"]),
            ("f\"abc", vec!["f\"abc"]),
            ("f'''abc\nd", vec!["f'''abc\nd"]),
            ("f\"{x:", vec!["f\"{", "x", ":"]),
            ("f\"{x\"}", vec!["f\"{", "x", "\"}"]),
            ("f\"\\", vec!["f\"\\"]),
        ] {
            assert_eq!(texts(src), want, "{src:?}");
            assert!(check_partition(src).unterminated, "{src:?}");
        }
        // a lone `}` is text, and closes no field that is not open
        assert_eq!(texts("f\"}\" x"), ["f\"}\"", "x"]);
        assert_eq!(texts("f\"{x:}}\" y"), ["f\"{", "x", ":}}\"", "y"]);
        // brackets that do not match change nothing about where the field ends
        assert_eq!(texts("f\"{x)]}\" y"), ["f\"{", "x", ")", "]", "}\"", "y"]);
        assert_eq!(texts("f\"{(x}\" y\n) }\" z"), ["f\"{", "(", "x", "}", "\" y", ")", "}\"", "z"]);
        // code after a string cut by its line is code
        let src = "x = f'abc{y}\nevil()";
        assert!(of_kind(src, Kind::Ident).contains(&"evil"));
    }

    /// A NUL is no text to any CPython, and the older ones drop the rest
    /// of its line with the line break: the next line goes on in it.
    #[test]
    fn a_nul_says_the_bytes_are_not_the_program() {
        // 2.7 to 3.10 read `s = '#'; evil()`
        let src = "s = '\0'\n#'; evil()\n";
        let v = check_partition(src);
        assert_eq!((v.unknown, v.unterminated, v.transcoded), (0, false, true));
        assert!(v.literal_spans().is_empty(), "no literal is vouched for");
        assert!(lex("# \0\nx = 1\n").transcoded);
        let v = lex("x = \0 1");
        assert!(v.transcoded && v.unknown == 1);
        assert!(!lex("s = '\\0'\n").transcoded);
    }

    /// A file that declares a codec in which its ASCII bytes are not its
    /// characters says so: each of these runs `evil()` under CPython.
    #[test]
    fn a_declared_codec_that_moves_ascii() {
        for src in [
            &b"# coding: shift_jis\nx = '\x95\\'; evil() #'\n"[..],
            b"# coding: sjis\nx = '\x95\\'; evil() #'\n",
            b"# coding: gbk\nx = '\x81\\'; evil() #'\n",
            b"#!/usr/bin/python\n# -*- coding: big5 -*-\nx = '\xa4\\'; evil() #'\n",
            b"# coding: unicode_escape\n# \\nevil()\n",
            b"# coding: raw_unicode_escape\n# \\u000aevil()\n",
            b"# coding: utf-7\n# +AAo-evil()\n",
            b"# coding: no-such-codec\nx = 1\n",
        ] {
            let v = lex(src);
            assert!(v.transcoded && v.literal_spans().is_empty(), "{:?}", src.escape_ascii().to_string());
        }
        for src in [
            "# coding: utf-8\nx = 'a'\n",
            "# -*- coding: latin-1 -*-\nx = 'a'\n",
            "# vim: set fileencoding=utf-8-unix :\nx = 'a'\n",
            "\n# coding: cp1252\nx = 'a'\n",
            "x = 1\n# coding: utf-7\n",
            "x = 1\n",
        ] {
            assert!(!lex(src).transcoded, "{src:?}");
        }
    }

    /// A `\r` alone ends a line, but not to Python 2 behind a declared
    /// codec that is not one of its own two.
    #[test]
    fn a_lone_return_behind_a_codec_is_read_two_ways() {
        // 2.7 has the `'''` in the comment, and runs the call
        let src = "# coding: cp1252\nx = 1 # c\r'''\nevil()\n# '''\n";
        let v = check_partition(src);
        assert!(v.split && !v.transcoded && !texts(src).contains(&"evil"));
        assert!(lex("# coding: ascii\rx = 1\n").split);
        for src in [
            "# coding: cp1252\r\nx = 1 # c\r\n",
            "# coding: utf-8\nx = 1 # c\r'''\n",
            "# coding: latin-1\nx = 1 # c\r'''\n",
            "x = 1 # c\r'''\n",
        ] {
            assert!(!lex(src).split, "{src:?}");
        }
    }

    #[test]
    fn numbers_end_where_their_grammar_does() {
        use Kind as K;
        for (src, want) in [
            ("1if 1else 2", vec!["1", "1", "2"]),
            ("0x1for x in y", vec!["0x1f"]),
            ("1.real 1..real 1.e5 1e 1e+5", vec!["1.", "1.", "1.e5", "1", "1e+5"]),
            ("1_000j 0b1_0 0o17 .5e-3 1.5J", vec!["1_000j", "0b1_0", "0o17", ".5e-3", "1.5J"]),
            ("0777 10L", vec!["0777", "10"]),
            ("0x_ff 0X1F 0B11 0O7", vec!["0x_ff", "0X1F", "0B11", "0O7"]),
            ("1__0 1_ 0x 0b2", vec!["1", "1", "0", "0"]),
            ("1e+ 1e-x", vec!["1", "1"]),
            ("x[1:2] 1.5.5", vec!["1", "2", "1.5", ".5"]),
            ("1_0.0_1e1_0", vec!["1_0.0_1e1_0"]),
        ] {
            assert_eq!(of_kind(src, K::Number), want, "{src:?}");
            check_partition(src);
        }
        assert_eq!(texts("1if 1else 2"), ["1", "if", "1", "else", "2"]);
        assert_eq!(texts("0x1for"), ["0x1f", "or"]);
        assert_eq!(texts("a.b ...  .5"), ["a", ".", "b", "...", ".5"]);
    }

    #[test]
    fn operators_are_the_longest_there_are() {
        use Kind as K;
        let src = "a **= b // c >>= d <<= e -> f := g != h <> i @= j ... k == l <= m >= n";
        assert_eq!(
            of_kind(src, K::Punct),
            ["**=", "//", ">>=", "<<=", "->", ":=", "!=", "<>", "@=", "...", "==", "<=", ">="]
        );
        assert_eq!(texts("a=-1"), ["a", "=", "-", "1"]);
        assert_eq!(texts("x = `y`"), ["x", "=", "`", "y", "`"]);
        // a line joined to the next, and a backslash that joins nothing
        assert_eq!(code("a \\\n b"), [(K::Ident, "a"), (K::Punct, "\\"), (K::Ident, "b")]);
        assert_eq!(code("a \\\r\n b"), [(K::Ident, "a"), (K::Punct, "\\"), (K::Ident, "b")]);
        let v = check_partition("a \\ b $ ? \u{1}");
        assert_eq!(v.unknown, 4);
        assert_eq!(of_kind("a \\ b $ ? \u{1}", K::Unknown), ["\\", "$", "?", "\u{1}"]);
    }

    /// A byte order mark is the decoder's at the start, and a name's
    /// anywhere else, as every character past ASCII is.
    #[test]
    fn what_is_past_ascii_is_a_name() {
        use Kind as K;
        assert_eq!(code("\u{feff}a = 1")[0], (K::Ident, "a"));
        assert_eq!(lex("\u{feff}a").tokens[0].kind, K::Whitespace);
        assert_eq!(code("a\u{feff} = 1")[0], (K::Ident, "a\u{feff}"));
        assert_eq!(code("\u{a0}a")[0], (K::Ident, "\u{a0}a"));
        assert_eq!(code("\u{ff45}val(x)")[0], (K::Ident, "\u{ff45}val"));
        // the form feed is white space, and breaks no line
        assert_eq!(lex("a\u{c}b").tokens[1].kind, K::Whitespace);
    }

    /// No input takes more than a pass, and none grows the stack.
    #[test]
    fn hostile_input_is_linear() {
        for unit in ["f'{", "f'{x:", "f'''{", "'", "'''", "{", "}", "\\", "f'{{", "f'\\N{", "1_", "0x_", "rb", "f'}"] {
            let src = unit.repeat(1_000_000 / unit.len());
            let t0 = Instant::now();
            let v = check_partition(&src);
            assert!(t0.elapsed() < Duration::from_secs(2), "{unit:?} took {:?}", t0.elapsed());
            assert!(!v.tokens.is_empty());
        }
    }
}
