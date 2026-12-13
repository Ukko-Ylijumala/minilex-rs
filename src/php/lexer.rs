// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The PHP lexer: [`lex`] and [`lex_as`]. What it reads and why is in the
[module's](crate::php) docs; the notes here are for whoever changes it.

One walk over the bytes answers every question the readers of a file
have (where the code is, where the comments are, what is a string), so
that the answers cannot disagree at the edges: a scanner that tracks
strings and not PHP mode takes the `//` of a URL after `?>` for a
comment, and one that tracks PHP mode and not strings lets a `?>` inside
a literal close the code.

Nothing here may read ahead without a bound it can name. Each bound in
this file is there because a real file was slow without it: a search to
the end of the text from every comment, from every return to markup or
from every `{$` is quadratic in a large file that has thousands of them.
*/

use std::mem;

use memchr::memchr3;

use crate::scan::{
    BLOCK_CLOSE, BLOCK_OPEN, LINE_COMMENT, block_comment_end, find, find_byte, ident_end,
    is_ident_char, is_ident_start, line_break, space_end, starts_with_ignore_case,
    whitespace,
};
use crate::token::{Kind, Lexed};

/* ===== consts and statics ===== */

static OPEN_TAG: &[u8] = b"<?";
static CLOSE_TAG: &[u8] = b"?>";
/// What follows `<?` in the long tag, in any case.
static OPEN_PHP: &[u8] = b"php";
static SCRIPT_OPEN: &[u8] = b"<script";
/// How a script element closes, before white space and its `>`.
static SCRIPT_CLOSE: &[u8] = b"</script";
static SCRIPT_ATTR: &[u8] = b"language";
static HEREDOC: &[u8] = b"<<<";
/// How a git conflict marker opens: `<<<<<<< HEAD`.
static CONFLICT: &[u8] = b"<<<<<<<";
/// `#[` opens an attribute (PHP 8), which is code and no comment.
static ATTRIBUTE: &[u8] = b"#[";
/// The statement after which PHP reads nothing, in any case.
static HALT: &[u8] = b"__halt_compiler";
/// After these a label is a member's name, whatever it spells.
static ARROW: &[u8] = b"->";

/// One-byte punctuation; the longer operators are `operator_len`'s.
const PUNCT1: &[u8] = b"()[]{};,.=+-*/%<>!?:&|^~@$\\";
/// [`PUNCT1`] by byte: looked up once per operator, where `contains`
/// would search the set each time.
static IS_PUNCT1: [bool; 256] = byte_set(PUNCT1);

/**
The operators that open nothing else, so that no test before the
operators' in `code` can match at them: `?` (`?>`), `<` (`</script`,
`<<<`), `/` and `#` (comments), `$` (a variable), `\` (a name) and `.`
(a number) are left out. These go to `operator_len` right after the
white space.
*/
static IS_PLAIN_OP: [bool; 256] = byte_set(b"()[]{};,=+-*%>!:&|^~@");

/**
The token vector's opening reservation, as bytes of source per token. PHP
runs about one token per 6 bytes once runs of white space are tokens too;
sizing for that at the start spares the vector its dozen doublings on a
large file.
*/
const BYTES_PER_TOKEN: usize = 6;

/// The longest `{$...}` / `${...}` an interpolating string is read as code
/// for ([`braced_code_end`]): an expression, never a page.
const MAX_INTERPOLATION: usize = 1024;

/// How deep interpolations are followed into the strings inside them
/// (`"{$a["{$b}"]}"` is two deep): past this the literal is read on as
/// plain text and counted as cut.
const MAX_NESTING: u32 = 8;

/**
What a search for an interpolation's end that found none may cost, as
one byte of text read as plain for each this many searched: a text made
of `${` would otherwise have a window searched from every one of them.
*/
const FAILED_SEARCH_SHARE: usize = 8;

/* ===== types ===== */

/**
Which openers start PHP.

Two of them are doubtful. `<script language="php">` opens nothing since
PHP 7.0, and a bare `<?` opens nothing where `short_open_tag` is off,
which an account can set either way for its own directory. The text
behind such an opener is code on one host and markup on the next, and
what is lexed there can run over an opener behind it that the next host
takes: a `/*` after `<script language="php">` ends at the first `*/` in
the file, wherever that is.

That makes four hosts, one for each value here. One token stream cannot
hold their readings, so [`lex`] keeps the one that takes every opener
and sets [`Lexed::split`] where a region that a doubtful opener began
holds an opener another host takes: a real tag, a bare `<?` inside a
script element, a script element behind a bare `<?`. `lex_as` gives each
of the other readings. Whoever must not miss code reads a split file
under all of them.

One thing of PHP 5's is flagged and not read: it left the code at a
`</script>` behind any opener, not only behind the script element. Such
a tag in a region `<?php` or `<?` opened sets `split` under the two
readings that are PHP 5's, and the text is read on as PHP 7 reads it.
*/
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Tags {
    /// The script element and a bare `<?` as well: PHP 5 with
    /// `short_open_tag` on. Every opener PHP has taken but the ASP tags
    /// (`<%`), which PHP 5 read under `asp_tags` and nothing reads here.
    #[default]
    Any,
    /// `<?php`, `<?=` and a bare `<?`: PHP 7 and later with
    /// `short_open_tag` on, which it is wherever no php.ini turns it off.
    Short,
    /// `<?php`, `<?=` and the script element: PHP 5 with `short_open_tag`
    /// off.
    Script,
    /// `<?php` and `<?=` only: PHP 7 and later with `short_open_tag` off.
    Real,
}

impl Tags {
    /// Whether a bare `<?` opens PHP.
    const fn short(self) -> bool {
        matches!(self, Tags::Any | Tags::Short)
    }

    /// Whether `<script language="php">` opens PHP.
    const fn script(self) -> bool {
        matches!(self, Tags::Any | Tags::Script)
    }
}

/// What the reading of the interpolations in the text's literals leaves
/// behind.
#[derive(Debug, Default)]
struct Braces {
    /// An interpolation was opened and no end found for it
    /// ([`scan_quoted`]).
    cut: bool,
    /// An interpolation that opens before here is not searched for its
    /// end: the last search that found none has to be paid for first
    /// ([`FAILED_SEARCH_SHARE`]).
    quiet_until: usize,
}

/// Where the lexer goes on, and in what.
enum Step {
    Code(usize),
    Markup(usize),
    /// The rest of the text is taken.
    End,
}

/// The text being lexed and what the walk carries along.
struct Lexer<'a> {
    b: &'a [u8],
    out: Lexed,
    tags: Tags,
    /// A script element that opens PHP is somewhere in the text.
    may_script: bool,
    /// Inside such an element: `</script>` closes the code as `?>` does.
    script: bool,
    /// Where the region a doubtful opener began starts, while inside one.
    doubt: Option<usize>,
    /// On a line behind a `#[`, which is a comment to PHP 7.
    attribute: bool,
    /// The last search for a tag from markup: where it started, and the
    /// tag it found.
    next_tag: Option<(usize, Option<usize>)>,
    braces: Braces,
}

/* ===== the lexer ===== */

/**
The tokens of `text`, a `&str` or the bytes of a file that may not be
UTF-8, read with every opener PHP has taken ([`Tags::Any`]). Never fails
and never panics, whatever the input.

```
use minilex::Kind;
use minilex::php::lex;

let src = "<p><?= $a ?></p>";
let kinds: Vec<Kind> = lex(src).tokens.iter().map(|t| t.kind).collect();
assert_eq!(kinds, [Kind::Markup, Kind::OpenTag, Kind::Whitespace, Kind::Variable,
                   Kind::Whitespace, Kind::CloseTag, Kind::Markup]);
```
*/
pub fn lex(text: impl AsRef<[u8]>) -> Lexed {
    lex_as(text, Tags::Any)
}

/// [`lex`] with the openers named: see [`Tags`].
pub fn lex_as(text: impl AsRef<[u8]>, tags: Tags) -> Lexed {
    let b = text.as_ref();
    if b.is_empty() {
        return Lexed::default();
    }
    if Lexed::too_long(b.len()) {
        return Lexed::unaddressable();
    }
    let may_script = has_script_tag(b);
    let mut lexer = Lexer {
        b,
        out: Lexed::default(),
        tags,
        may_script,
        script: false,
        doubt: None,
        attribute: false,
        next_tag: None,
        braces: Braces::default(),
    };
    lexer.out.reserve(b.len() / BYTES_PER_TOKEN);
    lexer.out.tagless = !may_script && find(b, 0, OPEN_TAG).is_none();
    lexer.run()
}

/// Whether the text opens PHP with `<script language="php">` anywhere.
pub fn has_script_tag(text: impl AsRef<[u8]>) -> bool {
    find_script_open(text.as_ref(), 0).is_some()
}

impl Lexer<'_> {
    fn run(mut self) -> Lexed {
        let end = self.b.len();
        let mut in_php = self.out.tagless;
        let mut at = 0;
        while at < end {
            let first = self.out.tokens.len();
            let step = if in_php { self.code(at) } else { self.markup(at) };
            if self.attribute {
                self.behind_attribute(first);
            }
            match step {
                Step::Code(next) => (at, in_php) = (next, true),
                Step::Markup(next) => (at, in_php) = (next, false),
                Step::End => break,
            }
        }
        self.settle(end);
        self.out
    }

    /// Markup from `i` to the next opener, and the opener.
    fn markup(&mut self, i: usize) -> Step {
        let b = self.b;
        let n = b.len();
        /* The script element only matters if it comes before the next
           tag, so that is as far as it is looked for, and not at all in
           a text that has none. Searched to the end of the text on every
           return to markup, a template of twenty thousand `?>...<?php`
           transitions takes minutes. A tag holds no `<`, so one that
           starts before the `<?` also ends before it. */
        let tag = self.tag_from(i);
        let script = match self.may_script && self.tags.script() {
            true => find_script_open(&b[..tag.unwrap_or(n)], i),
            false => None,
        };
        let Some(open) = script.map(|(at, _)| at).or(tag) else {
            self.out.push(Kind::Markup, i, n);
            return Step::End;
        };
        if open > i {
            self.out.push(Kind::Markup, i, open);
        }
        if let Some((_, len)) = script {
            self.out.push(Kind::OpenTag, open, open + len);
            self.script = true;
            self.doubt = Some(open + len);
            return Step::Code(open + len);
        }
        let len = real_open_len(b, open).unwrap_or(OPEN_TAG.len());
        self.out.push(Kind::OpenTag, open, open + len);
        if len == OPEN_TAG.len() {
            self.doubt = Some(open + len);
        }
        Step::Code(open + len)
    }

    /**
    Where the next tag this reading takes starts, at or after `i`. The
    answer is kept until the walk has passed it: a script element that
    comes first leaves the tag where it was, and looked for again behind
    each of them, a text of many script elements and no `<?` costs its
    whole length at every one.
    */
    fn tag_from(&mut self, i: usize) -> Option<usize> {
        if let Some((from, found)) = self.next_tag
            && from <= i
            && found.is_none_or(|at| at >= i)
        {
            return found;
        }
        let found = match self.tags.short() {
            true => find(self.b, i, OPEN_TAG),
            false => find_real_open(self.b, i, self.b.len()).map(|(at, _)| at),
        };
        self.next_tag = Some((i, found));
        found
    }

    /// The one token of code at `i`.
    fn code(&mut self, i: usize) -> Step {
        let b = self.b;
        let n = b.len();
        let c = b[i];
        let rest = &b[i..];
        if c.is_ascii_whitespace() {
            let (kind, end) = whitespace(b, i);
            self.out.push(kind, i, end);
            return Step::Code(end);
        }
        if IS_PLAIN_OP[c as usize] {
            let end = i + operator_len(rest).max(1);
            self.out.push(Kind::Punct, i, end);
            return Step::Code(end);
        }
        if rest.starts_with(CLOSE_TAG) {
            return self.close(i, CLOSE_TAG.len());
        }
        if c == b'<'
            && self.tags.script()
            && let Some(len) = script_close_len(rest)
        {
            if self.script {
                return self.close(i, len);
            }
            /* PHP 5 left the code at a `</script>` whatever had opened
               it, as at a `?>`. Behind a tag that every host takes, the
               text is read on as the later versions read it, and what
               follows has a second reading. */
            self.out.split = true;
        }
        if rest.starts_with(BLOCK_OPEN) {
            let end = block_comment_end(b, i).unwrap_or_else(|| {
                self.out.unterminated = true;
                n
            });
            self.out.push(Kind::BlockComment, i, end);
            return Step::Code(end);
        }
        if rest.starts_with(LINE_COMMENT) || (c == b'#' && !rest.starts_with(ATTRIBUTE)) {
            let end = line_comment_end(b, i).max(i + 1);
            self.out.push(Kind::LineComment, i, end);
            return Step::Code(end);
        }
        /* `b'...'`, `B"..."`, `b<<<X`: PHP's binary-string prefix, which
           means nothing (strings are bytes already) and belongs to the
           literal. Read as the name it looks like, it stands in front of
           the string for every reader of the tokens, and `b'sys' . b'tem'`
           is no longer two strings joined. A token of white space: the
           literal keeps starting at its quote, and no reader looks at
           space. A name that ends in `b` never gets here, being lexed
           whole below. */
        if matches!(c, b'b' | b'B')
            && (matches!(b.get(i + 1), Some(b'\'' | b'"')) || b[i + 1..].starts_with(HEREDOC))
        {
            self.out.push(Kind::Whitespace, i, i + 1);
            return Step::Code(i + 1);
        }
        if let Some(kind) = quote_kind(c) {
            let end = quoted_end(b, i, c, &mut self.braces).unwrap_or_else(|| {
                self.out.unterminated = true;
                n
            });
            self.out.unterminated |= mem::take(&mut self.braces.cut);
            self.out.push(kind, i, end);
            return Step::Code(end);
        }
        /* `<<<` opens a heredoc anywhere but in a git conflict marker.
           `<<<<<<< HEAD` is a parse error to PHP, and read as a heredoc
           whose label never comes it would swallow the rest of a file
           left in mid-merge as one string. Nothing wider is refused: a
           `<` before the `<<<` is a shift by a heredoc (`1<<<<<X`), which
           PHP runs. */
        if rest.starts_with(HEREDOC)
            && !in_conflict_marker(b, i)
            && let Some((end, nowdoc)) = heredoc_end(b, i, 0, &mut self.braces)
        {
            self.out.unterminated |= end >= n || mem::take(&mut self.braces.cut);
            let end = end.max(i + HEREDOC.len());
            self.out.push(if nowdoc { Kind::Nowdoc } else { Kind::Heredoc }, i, end);
            return Step::Code(end);
        }
        if c == b'$' && b.get(i + 1).is_some_and(|&d| is_ident_start(d)) {
            let end = ident_end(b, i + 2);
            self.out.push(Kind::Variable, i, end);
            return Step::Code(end);
        }
        if is_ident_start(c) || (c == b'\\' && b.get(i + 1).is_some_and(|&d| is_ident_start(d))) {
            return self.name(i);
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let end = number_end(b, i).max(i + 1);
            self.out.push(Kind::Number, i, end);
            return Step::Code(end);
        }
        let len = match operator_len(rest) {
            0 if c == b'#' => {
                self.attribute = true;
                ATTRIBUTE.len()
            }
            0 if IS_PUNCT1[c as usize] => 1,
            len => len,
        };
        if len > 0 {
            self.out.push(Kind::Punct, i, i + len);
            return Step::Code(i + len);
        }
        /* anything else: one byte, counted. A byte past ASCII is part of
           a name, so what gets here is a control character, and a token
           never ends inside a character. */
        self.out.push(Kind::Unknown, i, i + 1);
        self.out.unknown += 1;
        Step::Code(i + 1)
    }

    /**
    The token at index `first` stands on a line behind a `#[`. PHP 8 reads
    that line as code, and so does the lexer; to PHP 7 it is a comment to
    the line's end or a `?>`. The two meet again at that end unless a
    token of the line runs past it (a block comment, a string, a heredoc)
    or holds a `?>`: PHP 7 then runs what such a token covers, and the
    text is `split`.
    */
    fn behind_attribute(&mut self, first: usize) {
        let Some(token) = self.out.tokens.get(first) else { return };
        let text = token.of(self.b);
        match token.kind {
            Kind::Newline | Kind::CloseTag | Kind::Markup | Kind::OpenTag => self.attribute = false,
            _ if line_break(text, 0) < text.len() || find(text, 0, CLOSE_TAG).is_some() => {
                self.out.split = true;
                self.attribute = false;
            }
            _ => {}
        }
    }

    /// The closing tag of `len` bytes at `i`: markup follows.
    fn close(&mut self, i: usize, len: usize) -> Step {
        self.settle(i);
        self.out.push(Kind::CloseTag, i, i + len);
        self.script = false;
        Step::Markup(i + len)
    }

    /// The name at `i`, its namespace separators included; and if it is
    /// the halt, all that follows it.
    fn name(&mut self, i: usize) -> Step {
        let b = self.b;
        let n = b.len();
        let mut end = i + 1;
        loop {
            end = ident_end(b, end);
            if b.get(end) == Some(&b'\\') && b.get(end + 1).is_some_and(|&d| is_ident_start(d)) {
                end += 1;
                continue;
            }
            break;
        }
        let halted = b[i..end].eq_ignore_ascii_case(HALT) && !self.after_arrow();
        self.out.push(Kind::Ident, i, end);
        let Some(stop) = halted.then(|| halt_end(b, end)).flatten() else {
            return Step::Code(end);
        };
        /* Behind a real tag the tail is data on every host, and a tag
           spelled there is no second reading. A halt in a region that a
           doubtful opener began is one only where that opener is taken:
           elsewhere it is markup, and a real tag behind it runs. */
        self.settle(n);
        /* the call's own tokens keep their kinds; what follows the
           statement is one token to the end of the text */
        let mut k = end;
        while k < stop {
            if b[k].is_ascii_whitespace() {
                let space = space_end(b, k).min(stop);
                self.out.push(Kind::Whitespace, k, space);
                k = space;
            } else if b[k..stop].starts_with(CLOSE_TAG) {
                self.out.push(Kind::CloseTag, k, k + CLOSE_TAG.len());
                k += CLOSE_TAG.len();
            } else if b[k..stop].starts_with(BLOCK_OPEN) {
                let end = block_comment_end(b, k).unwrap_or(stop);
                self.out.push(Kind::BlockComment, k, end);
                k = end;
            } else if b[k..stop].starts_with(LINE_COMMENT) || b[k] == b'#' {
                let end = line_comment_end(b, k);
                self.out.push(Kind::LineComment, k, end);
                k = end;
            } else {
                self.out.push(Kind::Punct, k, k + 1);
                k += 1;
            }
        }
        if stop < n {
            self.out.push(Kind::Dead, stop, n);
        }
        Step::End
    }

    /**
    Whether the token about to be lexed follows `->` or `?->`. PHP reads
    any label there as a member's name, so `$n?->__halt_compiler();` calls
    a method (on null: nothing) and the file runs on. White space and
    line ends may separate the two; a comment between them is a parse
    error in PHP, and is stepped over here so that such a file is read as
    code and not as a tail. `::` is not among them: PHP refuses the
    keyword after it.
    */
    fn after_arrow(&self) -> bool {
        self.out
            .tokens
            .iter()
            .rev()
            .find(|t| !t.kind.is_space() && !matches!(t.kind, Kind::BlockComment | Kind::LineComment))
            .is_some_and(|t| t.kind == Kind::Punct && t.of(self.b).ends_with(ARROW))
    }

    /**
    A doubtful region ends at `end`: the text is `split` when an opener
    lies inside it that a host without this region's opener takes. That
    is any `<?` inside a script element (the real ones everywhere, the
    bare one on PHP 7 with short tags), and behind a bare `<?` a real tag
    or a script element.
    */
    fn settle(&mut self, end: usize) {
        let Some(from) = self.doubt.take() else { return };
        if self.out.split {
            return;
        }
        let region = &self.b[..end];
        self.out.split = match self.script {
            true => find(region, from, OPEN_TAG).is_some(),
            false => {
                find_real_open(self.b, from, end).is_some()
                    || (self.may_script && find_script_open(region, from).is_some())
            }
        };
    }
}

/* ===== tags ===== */

/**
The length of a `<script language="php">` opener at `at`, or `None`. Case
does not matter anywhere in it and the quotes are optional;
`type="text/php"` is not accepted, since PHP never took that spelling.
*/
fn script_open_len(b: &[u8], at: usize) -> Option<usize> {
    let rest = b.get(at..)?;
    if !starts_with_ignore_case(rest, SCRIPT_OPEN) {
        return None;
    }
    let attr = space_end(rest, SCRIPT_OPEN.len());
    if attr == SCRIPT_OPEN.len() || !starts_with_ignore_case(&rest[attr..], SCRIPT_ATTR) {
        return None;
    }
    let mut i = space_end(rest, attr + SCRIPT_ATTR.len());
    if rest.get(i) != Some(&b'=') {
        return None;
    }
    i = space_end(rest, i + 1);
    let quote = rest.get(i).copied().filter(|q| matches!(q, b'"' | b'\''));
    if quote.is_some() {
        i += 1;
    }
    if !starts_with_ignore_case(&rest[i..], OPEN_PHP) {
        return None;
    }
    i += OPEN_PHP.len();
    if let Some(q) = quote {
        if rest.get(i) != Some(&q) {
            return None;
        }
        i += 1;
    }
    i = space_end(rest, i);
    (rest.get(i) == Some(&b'>')).then_some(i + 1)
}

/// The length of the `</script>` that `rest` starts with, in any case
/// and with white space before its `>`, as PHP 5 took it; or `None`.
fn script_close_len(rest: &[u8]) -> Option<usize> {
    if !starts_with_ignore_case(rest, SCRIPT_CLOSE) {
        return None;
    }
    let end = space_end(rest, SCRIPT_CLOSE.len());
    (rest.get(end) == Some(&b'>')).then_some(end + 1)
}

/// The first script opener at or after `from`: where, and how long.
fn find_script_open(b: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while let Some(at) = find_byte(b, i, b'<') {
        if let Some(len) = script_open_len(b, at) {
            return Some((at, len));
        }
        i = at + 1;
    }
    None
}

/**
The length of the opening tag at `at` (a `<?`) when it opens PHP on every
host: `<?=`, or `<?php` in any case before a space, a tab, a line end or
the end of the text. `<?phpx` is the short tag and a name, and so is
`<?php` before a form feed, which is white space to much else and not to
PHP here.
*/
fn real_open_len(b: &[u8], at: usize) -> Option<usize> {
    let rest = &b[at + OPEN_TAG.len()..];
    if rest.first() == Some(&b'=') {
        return Some(OPEN_TAG.len() + 1);
    }
    let long = starts_with_ignore_case(rest, OPEN_PHP)
        && rest.get(OPEN_PHP.len()).is_none_or(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r'));
    long.then_some(OPEN_TAG.len() + OPEN_PHP.len())
}

/// The first real opening tag that starts in `from..to`: where, and how
/// long.
fn find_real_open(b: &[u8], from: usize, to: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while let Some(at) = find(&b[..to], i, OPEN_TAG) {
        if let Some(len) = real_open_len(b, at) {
            return Some((at, len));
        }
        i = at + OPEN_TAG.len();
    }
    None
}

/**
Whether the `<<<` at `at` lies in a git conflict marker: seven `<` at the
start of a line, with white space or the text's end behind them. PHP
reads those as two shifts and a heredoc's opener, which no expression
is, so no file that runs is read differently for this.
*/
fn in_conflict_marker(b: &[u8], at: usize) -> bool {
    let marker = |start: usize| {
        start.checked_sub(1).is_none_or(|before| matches!(b[before], b'\n' | b'\r'))
            && b[start..].starts_with(CONFLICT)
            && b.get(start + CONFLICT.len()).is_none_or(u8::is_ascii_whitespace)
    };
    // the marker's last `<<<` starts this far into it
    let reach = CONFLICT.len() - HEREDOC.len();
    (at.saturating_sub(reach)..=at).any(marker)
}

/* ===== comments and the halt ===== */

/**
Where a `//` or `#` comment ends: at the line's end (`\n` or `\r`; PHP
takes either, and a file written with bare carriage returns is otherwise
one comment from its first `//`) or at the `?>` that leaves the code. What
ends it is not part of it.
*/
fn line_comment_end(b: &[u8], from: usize) -> usize {
    /* One search for whichever comes first. The line's end looked up
       before the `?>` costs the rest of the line at every comment, and a
       text of one line that closes each comment with a `?>` is read in
       quadratic time; a `?>` looked for past the line's end is the same
       in a file with many comments and no closing tag, which is how
       most code is written. */
    let mut at = from;
    while let Some(found) = b.get(at..).and_then(|rest| memchr3(b'\n', b'\r', b'?', rest)) {
        at += found;
        if b[at] != b'?' || b.get(at + 1) == Some(&b'>') {
            return at;
        }
        at += 1;
    }
    b.len()
}

/**
The end of a `__halt_compiler` statement whose name ends at `from`: the
call's `()`, then `;` or a closing tag, with white space and comments
anywhere between, as between any tokens. PHP takes the halt only in that
form (the bare name is a constant looked up), so anything else is `None`
and the name stays a name.
*/
fn halt_end(b: &[u8], from: usize) -> Option<usize> {
    let open = blank_end(b, from);
    if b.get(open) != Some(&b'(') {
        return None;
    }
    let close = blank_end(b, open + 1);
    if b.get(close) != Some(&b')') {
        return None;
    }
    let end = blank_end(b, close + 1);
    match b.get(end) {
        Some(b';') => Some(end + 1),
        Some(b'?') if b.get(end + 1) == Some(&b'>') => Some(end + CLOSE_TAG.len()),
        _ => None,
    }
}

/// Past the white space and the comments from `from` on: what may stand
/// between two tokens. A block comment that never closes is not passed.
fn blank_end(b: &[u8], from: usize) -> usize {
    let mut at = from;
    loop {
        at = space_end(b, at);
        let rest = &b[at..];
        at = if rest.starts_with(BLOCK_OPEN) {
            let Some(end) = block_comment_end(b, at) else { return at };
            end
        } else if rest.starts_with(LINE_COMMENT) || rest.starts_with(b"#") {
            line_comment_end(b, at)
        } else {
            return at;
        };
    }
}

/* ===== strings ===== */

/// What the quote `c` opens.
const fn quote_kind(c: u8) -> Option<Kind> {
    match c {
        b'\'' => Some(Kind::SingleQuoted),
        b'"' => Some(Kind::DoubleQuoted),
        b'`' => Some(Kind::Backtick),
        _ => None,
    }
}

/// Whether an interpolation's braces open at `at`: `{$` or `${`.
fn opens_braces(b: &[u8], at: usize) -> Option<usize> {
    match (b.get(at), b.get(at + 1)) {
        (Some(b'{'), Some(b'$')) => Some(at),
        (Some(b'$'), Some(b'{')) => Some(at + 1),
        _ => None,
    }
}

/**
A heredoc or nowdoc opened at `at` (`<<<`): where it ends, just past its
closing label, and whether it is a nowdoc. `None` when `<<<` is not
followed by a label and a line end, in which case it opens nothing.

The closing label is the first thing on a line, indented or not (PHP
7.3); what follows it (`;`, `,`, `)`) is code again. A body that never
closes runs to the end of the text, which is the safe direction: more of
a file counted as a literal hides nothing from a reader of the code,
because a literal is not where code runs.
*/
fn heredoc_end(b: &[u8], at: usize, nested: u32, braces: &mut Braces) -> Option<(usize, bool)> {
    let n = b.len();
    let mut k = at + HEREDOC.len();
    while matches!(b.get(k), Some(b' ' | b'\t')) {
        k += 1;
    }
    let quote = b.get(k).copied().filter(|q| matches!(q, b'\'' | b'"'));
    if quote.is_some() {
        k += 1;
    }
    /* a label is spelled as a name is, bytes past 0x7f included (`<<<é`
       opens a heredoc), and so is the test below that the closing label
       is not the start of a longer name (`EOTé` is not `EOT`) */
    let label_end = ident_end(b, k);
    if label_end == k {
        return None;
    }
    let label = &b[k..label_end];
    k = label_end;
    if let Some(q) = quote {
        if b.get(k) != Some(&q) {
            return None;
        }
        k += 1;
    }
    /* the line ends as PHP's do, here and in the body: at `\n`, at `\r\n`
       or at a bare `\r`. Taking `\n` alone, `<<<X\r` opens nothing and its
       body is lexed as code, and a closing label behind a `\r` is missed,
       so the string runs on over the code that follows it. */
    k += match (b.get(k), b.get(k + 1)) {
        (Some(b'\r'), Some(b'\n')) => 2,
        (Some(b'\r' | b'\n'), _) => 1,
        _ => return None,
    };
    let nowdoc = quote == Some(b'\'');
    let mut pos = k;
    /* Where the interpolation opened last ends. A heredoc's `{$...}` and
       `${...}` are code, and a line of that code is not the closing label
       whatever it spells: PHP reads `EOT` alone on a line inside one as a
       constant, and the body runs on. Ending the body there leaves the
       rest of it to be lexed as code, where a comment opener swallows
       the statements after the real label. */
    let mut inside = 0usize;
    while pos <= n {
        let eol = line_break(b, pos);
        if pos >= inside {
            let line = &b[pos..eol];
            let indent = line.iter().take_while(|&&c| c == b' ' || c == b'\t').count();
            let closes = line[indent..].starts_with(label)
                && !line.get(indent + label.len()).is_some_and(|&c| is_ident_char(c));
            if closes {
                return Some((pos + indent + label.len(), nowdoc));
            }
        }
        if !nowdoc {
            let mut j = pos.max(inside);
            while j < eol {
                if b[j] == b'\\' {
                    j += 2;
                    continue;
                }
                let Some(open) = opens_braces(b, j) else {
                    j += 1;
                    continue;
                };
                match interpolation_end(b, open, nested, braces) {
                    Some(end) => (inside, j) = (end, end),
                    // inside an interpolation there is no reading on
                    None if nested > 0 => return Some((n, nowdoc)),
                    None => j += 1,
                }
            }
        }
        if eol >= n {
            break;
        }
        pos = eol + 1;
    }
    Some((n, nowdoc))
}

/**
Past a quoted literal opened at `from` with the quote `q`, backslash
escapes honoured. Taking every backslash to escape the next byte is exact
for where the literal ends in every quote style (`\'` and `\\` are the
only escapes single quotes know, and both are two bytes). `None` when the
literal never closes.

A double-quoted or backtick literal interpolates, and its `{$...}` and
`${...}` are code, quotes included: `"{$row["name"]}"` is one string, and
so is `"{${system($_GET["c"])}}"`, the trick that runs a call inside a
string.
*/
fn quoted_end(b: &[u8], from: usize, q: u8, braces: &mut Braces) -> Option<usize> {
    scan_quoted(b, from, q, q != b'\'', 0, braces)
}

/**
The scan every quote style shares; `interpolates` reads `{$...}` and
`${...}` as code. `braces.cut` is set when an interpolation was opened and no end
found for it ([`braced_code_end`]): the literal is then read on as plain
text, and where it ends is a guess. A quote inside the code the scan
could not follow ends it early, and string and code are out of step from
there on.

`nested` is how many interpolations the literal stands inside. One that
stands in the text itself (0) is read on as plain text behind an
interpolation that has no end; one inside an interpolation has no end
itself then, and with it the interpolations around it have none.
*/
fn scan_quoted(
    b: &[u8],
    from: usize,
    q: u8,
    interpolates: bool,
    nested: u32,
    braces: &mut Braces,
) -> Option<usize> {
    let mut i = from + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            c if c == q => return Some(i + 1),
            b'{' | b'$' if interpolates => match opens_braces(b, i) {
                Some(open) => match interpolation_end(b, open, nested, braces) {
                    Some(end) => i = end,
                    None if nested > 0 => return None,
                    None => i += 1,
                },
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    None
}

/**
Where the interpolation whose `{` is at `open` ends, for a literal that
stands inside `nested` others: [`braced_code_end`] for one in the text
itself, each with a window of its own; inside an interpolation the rest
of the window that one was given, and nothing past [`MAX_NESTING`].

`None` where it has no end, and `braces.cut` is set. In the text itself
a search that found none is paid for before the next is made: the
openers in the bytes behind it, one byte for every
[`FAILED_SEARCH_SHARE`] the search read, are given no search at all and
read as plain text. The literal's extent is a guess from the first of
them on, which `cut` has said already, and a text made of openers costs
a few readings of its length where it cost a window from each.
*/
fn interpolation_end(b: &[u8], open: usize, nested: u32, braces: &mut Braces) -> Option<usize> {
    let end = match nested {
        0 if open < braces.quiet_until => None,
        0 => {
            let window = &b[..b.len().min(open.saturating_add(MAX_INTERPOLATION))];
            let mut read = open;
            let end = braces_end(window, open, 1, &mut read);
            if end.is_none() {
                braces.quiet_until = open + (read - open) / FAILED_SEARCH_SHARE;
            }
            end
        }
        1..MAX_NESTING => braces_end(b, open, nested + 1, &mut 0),
        _ => None,
    };
    braces.cut |= end.is_none();
    end
}

/**
Just past the `}` that closes the `{` at `open`, what lies between read as
code: nested braces counted, literals and comments stepped over whole,
line ends crossed. This is how far an interpolation (`{$...}`, `${...}`)
reaches in a double-quoted string, a backtick string or a heredoc.

`None` when `open` is no `{`, when nothing closes it within a kilobyte, or
when a `;` comes first: an interpolated expression never holds a
statement, and a `{$` in a string that is not PHP at all (a cache of
source code as JSON, say) must not be followed to the end of the file
from each of the thousands of places it occurs.

The inside of an interpolation is code to PHP in full: `"{$a[` newline
`'"']}"` and `"{$a[/*"*/0]}"` are each one literal, and a scan that stops
at a line end or takes the quote in the comment for a string ends the
literal at a quote inside the code. A string in there interpolates in
turn (`"{$a["{$b["x"]}"]}"`) and a heredoc has its body, down to the
closing label; each is read as what it is, inside the same kilobyte, and
one whose end is not found there leaves the whole interpolation without
one.
*/
pub fn braced_code_end(b: &[u8], open: usize) -> Option<usize> {
    if b.get(open) != Some(&b'{') {
        return None;
    }
    let b = &b[..b.len().min(open.saturating_add(MAX_INTERPOLATION))];
    braces_end(b, open, 1, &mut 0)
}

/**
[`braced_code_end`] in the window `b` ends with, for the `{` at `open`,
which stands `nested` interpolations deep (1 for one in a literal of the
text itself). `read` is left at how far the search read when it found no
end: at the `;` that ended it, and at the window's end otherwise.
*/
fn braces_end(b: &[u8], open: usize, nested: u32, read: &mut usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    *read = b.len();
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            /* a string inside the expression is PHP's in full: one that
               interpolates is read through its own `{$...}`, or its
               quotes and braces are counted where PHP has text. One
               whose end is not found ends the search here, so no later
               opener of it is tried again from this one. */
            q @ (b'\'' | b'"' | b'`') => {
                i = scan_quoted(b, i, q, q != b'\'', nested, &mut Braces::default())?;
                continue;
            }
            /* and so is a heredoc, whose body holds what it likes down
               to its label; one that does not close inside the window
               is not followed */
            b'<' if b[i..].starts_with(HEREDOC) => {
                let mut inner = Braces::default();
                if let Some((end, _)) = heredoc_end(b, i, nested, &mut inner) {
                    if inner.cut || end >= b.len() {
                        return None;
                    }
                    i = end;
                    continue;
                }
            }
            // a comment is code's too, and a quote inside one opens nothing
            b'/' if b[i..].starts_with(BLOCK_OPEN) => {
                i = find(b, i + BLOCK_OPEN.len(), BLOCK_CLOSE)? + BLOCK_CLOSE.len();
                continue;
            }
            /* `#[` is an attribute here as it is in the text: one stands
               before a closure passed as an argument */
            b'#' | b'/' if b[i..].starts_with(LINE_COMMENT) || (b[i] == b'#' && !b[i..].starts_with(ATTRIBUTE)) => {
                i = line_break(b, i);
                continue;
            }
            /* a statement's end: give the literal back to plain reading
               before a stray `{$` swallows a file */
            b';' => {
                *read = i;
                return None;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/* ===== numbers and operators ===== */

/**
Where the number at `from` ends, by PHP's own patterns: `0x..`, `0b..`,
`0o..` or digits, a fraction and an exponent. A `_` stands only between
two digits, so `1__0` and `1_` end at the `1`, and `0x` with no digit is
a `0` and a name. A point behind digits is the number's with or without
digits behind it: `1.` and `1.e3` are one number each, and `1...2` is
`1.`, `.` and `.2`.
*/
fn number_end(b: &[u8], from: usize) -> usize {
    // digits of one sort, single `_` between them; `from` when there are none
    let digits = |from: usize, digit: fn(u8) -> bool| {
        let mut end = from;
        while b.get(end).is_some_and(|&d| digit(d))
            || (end > from && b.get(end) == Some(&b'_') && b.get(end + 1).is_some_and(|&d| digit(d)))
        {
            end += 1;
        }
        end
    };
    if b[from] == b'0'
        && let Some(&radix) = b.get(from + 1)
        && matches!(radix, b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
    {
        /* each radix takes its own digits: with one test for all three,
           `0b1a` is one number that has no value */
        let digit: fn(u8) -> bool = match radix {
            b'x' | b'X' => |d| d.is_ascii_hexdigit(),
            b'b' | b'B' => |d| matches!(d, b'0' | b'1'),
            _ => |d| matches!(d, b'0'..=b'7'),
        };
        let end = digits(from + 2, digit);
        if end > from + 2 {
            return end;
        }
    }
    let decimal: fn(u8) -> bool = |d| d.is_ascii_digit();
    let mut end = digits(from, decimal);
    if b.get(end) == Some(&b'.') {
        let fraction = digits(end + 1, decimal);
        if fraction > end + 1 || end > from {
            end = fraction;
        }
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let mut k = end + 1;
        if matches!(b.get(k), Some(b'+' | b'-')) {
            k += 1;
        }
        let exponent = digits(k, decimal);
        if exponent > k {
            end = exponent;
        }
    }
    end
}

/**
The length of the two- or three-byte operator at the start of `b`, or 0.
Longest first, so `===` is taken before `==` before `=`. Decided by the
first bytes: trying every operator of a list in turn costs dozens of
comparisons at each punctuation token.
*/
fn operator_len(b: &[u8]) -> usize {
    let at = |k: usize| b.get(k).copied().unwrap_or(0);
    match (at(0), at(1), at(2)) {
        (b'=', b'=', b'=') | (b'!', b'=', b'=') | (b'<', b'=', b'>') | (b'*', b'*', b'=')
        | (b'.', b'.', b'.') | (b'<', b'<', b'=') | (b'>', b'>', b'=') | (b'?', b'?', b'=')
        | (b'?', b'-', b'>') => 3,
        (b'-', b'>' | b'-' | b'=', _) | (b'=', b'>' | b'=', _) | (b':', b':', _)
        | (b'+', b'+' | b'=', _) | (b'!', b'=', _) | (b'<', b'>' | b'=' | b'<', _)
        | (b'>', b'=' | b'>', _) | (b'&', b'&' | b'=', _) | (b'|', b'|' | b'=', _)
        | (b'?', b'?', _) | (b'*', b'=' | b'*', _) | (b'/' | b'.' | b'%' | b'^', b'=', _) => 2,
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
    use crate::token::Token;

    /// Every reading there is, one per host.
    const HOSTS: [Tags; 4] = [Tags::Any, Tags::Short, Tags::Script, Tags::Real];

    fn kinds(text: &str) -> Vec<(Kind, &str)> {
        lex(text).tokens.iter().map(|t| (t.kind, t.text(text))).collect()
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
                "{t:?} splits a char"
            );
            at = t.end as usize;
        }
        assert_eq!(at, text.len(), "tokens stop short of the end of {text:?}");
        v
    }

    /// Bytes as text, a character per byte.
    fn latin1(bytes: &[u8]) -> String {
        bytes.iter().map(|&b| char::from(b)).collect()
    }

    /// `{$...}` and `${...}` in an interpolating string are code, quotes
    /// and all; a single-quoted string interpolates nothing.
    #[test]
    fn braces_in_an_interpolating_string_are_code() {
        let strings = |text: &'static str| -> Vec<&'static str> {
            kinds(text).into_iter().filter(|(k, _)| *k == Kind::DoubleQuoted).map(|(_, s)| s).collect()
        };
        assert_eq!(strings(r#"<?php $a = "{$row["name"]} and ${x}";"#), [r#""{$row["name"]} and ${x}""#]);
        assert_eq!(strings(r#"<?php $a = "{${system($_GET["c"])}}";"#), [r#""{${system($_GET["c"])}}""#]);
        assert_eq!(
            strings(r#"<?php $a = "a {$b"; $c = "d";"#),
            [r#""a {$b""#, r#""d""#],
            "an unclosed brace reads on as text"
        );
        let k = kinds(r#"<?php $a = 'x{$y["z"]}';"#);
        assert!(k.contains(&(Kind::SingleQuoted, r#"'x{$y["z"]}'"#)), "{k:?}");
        assert_eq!(braced_code_end(b"{$a} b", 0), Some(4));
        assert_eq!(braced_code_end(b"x{$a}", 0), None, "no brace there");
        assert_eq!(braced_code_end(b"{$a; }", 0), None, "a statement");
    }

    /// Every `{$` looks ahead a bounded window, not to the end of the
    /// text: a one-line cache holding PHP source has thousands of them in
    /// strings that never close where the lexer thinks.
    #[test]
    fn interpolation_lookahead_is_bounded() {
        let text = format!("<?php $a = \"{}", "{$\"x".repeat(200_000));
        let t0 = Instant::now();
        let v = lex(&text);
        assert!(!v.tokens.is_empty());
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    }

    /**
    Texts made to cost the rest of the text at every token: each is read
    in one pass. At this size the quadratic reading of each took minutes
    in a build like the tests', and the one pass a fraction of a second.
    */
    #[test]
    fn hostile_input_is_linear() {
        for (head, unit) in [
            // a line comment closed by `?>`, all on one line (PHP-7)
            ("", "<?php //?>"),
            ("", "<?php #?>"),
            ("<?php ", "// ? ? ?>\n<?php"),
            // script elements with no `<?` behind them (PHP-8)
            ("x", "<script language=php>a</script>"),
            ("x", "<script language=php>a?>"),
            // interpolations that have no end, a window's search from each (P10)
            ("<?php $s = \"", "${"),
            ("<?php $s = \"", "{$a "),
            ("<?php $s = <<<X\n", "{$a "),
            ("<?php ", "\"{$a\"b"),
            ("<?php $s = \"", "{$'{$\"{$`"),
        ] {
            for tags in HOSTS {
                let text = format!("{head}{}", unit.repeat(1_000_000 / unit.len()));
                let t0 = Instant::now();
                let v = lex_as(&text, tags);
                assert_eq!(v.tokens.last().map(|t| t.end as usize), Some(text.len()));
                assert!(t0.elapsed() < Duration::from_secs(5), "{unit:?} {tags:?} took {:?}", t0.elapsed());
            }
        }
    }

    #[test]
    fn the_shapes_that_matter_lex_as_expected() {
        use Kind as K;
        assert_eq!(
            kinds("<?php eval($_POST['c']); ?>x"),
            vec![
                (K::OpenTag, "<?php"), (K::Whitespace, " "), (K::Ident, "eval"), (K::Punct, "("),
                (K::Variable, "$_POST"), (K::Punct, "["), (K::SingleQuoted, "'c'"), (K::Punct, "]"),
                (K::Punct, ")"), (K::Punct, ";"), (K::Whitespace, " "), (K::CloseTag, "?>"),
                (K::Markup, "x"),
            ]
        );
        assert_eq!(
            kinds("a<?= $b ?>"),
            vec![
                (K::Markup, "a"), (K::OpenTag, "<?="), (K::Whitespace, " "), (K::Variable, "$b"),
                (K::Whitespace, " "), (K::CloseTag, "?>"),
            ]
        );
        // namespaces, numbers, operators, backticks, attributes
        assert_eq!(
            kinds("<?php \\Foo\\bar(0x1F, 1_000.5e3) === `ls` ?-> #[A] $$x"),
            vec![
                (K::OpenTag, "<?php"), (K::Whitespace, " "), (K::Ident, "\\Foo\\bar"), (K::Punct, "("),
                (K::Number, "0x1F"), (K::Punct, ","), (K::Whitespace, " "), (K::Number, "1_000.5e3"),
                (K::Punct, ")"), (K::Whitespace, " "), (K::Punct, "==="), (K::Whitespace, " "),
                (K::Backtick, "`ls`"), (K::Whitespace, " "), (K::Punct, "?->"), (K::Whitespace, " "),
                (K::Punct, "#["), (K::Ident, "A"), (K::Punct, "]"), (K::Whitespace, " "),
                (K::Punct, "$"), (K::Variable, "$x"),
            ]
        );
        // heredoc and nowdoc are one token each, and `?>` inside them closes nothing
        let h = "<?php $t = <<<TPL\n a ?> /* x\nTPL;\n$u = <<<'N'\n$y\n  N, 1;";
        let k = kinds(h);
        assert!(k.contains(&(K::Heredoc, "<<<TPL\n a ?> /* x\nTPL")), "{k:?}");
        assert!(k.contains(&(K::Nowdoc, "<<<'N'\n$y\n  N")), "{k:?}");
        assert!(!k.iter().any(|(kind, _)| *kind == K::CloseTag));
        // nothing to lex, and bytes that are no text
        assert_eq!(lex(""), Lexed::default());
        let raw = b"<?php $a = '\xff\xfe'; \xe9t\xe9();";
        let v = lex(raw);
        assert_eq!(v.tokens.last().map(|t| t.end as usize), Some(raw.len()));
        assert!(v.tokens.iter().any(|t| t.kind == K::Ident && t.of(raw) == b"\xe9t\xe9"));
        assert_eq!(v.unknown, 0);
    }

    #[test]
    fn a_script_language_php_block_is_code() {
        let t = lex("<html><SCRIPT Language='php'>echo popen($_GET[\"c\"], \"r\");</script><p>x</p>");
        let kinds: Vec<Kind> = t.tokens.iter().map(|k| k.kind).collect();
        assert!(!t.tagless);
        assert_eq!(kinds[0], Kind::Markup);
        assert_eq!(kinds[1], Kind::OpenTag);
        assert!(kinds.contains(&Kind::Variable), "{kinds:?}");
        assert_eq!(*kinds.last().unwrap(), Kind::Markup);
        assert_eq!(kinds.iter().filter(|k| **k == Kind::CloseTag).count(), 1);
        // JavaScript is markup; a `<?` block after it still opens
        let js = "<script language=\"javascript\">var a = 1;</script>";
        let t = lex(format!("{js}<?php echo 1;"));
        let kinds: Vec<Kind> = t.tokens.iter().map(|k| k.kind).collect();
        assert_eq!(kinds[0], Kind::Markup);
        assert_eq!(kinds[1], Kind::OpenTag);
        assert_eq!(t.tokens[1].start as usize, js.len());
        assert!(!has_script_tag("<script type=\"text/php\">") && has_script_tag("<script  language = PHP >"));
        assert!(!has_script_tag("<scriptlanguage=php>") && !has_script_tag("<script language=php"));
        /* the search stops at the next `<?`, and resumes past it: a script
           opener before the next short tag, and one after several */
        let src = "<?php a(); ?>x<script language=php>b();</script>y<?php c(); ?>z\
                   <script language=php>d();</script>";
        let opens: Vec<usize> =
            lex(src).tokens.iter().filter(|k| k.kind == Kind::OpenTag).map(|k| k.start as usize).collect();
        let want: Vec<usize> = ["<?php a", "<script language=php>b", "<?php c", "<script language=php>d"]
            .iter()
            .map(|w| src.find(w).unwrap())
            .collect();
        assert_eq!(opens, want);
    }

    /**
    Where the two tag readings part (as PHP 8.3 runs these with
    `short_open_tag` off and on): `split` is set exactly when a real
    opening tag lies inside a region a doubtful opener began, and the
    `Tags::Real` reading then has the code the first one lexed as a
    comment or a string.
    */
    #[test]
    fn a_real_tag_inside_a_doubtful_region_splits_the_reading() {
        for src in [
            "<script language=\"php\">/*</script>\n<?php system($_GET['c']); /* */ ?>",
            "<? /* ?>\n<?php system($_GET['c']); /* */ ?>",
            "<? /*\n<?PHP\tsystem($_GET['c']);",
            "<script language=php>'</script><?php system($_GET['c']); //'",
            "<? $a = <<<X\n?>\n<?= system($_GET['c']) ?>\nX;\n",
        ] {
            let any = check_partition(src);
            assert!(any.split, "{src:?}");
            let sys = src.find("system").unwrap();
            let is_code =
                |v: &Lexed| v.tokens.iter().any(|t| t.kind == Kind::Ident && t.start as usize == sys);
            assert!(!is_code(&any), "{src:?}");
            let real = lex_as(src, Tags::Real);
            let mut at = 0;
            for t in &real.tokens {
                assert_eq!(t.start as usize, at, "{src:?}");
                at = t.end as usize;
            }
            assert_eq!(at, src.len());
            assert!(!real.split && !real.tagless, "{src:?}");
            let open = src.to_ascii_lowercase().find("<?php").or_else(|| src.find("<?=")).unwrap();
            assert_eq!(real.tokens[0], Token::new(Kind::Markup, 0, open as u32));
            assert_eq!(real.code_regions().first().map(|r| r.0), Some(open), "{src:?}");
            assert!(is_code(&real), "{src:?}");
        }
        /* one reading: the region closes before the real tag, there is no
           real tag, the tag is not one (`<?php` needs white space after
           it), or it lies in the tail of a halt every host reads */
        for src in [
            "<?xml version=\"1.0\"?>\n<?php echo 1;",
            "<? echo 1; ?>\n<?php echo 2; ?>\n<?= $x ?>",
            "<script language=php>echo 1;</script><?php echo 2;",
            "<script language=\"php\">eval($_POST[1]);</script>",
            "<? echo '<?phpinfo'; echo \"<?\"; ?>",
            "<?php echo '<?php '; echo \"<?= \"; ?>",
            "<?php __halt_compiler(); <?php <?= x",
            "<? __halt_compiler(); <?phpx <? x",
        ] {
            assert!(!check_partition(src).split, "{src:?}");
        }
        /* a halt behind a doubtful opener is a halt only where that
           opener opens: on every other host the real tag in its tail
           runs (PHP 8.3 runs both of these, the second with
           `short_open_tag` off) */
        for src in [
            "<script language=\"php\">__halt_compiler();</script><?php system($_GET['c']);",
            "<? __halt_compiler(); <?php system($_GET['c']);",
        ] {
            let any = check_partition(src);
            assert!(any.split && any.tokens.last().is_some_and(|t| t.kind == Kind::Dead), "{src:?}");
            assert!(lex_as(src, Tags::Real).code_view(src).text.contains("system"), "{src:?}");
        }
        /* the first reading stays as it was: a short-tag file whose string
           spells a tag keeps its code as code, which a token cut at the
           tag would turn into a string */
        let src = "<? $x = '<?php '; system($_GET['c']); ?>";
        let any = lex(src);
        assert!(any.split && any.code_view(src).text.contains("system"));
        let sys = src.find("system").unwrap();
        assert!(any.tokens.iter().any(|t| t.kind == Kind::Ident && t.start as usize == sys));
        // with no tag of either kind the text is code under both
        assert!(lex_as("echo 1;", Tags::Real).tagless);
    }

    /**
    The four hosts: the script element and the bare `<?` are each taken
    or not. A region one of them opened that holds the other is read a
    third way by the host that takes only the other, and `split` says so.
    (PHP 8.3 with `short_open_tag` on runs the `system` of the first.)
    */
    #[test]
    fn each_host_has_its_reading() {
        let code = |src: &str, tags: Tags| {
            let v = lex_as(src, tags);
            let mut at = 0;
            for t in &v.tokens {
                assert_eq!(t.start as usize, at, "{src:?} {tags:?}");
                at = t.end as usize;
            }
            assert_eq!(at, src.len());
            v.tokens.iter().any(|t| t.kind == Kind::Ident && t.text(src) == "system")
        };
        // a short tag inside a script element: code on PHP 7 with short tags only
        let src = "<script language=\"php\"> /* </script><? system($_GET[0]); /* */ ?>";
        assert!(lex(src).split);
        assert_eq!(HOSTS.map(|t| code(src, t)), [false, true, false, false]);
        // a script element behind a short tag: code on PHP 5 without short tags only
        let src = "<? /* ?><script language=php>system($_GET[0]); /* */</script>";
        assert!(lex(src).split);
        assert_eq!(HOSTS.map(|t| code(src, t)), [false, false, true, false]);
        // neither inside the other: no reading hides what another runs
        let src = "<? a(); ?><script language=php>system($_GET[0]);</script><? b(); ?>";
        assert!(!lex(src).split);
        assert_eq!(HOSTS.map(|t| code(src, t)), [true, false, true, false]);
        let opens = |tags| lex_as(src, tags).tokens.iter().filter(|t| t.kind == Kind::OpenTag).count();
        assert_eq!(HOSTS.map(opens), [3, 2, 1, 0]);
        /* PHP 5 closed at `</script >` too, and behind any opener: the
           element's own region ends there, and one a tag opened is
           flagged where PHP 5 would have left it */
        let src = "<script language=php>a();</SCRIPT\n>system($_GET[0]);";
        assert_eq!(lex(src).tokens.last().map(|t| t.kind), Some(Kind::Markup));
        let src = "<?php a(); </script > /* <?php system($_GET[0]); /* */";
        assert_eq!(HOSTS.map(|t| lex_as(src, t).split), [true, false, true, false]);
        assert!(!lex("<?php echo '</script>'; $a </ script; ?></script>").split);
    }

    #[test]
    fn a_halted_tail_is_not_code() {
        let t = lex(
            "<?php Phar::mapPhar('x.phar'); __HALT_COMPILER(); ?>\r\n\x00\x01 function \u{393}($n) { eval($n); }",
        );
        let tail = t.tokens.iter().filter(|k| k.kind == Kind::Dead).count();
        assert_eq!(tail, 1, "{:?}", t.tokens);
        let spans = t.comment_spans();
        assert!(spans.iter().any(|&(s, e)| e == t.tokens.last().unwrap().end as usize && s < e), "{spans:?}");
        // the statement needs its parentheses: the bare name is a constant
        let t = lex("<?php echo __HALT_COMPILER; function \u{393}() {}");
        assert!(!t.tokens.iter().any(|k| k.kind == Kind::Dead));
        let t = lex("<?php __HALT_COMPILER ( ) ; data");
        assert!(t.tokens.iter().any(|k| k.kind == Kind::Dead));
        /* the `;` form leaves no closing tag: the code still ends at the
           halt, and the view drops the tail as it drops a comment */
        let src = "<?php f(/* x */ $a); __HALT_COMPILER(); function \u{393}($n) { eval($n); }";
        let t = check_partition(src);
        let halt = src.find("__HALT").unwrap();
        let stmt_end = halt + "__HALT_COMPILER();".len();
        assert_eq!(t.code_regions(), vec![(0, stmt_end)]);
        let cv = t.code_view(src);
        assert!(!cv.text.contains("eval"), "{:?}", cv.text);
        assert_eq!(cv.code, vec![(0, cv.text.len())]);
        assert!(cv.text.ends_with("__HALT_COMPILER();") && cv.text.len() < src.len(), "{:?}", cv.text);
        // comments may stand between the statement's tokens, as between any
        for src in [
            "<?php echo 1; __halt_compiler/**/(/*x*/)/**/; junk /* <?php echo 2;",
            "<?php __halt_compiler() // c\n; junk /*",
            "<?php __halt_compiler # c\n ( ) // ?> junk /*",
        ] {
            let t = check_partition(src);
            let junk = src.find(" junk").unwrap();
            assert_eq!(t.tokens.last().map(|k| (k.kind, k.start as usize)), Some((Kind::Dead, junk)), "{src:?}");
            assert!(!t.unterminated, "{src:?}");
        }
        assert!(!lex("<?php __halt_compiler /* ( ) ;").tokens.iter().any(|k| k.kind == Kind::Dead));
        // the statement ends at its `;`: a `?>` after it is tail too
        let t = lex("<?php __HALT_COMPILER(); ?>\ndata");
        assert_eq!(t.code_regions(), vec![(0, "<?php __HALT_COMPILER();".len())]);
    }

    /**
    After `->` or `?->` PHP reads any label as a member's name, across
    white space and line ends, so `$n?->__halt_compiler();` is a call that
    does nothing and the statements after it run. Read as the halt, the
    rest of the file is dead text to every reader of the code.
    `X::__halt_compiler()` does not parse, so `::` is not among them.
    */
    #[test]
    fn a_member_named_halt_does_not_halt() {
        for src in [
            "<?php $n = null; $n?->__halt_compiler(); system($_GET['c']);",
            "<?php $o->__HALT_COMPILER  (  ) ; system($_GET['c']);",
            "<?php f()?->\n\t__halt_compiler(); system($_GET['c']);",
            "<?php $o->a->__halt_compiler() ?> x <?php system($_GET['c']);",
        ] {
            let t = lex(src);
            assert!(!t.tokens.iter().any(|k| k.kind == Kind::Dead), "{src:?}");
            assert!(t.code_view(src).text.contains("system"), "{src:?}");
        }
        // the statement is still the halt after anything else
        for src in [
            "<?php $a = $b - 1; __halt_compiler(); system($_GET['c']);",
            "<?php $a = $b > 1 ?: 2; __halt_compiler(); system($_GET['c']);",
            "<?php $o->f(); __halt_compiler(); system($_GET['c']);",
        ] {
            let t = lex(src);
            assert!(t.tokens.iter().any(|k| k.kind == Kind::Dead), "{src:?}");
            assert!(!t.code_view(src).text.contains("system"), "{src:?}");
        }
    }

    /// Each radix takes only its own digits: `0b101` ends at an `a`,
    /// `0o17` at an `8`, and the hex spelling keeps every hex digit.
    #[test]
    fn a_number_ends_where_its_radix_does() {
        use Kind as K;
        let k = kinds("<?php 0b101a 0o178 0x1fG 0B1_1");
        let nums: Vec<&str> = k.iter().filter(|(kind, _)| *kind == K::Number).map(|(_, s)| *s).collect();
        assert_eq!(nums, ["0b101", "0o17", "8", "0x1f", "0B1_1"], "{k:?}");
        assert!(k.contains(&(K::Ident, "a")) && k.contains(&(K::Ident, "G")), "{k:?}");
        let k = kinds("<?php .5 + 1.e3 + 2e+ + 3E-2;");
        let nums: Vec<&str> = k.iter().filter(|(kind, _)| *kind == K::Number).map(|(_, s)| *s).collect();
        assert_eq!(nums, [".5", "1.e3", "2", "3E-2"], "{k:?}");
        // as `token_get_all` cuts them: a point behind digits is the number's
        for (src, want) in [
            ("1.", &["1."][..]),
            ("1..2", &["1.", ".2"]),
            ("1...2", &["1.", ".2"]),
            ("1.5.5", &["1.5", ".5"]),
            ("1__0", &["1"]),
            ("1_", &["1"]),
            ("1_000.5_0e1_0", &["1_000.5_0e1_0"]),
            ("0x", &["0"]),
            ("0b2", &["0"]),
            ("0x1_F", &["0x1_F"]),
            ("0x1__F", &["0x1"]),
        ] {
            let text = format!("<?php {src}");
            let k = kinds(&text);
            let nums: Vec<&str> = k.iter().filter(|(kind, _)| *kind == K::Number).map(|(_, s)| *s).collect();
            assert_eq!(nums, want, "{src}: {k:?}");
        }
    }

    /// The comment edges, all in one place: `?>` ends a line comment, a
    /// carriage return ends one, a string is no comment, and `#[` is none
    /// either.
    #[test]
    fn comment_boundaries() {
        use Kind as K;
        let k = kinds("<?php // note ?> <?php eval($x);");
        assert!(k.contains(&(K::LineComment, "// note ")), "{k:?}");
        assert!(k.contains(&(K::Ident, "eval")), "{k:?}");
        let k = kinds("<?php\r// note\r$f=1;");
        assert!(k.contains(&(K::LineComment, "// note")), "{k:?}");
        assert!(k.contains(&(K::Variable, "$f")), "{k:?}");
        let k = kinds("<?php $u = \"http://x/\"; # end");
        assert!(k.contains(&(K::DoubleQuoted, "\"http://x/\"")), "{k:?}");
        assert!(k.contains(&(K::LineComment, "# end")), "{k:?}");
        let k = kinds("<?php #[Attr] function f() {}");
        assert!(!k.iter().any(|(kind, _)| kind.is_comment()), "{k:?}");
        /* to PHP 7 that line is a comment: where a token of it runs past
           the line's end or holds a `?>`, PHP 7 runs what the token
           covers here, and the text has a second reading */
        for src in [
            "<?php\n#[A] /*\nsystem($_GET[0]); #[ */ function f() {}\n",
            "<?php\n#[A('\nsystem($_GET[0]); #[')] function f() {}\n",
            "<?php\n#[A('?>')] function f() {}\n",
        ] {
            assert!(check_partition(src).split, "{src:?}");
        }
        for src in [
            "<?php #[Attr] function f() {}\n/* a\n b */ $a = '\n';",
            "<?php #[A(\n  1,\n)]\nfunction f() {}",
            "<?php #[A] /* c */ fn() => 1 ?>\n<?php /*\n*/",
        ] {
            assert!(!check_partition(src).split, "{src:?}");
        }
        // unterminated: to the end, flagged, never a panic
        let v = check_partition("<?php /* open");
        assert!(v.unterminated);
        let v = check_partition("<?php $s = 'open");
        assert!(v.unterminated);
        assert_eq!(v.tokens.last().unwrap().kind, K::SingleQuoted);
        // `?>` inside a string does not leave the code
        let v = lex("<?php $m = f(); @eval('?>'.$m); system($_GET['c']);");
        assert!(!v.tokens.iter().any(|t| t.kind == K::CloseTag));
        assert_eq!(v.code_regions(), vec![(0, 51)]);
        // and after `?>`, `//` in markup is markup
        let v = lex("<?php $a; ?><a href=\"http://x\">#anchor</a>");
        assert_eq!(v.comment_spans(), vec![]);
        assert_eq!(v.code_regions(), vec![(0, 12)]);
        // text without a tag is code from its first byte
        let v = lex("# a shell comment\necho hi");
        assert!(v.tagless);
        assert_eq!(v.comment_spans(), vec![(0, 17)]);
        assert_eq!(v.code_regions(), vec![(0, 25)]);
    }

    /// An inline block comment between code tokens, and nothing else: not
    /// a comment on its own line, not one at the end of a line, not a
    /// line comment, not one against markup.
    #[test]
    fn inline_comment_trigger_fires_between_code_only() {
        let yes = [
            "<?php eval/**/($x);",
            "<?php eval /* x */ ($x);",
            "<?php a/**//**/b;",
            "<?php $a = 1; /* mid */ $b = 2;",
            "<?php f(/* int */ $a);",
            // a line break beside the comment hides as well as the comment does
            "<?php eval/*x*/\n($_GET[1]);",
            "<?php eval // x\n($_GET[1]);",
            "<?php eval # x\n($_GET[1]);",
            "<?php eval\n/*x*/($_GET[1]);",
            "<?php eval($x); /* trailing */\n$b;",
            "<?php eval($x); // c\n$b;",
        ];
        let no = [
            "<?php\n/* top */\neval($x);",
            "<?php /* first */ eval($x);",
            "<?php eval($x); /* last */",
            "<?php eval($x); // last\n",
            "<a>/* markup */</a><?php $a;",
            "<?php $a; ?>/* markup */<?php $b;",
            "<?php $a /* x */ ?><?php /* y */ $b;",
            "<?php\n  /* indented */\n  $b;",
        ];
        for t in yes {
            assert!(lex(t).has_inline_comment(), "should trigger: {t:?}");
        }
        for t in no {
            assert!(!lex(t).has_inline_comment(), "should not trigger: {t:?}");
        }
    }

    /**
    The gate reads a run of comments once: walking out from each comment
    of a run of 100,000 takes seconds. What it answers is the rule above,
    across a run of comments, spaces and line breaks as well.
    */
    #[test]
    fn the_inline_comment_gate_reads_a_comment_run_once() {
        assert!(lex("<?php a /* x */ /**/ /* y */ b;").has_inline_comment());
        assert!(lex("<?php a /* x */\n/* y */ b;").has_inline_comment());
        assert!(lex("<?php a /* x */ // y\nb;").has_inline_comment());
        let src = format!("<?php {}\n$a;", "/**/".repeat(200_000));
        let v = lex(&src);
        let t0 = Instant::now();
        assert!(!v.has_inline_comment());
        assert!(t0.elapsed() < Duration::from_secs(10), "{:?}", t0.elapsed());
        assert!(lex(format!("<?php a{}b;", "/**/".repeat(1000))).has_inline_comment());
    }

    /// The code view removes comments, keeps everything else byte for
    /// byte, separates only what would fuse, and maps every byte back.
    #[test]
    fn code_view_removes_comments_without_fusing_tokens() {
        let src = "<?php eval/**/(/**/$_POST/**/[/**/'c'/**/]/**/)/**/;//x\nfoo/**/bar # t\r$a";
        let v = lex(src);
        let cv = v.code_view(src);
        assert_eq!(cv.text, "<?php eval($_POST['c']);\nfoo bar \r$a");
        for (i, &vc) in cv.text.as_bytes().iter().enumerate() {
            let m = cv.to_raw(i);
            let rc = src.as_bytes()[m];
            assert!(
                vc == rc || (vc == b' ' && src[m..].starts_with("/*")),
                "view byte {i} ({vc}) maps to raw {m} ({rc})"
            );
        }
        // a hit in the view is placed in the file, and the view's end at the text's
        let at = cv.text.find("$_POST").unwrap();
        assert_eq!(cv.to_raw(at), src.find("$_POST").unwrap());
        assert_eq!(cv.to_raw(cv.text.len()), src.len());
        assert_eq!(cv.code, vec![(0, cv.text.len())]);
        // idempotent: a view has no comments left to remove
        let again = lex(&cv.text).code_view(&cv.text);
        assert_eq!(again.text, cv.text);
        assert_eq!(again.to_raw(7), 7);
        // markup and strings are untouched, including their `//` and `#`
        let src = "<a href=\"//x\">#y</a><?php $s = '/* not */'; ?>// tail";
        let cv = lex(src).code_view(src);
        assert_eq!(cv.text, src);
        assert_eq!(cv.code, vec![(20, 46)]);
        /* the string spans move with the text: a literal after a removed
           comment sits earlier in the view than in the file, and a
           heredoc is in both lists */
        let src = "<?php f(/* gone */ 'lit'); $h = <<<'X'\nbody\nX;\n";
        let cv = lex(src).code_view(src);
        let lit = cv.text.find("'lit'").unwrap();
        assert_eq!(cv.literal[0], (lit, lit + 5));
        assert!(lit < src.find("'lit'").unwrap());
        let doc = cv.text.find("<<<").unwrap();
        assert_eq!(cv.heredoc, vec![(doc, cv.text.len() - 2)]);
        assert_eq!(cv.literal.len(), 2);
        // ...and an unterminated literal bounds nothing, as in the file
        let src = "<?php f(/* gone */ 'a'); $b = 'open";
        let cv = lex(src).code_view(src);
        assert!(cv.literal.is_empty() && cv.heredoc.is_empty());
        // tokens of another text take nothing from this one, and do not panic
        assert_eq!(lex("<?php 'a long string';").code_view("é").text, "");
    }

    /// Pseudo-random inputs over the bytes that matter (quotes, slashes,
    /// tags, line ends, high bytes, NUL): the partition holds, nothing
    /// panics, the view maps back in order and has nothing left to
    /// remove.
    #[test]
    fn random_inputs_partition_cleanly() {
        let alphabet: &[u8] = b"<?ph=>/*#'\"`\\\n\r $_a1(){}[];:,.<>-+!&|^~@x\x80\xe9\0\t";
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for round in 0..2000 {
            let len = (round % 64) + 1;
            let mut bytes = Vec::with_capacity(len);
            for _ in 0..len {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                bytes.push(alphabet[(seed % alphabet.len() as u64) as usize]);
            }
            // the bytes as they are: the same partition, to the last byte
            let raw = lex(&bytes);
            assert_eq!(raw.tokens.last().map(|t| t.end as usize), Some(bytes.len()));
            assert!(raw.tokens.windows(2).all(|w| w[0].end == w[1].start && w[0].start < w[0].end));
            let text = latin1(&bytes);
            let v = check_partition(&text);
            let cv = v.code_view(&text);
            let back: Vec<usize> = (0..=cv.text.len()).map(|i| cv.to_raw(i)).collect();
            assert!(back.windows(2).all(|w| w[0] < w[1]), "the way back is out of order for {text:?}");
            assert!(back.last().is_some_and(|&end| end <= text.len()));
            let again = lex(&cv.text).code_view(&cv.text);
            assert_eq!(again.text, cv.text, "view not idempotent for {text:?}");
            for (a, b) in v.code_regions() {
                assert!(a < b && b <= text.len());
            }
        }
    }

    /**
    A heredoc is a string a reader may trust to be one; a quoted string is
    not, and both halves matter.

    The first: a tool that removes a payload from other files may carry
    that payload as a nowdoc, and a reader that takes the literal for code
    convicts the cure.

    The second: a file whose every quote is backslash-escaped reads as one
    long string, so one backslash would silence every reader that skips
    quoted text. A heredoc cannot be opened by accident, and one that
    never closes yields no spans at all.
    */
    #[test]
    fn a_heredoc_body_is_a_string_and_a_quoted_one_is_not() {
        let now = lex("<?php $s = <<<'PHP'\neval($_POST[1]);\nPHP;\n");
        let spans = now.heredoc_spans();
        assert_eq!(spans.len(), 1, "{spans:?}");
        let (a, b) = spans[0];
        assert!(a < 30 && b > 30, "the nowdoc body is not covered: {spans:?}");
        // the same payload in quotes is no heredoc
        assert!(lex("<?php $s = 'eval($_POST[1]);';").heredoc_spans().is_empty());
        // ...including when the quotes are escaped, which is the evasion
        assert!(lex("<?php $p = \\\"x\\\"; eval($_POST[1]);").heredoc_spans().is_empty());
        // a heredoc whose label never comes swallows the file: trust nothing
        assert!(lex("<?php $s = <<<PHP\neval($_POST[1]);\n").heredoc_spans().is_empty());
    }

    /**
    An HTML attribute's quote is no string literal, which is why "in a
    string" is a question for a lexer and not for a pattern. A page that
    writes `value="<?php echo $_GET['c']; ?>"` has markup's `"`, a real
    opening tag, and code that runs. A dropper's
    `'<?php ... eval($_POST[1]);'` is one token.
    */
    #[test]
    fn an_html_attribute_quote_is_not_a_literal() {
        let ui = lex("<?php f(); ?>\n<input value=\"<?php echo $_GET['c']; ?>\">");
        let at = ui.tokens.iter().find(|t| t.kind == Kind::Markup).expect("the markup run is a token");
        let spans = ui.literal_spans();
        assert!(
            !spans.iter().any(|&(a, b)| (a..b).contains(&(at.start as usize + 14))),
            "the attribute quote landed in a literal: {spans:?}"
        );
        let drop = lex("<?php file_put_contents($f, '<?php eval($_POST[1]);');");
        let q = drop.tokens.iter().find(|t| t.kind == Kind::SingleQuoted).expect("one single-quoted token");
        let spans = drop.literal_spans();
        assert!(spans.contains(&q.span()), "{spans:?}");
        // and the heredocs are a subset of the literals
        assert!(drop.heredoc_spans().is_empty());
    }

    /**
    The inside of `{$...}` is code to PHP: line ends, comments and nested
    strings are all legal there. A scan that gives the string up at a
    line end, or takes every quote for a string even inside a comment,
    ends the literal at a quote inside the interpolation, and string and
    code fall out of step: the call behind it is lexed as a string, in a
    clean partition with nothing flagged. A heredoc's closing label is
    not looked for inside an interpolation either: PHP reads `EOT` on a
    line of its own there as a constant, and the body runs on to the real
    label. (Each of these echoes on PHP 8.3.)
    */
    #[test]
    fn an_interpolation_is_code_across_lines_and_comments() {
        let call = |src: &str| {
            let v = lex(src);
            v.tokens.iter().any(|t| t.kind == Kind::Ident && t.text(src) == "system")
        };
        for src in [
            "<?php $s = \"{$a[\n'\"']}\"; system($_GET[0]); //'",
            "<?php $s = \"{$a[/*\"*/0]}\"; system($_GET[0]);",
            "<?php $s = \"{$a[0 // c \"\n]}\"; system($_GET[0]);",
            "<?php $s = \"{$a[0 # c \"\n]}\"; system($_GET[0]);",
            "<?php $s = `{$a[\n'`']}`; system($_GET[0]); //'",
            // the heredoc: the comment opener after the false label is body text
            "<?php $s = <<<EOT\n{$a[\nEOT\n]} /*\nEOT;\nsystem($_GET[0]); /* */",
            "<?php $s = <<<EOT\n${a[\nEOT\n]} /*\nEOT;\nsystem($_GET[0]); /* */",
        ] {
            assert!(call(src), "the call is code: {src}");
            assert!(!lex(src).unterminated, "{src}");
        }
        /* an attribute is no comment in there either (PHP-9): read as
           one, the closing brace and quote on its line are skipped */
        let src = "<?php $s = \"{$f(#[A] fn() => 1)}\"; system($_GET[0]); /*\n} \" */";
        assert!(call(src) && !lex(src).unterminated, "{src}");
        // a nowdoc interpolates nothing: its first label line ends it
        let src = "<?php $s = <<<'EOT'\n{$a[\nEOT\n; system($_GET[0]);";
        assert!(call(src));
        // an escaped brace is no interpolation
        let src = "<?php $s = <<<EOT\n\\{$a[\nEOT;\nsystem($_GET[0]);";
        assert!(call(src), "{src}");
        /* ...and a scan that finds no end (the window, a `;`) leaves a
           literal whose extent is a guess: the tokens say so, as they do
           for a literal that never closes, and vouch for no string span */
        let pad = "0+".repeat(600);
        let src = format!("<?php $s = \"{{$a[{pad}'\"']}}\"; system($_GET[0]); //'");
        let v = lex(&src);
        assert!(v.unterminated, "a cut interpolation is not a trusted partition");
        assert!(v.literal_spans().is_empty());
    }

    /**
    A string inside an interpolation interpolates in turn, and a heredoc
    there has a body: the quotes, braces and comment openers PHP has
    inside them as text count for nothing. Stepped over as plain text to
    the next quote, the outer literal ends in the wrong place and takes
    the statements behind it along. (PHP 8.3 runs the `system` of each.)
    */
    #[test]
    fn a_literal_inside_an_interpolation_is_read_as_one() {
        let call = |src: &str| kinds(src).contains(&(Kind::Ident, "system"));
        for src in [
            "<?php $s = \"{$a[\"{$b[\"/*\"]}\"]}\"; system($_GET[0]); $x = \"*/ }\";",
            "<?php $s = `{$a[\"{$b['`']}\"]}`; system($_GET[0]); $x = '`';",
            "<?php $x = [\"{$a[<<<X\n\"\nX]}\" . system($_GET[0])];\n$y = \"\"; // \"",
            "<?php $x = [\"{$a[<<<'X'\n{$ \"\nX]}\" . system($_GET[0])];\n$y = \"\"; // \"",
            // in a heredoc: the inner one's label line does not end the outer
            "<?php $s = <<<X\n{$a[<<<X\n /*\nX]}\nX;\nsystem($_GET[0]); /* */",
        ] {
            let v = check_partition(src);
            assert!(call(src), "the call is code: {src}\n{:?}", kinds(src));
            assert!(!v.unterminated, "{src}");
        }
        /* what has no end inside the window, or is deeper than is
           followed, leaves the literal a guess and says so */
        let deep = "\"{$a[".repeat(MAX_NESTING as usize + 2);
        let pad = "0+".repeat(600);
        for src in [
            format!("<?php $s = {deep}; system($_GET[0]);"),
            format!("<?php $s = \"{{$a[\"{pad}\"]}}\"; system($_GET[0]);"),
            format!("<?php $s = \"{{$a[<<<X\n{pad}\nX]}}\"; system($_GET[0]);"),
            "<?php $s = \"{$a[\"{$b; \"]}\"; system($_GET[0]);".to_owned(),
        ] {
            assert!(check_partition(&src).unterminated, "{src}");
        }
    }

    /**
    A git conflict marker is no heredoc. Read as one, `<<<<<<< HEAD` opens
    a literal whose label never comes, and the rest of the file is one
    string token: whatever a file's conflict markers swallow is a place
    to hide, and a comment behind them is read as code by whoever only
    asks about comments.
    */
    #[test]
    fn a_git_conflict_marker_is_not_a_heredoc() {
        let src = "<?php\n$a = 1;\n<<<<<<< HEAD\n$b = 2;\n=======\n$c = 3;\n\
                   >>>>>>> abc123\n// Include it\n$x = base64_decode($y);\n";
        let v = lex(src);
        assert!(!v.tokens.iter().any(|t| t.kind.is_heredoc()), "the conflict marker was read as a heredoc");
        assert!(!v.unterminated, "and it ran to the end of the file");
        assert!(
            v.tokens.iter().any(|t| t.kind == Kind::LineComment && t.text(src).starts_with("// Include")),
            "the comment after it is a comment again"
        );
        // the real thing still lexes as one
        let h = lex("<?php $t = <<<TPL\n a\nTPL;\n");
        assert!(h.tokens.iter().any(|t| t.kind == Kind::Heredoc));
        /* and so does one behind a shift, which is no marker (PHP 8.3
           runs both of these): read as operators and a name, the body
           is code and its comment opener hides what follows the label */
        for src in [
            "<?php\n$a = 0 && 1<<<<<X\n/*\nX;\nsystem($_GET[0]); /* */\n",
            "<?php\n$a = 1\n<<<<<X\n/*\nX;\nsystem($_GET[0]); /* */\n",
        ] {
            let v = check_partition(src);
            assert!(kinds(src).contains(&(Kind::Heredoc, "<<<X\n/*\nX")), "{:?}", kinds(src));
            assert!(v.code_view(src).text.contains("system") && !v.unterminated, "{src:?}");
        }
        // the marker is seven at the start of a line, wherever the label would stand
        let k = kinds("<?php\n<<<<<<< X\n$b;\nX;\n");
        assert!(!k.iter().any(|(kind, _)| kind.is_heredoc()), "{k:?}");
    }

    /**
    A heredoc's lines end as PHP's do: at `\n`, `\r\n` or a bare `\r`,
    behind the opening label and before the closing one. (PHP 8.3 runs
    the `system` of each of these.)
    */
    #[test]
    fn a_bare_carriage_return_ends_a_heredoc_line() {
        // the opener: read as none, its body is code and the `/*` a comment
        let src = "<?php\n$a = <<<X\r/*\nX;\nsystem($_GET[0]); /* */\n";
        let v = check_partition(src);
        assert!(kinds(src).contains(&(Kind::Heredoc, "<<<X\r/*\nX")), "{:?}", kinds(src));
        assert!(v.code_view(src).text.contains("system") && !v.unterminated);
        // the closing label: missed, the string runs on to the next one
        let src = "<?php\n$a = <<<EOT\nx\rEOT;\nsystem($_GET[0]);\n$b = <<<EOT\ny\nEOT;\n";
        let v = check_partition(src);
        assert_eq!(v.heredoc_spans().len(), 2, "{:?}", kinds(src));
        assert!(kinds(src).contains(&(Kind::Ident, "system")));
        // a file of bare carriage returns throughout, a nowdoc, an indented label
        let src = "<?php\r$a = <<<'X'\r  a\r  X;\rsystem($_GET[0]);\r";
        assert!(kinds(src).contains(&(Kind::Nowdoc, "<<<'X'\r  a\r  X")), "{:?}", kinds(src));
        assert!(kinds("<?php $a = <<<X\r\nX;").contains(&(Kind::Heredoc, "<<<X\r\nX")));
    }

    /// The opening tag is `<?php` in any case, before white space.
    #[test]
    fn an_uppercase_open_tag_is_the_open_tag() {
        use Kind as K;
        assert_eq!(kinds("<?PHP eval($x);")[..2], [(K::OpenTag, "<?PHP"), (K::Whitespace, " ")]);
        assert_eq!(kinds("<?Php\n$x;")[0], (K::OpenTag, "<?Php"));
        assert_eq!(kinds("<?phpx $x;")[0], (K::OpenTag, "<?"));
        assert_eq!(kinds("<?php")[0], (K::OpenTag, "<?php"));
        assert_eq!(kinds("<?php\r$x;")[0], (K::OpenTag, "<?php"));
        /* a form feed is not what PHP wants behind it: the short tag and
           a name where short tags are on, markup where they are off, and
           there the real tag behind it runs (PHP 8.3 does) */
        let src = "<?php\x0c /* <?php system($_GET[0]); /* */\n";
        let any = check_partition(src);
        assert_eq!(kinds(src)[..2], [(K::OpenTag, "<?"), (K::Ident, "php")]);
        assert!(any.split && !any.code_view(src).text.contains("system"));
        assert!(lex_as(src, Tags::Real).code_view(src).text.contains("system"));
    }

    /// A heredoc's label is spelled as a name is, bytes past 0x7f
    /// included, in the opener and in the test for where the closer ends.
    #[test]
    fn a_heredoc_label_takes_high_bytes() {
        let src = "<?php $s = <<<\u{e9}T\nsystem\n\u{e9}T;\n$b;";
        let v = check_partition(src);
        let h = v.tokens.iter().find(|t| t.kind == Kind::Heredoc).expect("a heredoc");
        assert!(h.text(src).ends_with("\n\u{e9}T"));
        assert!(!v.unterminated);
        // `EOT` followed by a high byte is a longer label, not the closer
        let src = "<?php $s = <<<EOT\nEOT\u{e9}\nEOT;\n$b;";
        let v = check_partition(src);
        let h = v.tokens.iter().find(|t| t.kind == Kind::Heredoc).unwrap();
        assert!(h.text(src).ends_with("EOT\u{e9}\nEOT"), "{:?}", h.text(src));
    }

    /// Every operator longer than a byte is one token, the longest first.
    #[test]
    fn every_operator_is_one_token() {
        for op in [
            "===", "!==", "<=>", "**=", "...", "<<=", ">>=", "??=", "?->", "->", "=>", "::", "++", "--",
            "==", "!=", "<>", "<=", ">=", "&&", "||", "??", "+=", "-=", "*=", "/=", ".=", "%=", "&=",
            "|=", "^=", "<<", ">>", "**",
        ] {
            let src = format!("<?php a {op} b");
            assert_eq!(kinds(&src)[4], (Kind::Punct, op), "{op}");
        }
        assert_eq!(kinds("<?php a =! b")[4], (Kind::Punct, "="));
        assert_eq!(kinds("<?php $a?")[3], (Kind::Punct, "?"));
        // a byte nothing starts with is counted, and the lexer goes on
        let v = check_partition("<?php $a \x01 $b \x7f;");
        assert_eq!(v.unknown, 2);
        assert_eq!(v.tokens.iter().filter(|t| t.kind == Kind::Unknown).count(), 2);
    }

    /**
    `b'...'`, `B"..."` and `b<<<X` are string literals: the prefix is
    PHP's binary-string marker and means nothing. As a name `b` in front
    of the literal, no reader of the tokens could join the strings or
    call through them. The marker is a token nothing reads; a `b` that is
    not one is still a name.
    */
    #[test]
    fn a_binary_string_prefix_is_not_an_identifier() {
        let k = kinds("<?php $f = b'sys' . B\"tem\"; $h = b<<<X\nabc\nX;\n$n = b . 'x'; b('y');");
        let idents: Vec<&str> = k.iter().filter(|(k, _)| *k == Kind::Ident).map(|(_, s)| *s).collect();
        assert_eq!(idents, ["b", "b"], "{k:?}");
        assert!(k.contains(&(Kind::SingleQuoted, "'sys'")), "{k:?}");
        assert!(k.contains(&(Kind::DoubleQuoted, "\"tem\"")), "{k:?}");
        assert!(k.contains(&(Kind::Heredoc, "<<<X\nabc\nX")), "{k:?}");
    }
}
