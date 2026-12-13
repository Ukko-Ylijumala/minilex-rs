// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The JavaScript lexer: [`lex`] and [`lex_as`]. What it reads and why is in
the [module's](crate::js) docs; the notes here are for whoever changes
it.

Two things in JavaScript cannot be lexed without knowing more than the
next bytes, and each has its state here:

- A `}` ends a block, an object or an interpolation of a template
  literal, and after the last the text is string again. `braces` is the
  stack that says which.
- A `/` divides or opens a regular expression, by what stands before it.
  `prev` is that, kept as the little a lexer needs of it, and `parens`
  says which `)` closes the head of an `if`. The `}` of a function or a
  class is a value's end where the word stood in an expression
  (`bodies`), and a `:` is a conditional's, a property's or a label's
  by the `?` open at its depth (`questions`) and the brace around it.
  What cannot go on behind a line break (`break`, a name `var` binds,
  the string an `import` ends with) leaves a statement's start and no
  value behind it.

As in the PHP lexer, nothing reads ahead without a bound. The one scan
that could is the one for a regular expression's end, which runs to the
end of the line when no `/` closes it; a line of many such is answered
from a table made once for that line (`RegexLine`).
*/

use memchr::{memchr_iter, memchr3};
use strum::{EnumIter, EnumString, IntoStaticStr};

use crate::scan::{BLOCK_OPEN, BOM, LINE_COMMENT, block_comment_end};
use crate::token::{Kind, Lexed};

/* ===== consts and statics ===== */

/// `#!` on the first line: the interpreter's, a comment to the language.
static HASHBANG: &[u8] = b"#!";
/// The byte order marks of UTF-16, little and big end first: a browser
/// decodes what follows one as UTF-16 whatever else is declared.
static BOM_UTF16: [&[u8]; 2] = [b"\xff\xfe", b"\xfe\xff"];
/// What HTML hides a script from an old browser with: a comment to the
/// end of the line, in a script.
static HTML_OPEN: &[u8] = b"<!--";
/// The end of that, where it starts a line: a comment likewise.
static HTML_CLOSE: &[u8] = b"-->";
/// What opens an interpolation in a template literal.
static INTERPOLATION: &[u8] = b"${";
/// The first byte of the line and paragraph separators in UTF-8, which
/// end a line as `\n` does.
const SEPARATOR_LEAD: u8 = 0xe2;

/// One-byte punctuation; the longer operators are `operator_len`'s.
static IS_PUNCT1: [bool; 256] = byte_set(b"{}()[];,<>+-*/%&|^!~?:=.@");
/**
The punctuation that starts nothing else: no white space, comment, string,
name or number, no template's end, no regular expression. A token that
starts with one is an operator, read before anything else is tried.
*/
static IS_PLAIN_OP: [bool; 256] = byte_set(b"{()[];,>+*%&|^!~?:=@");
/// The ASCII bytes of a name: letters, digits, `_` and `$`.
static IS_NAME_ASCII: [bool; 256] =
    byte_set(b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_$");

/// The token vector's opening reservation, as bytes of source per token:
/// minified code runs denser than written code.
const BYTES_PER_TOKEN: usize = 4;

/// How far a regular expression's end is looked for byte by byte before
/// the line's table is made: longer than nearly every literal written.
const REGEX_DIRECT: usize = 256;

/* ===== types ===== */

/**
What the text is read as: the two goals of the language's grammar.

They differ, to a lexer, in one thing. In a script `<!--` is a comment to
the end of its line, and so is `-->` where only white space or comments
stand before it on its line: what HTML once hid scripts from old
browsers with, and every engine still takes. In a module those are
operators (`a<!--b` is `a < !(--b)`), and what follows them on the line
runs.

One token stream cannot hold both, so [`lex`] reads a script and sets
[`Lexed::split`] where such a comment was taken;
`lex_as(.., Goal::Module)` gives the other reading. Whoever must not
miss code reads a split text under both.
*/
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Goal {
    /// A classic script, CommonJS included: the HTML-like comments are
    /// comments.
    #[default]
    Script,
    /// An ECMAScript module: they are not.
    Module,
}

/**
The words the lexer acts on, by what follows them. Spelled as `strum`
spells them; [`Lead::of`] matches the same bytes, and a test holds the
two together.
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumString, EnumIter, IntoStaticStr)]
#[strum(serialize_all = "lowercase")]
enum Lead {
    // an expression follows
    Return,
    Typeof,
    Instanceof,
    In,
    Of,
    New,
    Delete,
    Void,
    Throw,
    Case,
    Yield,
    Await,
    Default,
    Extends,
    // a body in braces follows, sooner or later
    Function,
    Class,
    // a word before `function` that is no part of what stands before it
    Async,
    // names follow, each bound with or without a value
    Var,
    Let,
    Const,
    // the statement ends with the word, or with the label behind it
    Break,
    Continue,
    Debugger,
    // the string that names their module ends the statement, behind `from` or the word itself
    Import,
    Export,
    From,
    // a block or a statement follows
    Do,
    Else,
    Try,
    Finally,
    // a head in parentheses follows, and a statement after it
    If,
    While,
    For,
    With,
}

/// What stands before the token being lexed, comments and white space
/// aside: as much of it as says what a `/`, a `(` or a `{` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prev {
    /// Nothing yet, or where a statement starts: after `;`, a block's
    /// `{` or `}`, the `:` of a label or a `case`.
    Statement,
    /// An operator or an opening bracket: a value is expected.
    Operator,
    /// `=>`: a value is expected, or the block that is the function's
    /// body.
    Arrow,
    /// `.` or `?.`: a member's name follows, whatever it spells.
    Member,
    /// A value: a name, a literal, `]`, the `)` of a group or a call, the
    /// `}` of an object.
    Value,
    /// A word an expression follows: `return`, `typeof`.
    Expression,
    /// `do`, `else`, `try`, `finally`.
    Block,
    /// `if`, `while`, `for`, `with`.
    Control,
    /// The `)` that closes the head of one of those.
    Head,
}

/// What a `{` opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Brace {
    /// Statements, or a `{` that may open them (after a `:`): a regular
    /// expression may follow its `}`.
    Block,
    /// An object literal or a pattern: its `}` ends a value.
    Object,
    /// The body of a function or a class that stands where a value does
    /// (`x = function() {}`): statements, and its `}` ends a value.
    Value,
    /// The `${` of a template literal: its `}` goes back to the string.
    Template,
}

/// A `function` or `class` whose body has not opened yet.
#[derive(Debug, Clone, Copy)]
struct Body {
    /// How many `(` and `{` were open at the word: the body's `{` is the
    /// first one behind it at that depth.
    parens: usize,
    braces: usize,
    /// The word stood where a value is expected: an expression, whose
    /// `}` a `/` divides.
    value: bool,
}

/// A `var`, `let` or `const` whose statement may still be going on.
#[derive(Debug, Clone, Copy)]
struct Declaration {
    /// How many brackets were open at the word.
    depth: usize,
    /// Behind a `=`: an expression is being read, and a name is no
    /// binding until the next `,` at this depth.
    value: bool,
}

/// How a piece of a template literal ended.
enum Piece {
    /// At its closing backtick.
    Closed,
    /// At a `${`: code follows.
    Opens,
    /// At the end of the text.
    Unclosed,
}

/**
Where a regular expression that starts anywhere in one line ends, for a
line that is asked more than once.

A `/` where an expression may start opens a literal that runs to the next
`/` outside a class, on its line; with none, the `/` divides after all.
Finding that out reads to the end of the line, and a line of a megabyte
(minified code is one line) holding thousands of such `/` would be read
that often. The table is one pass over the line from its end: for each
place a scan starts (the table's first byte, and the byte behind each
`/`), where the literal ends that a scan starting there, outside a class,
would find. That is an entry per `/` of the line, not one per byte.

The lexer asks in the line's order, and each question drops the entries
of the places it went past, counting the `/` between them: each later
question on that line is then one lookup, and each `/` is counted once.
*/
#[derive(Debug, Default)]
struct RegexLine {
    /// The text's offset of the table's first place.
    from: usize,
    /// The line's end.
    end: usize,
    /// The place the last entry of `close` is of.
    next: usize,
    /// For each place from `next` on, the last place first: the offset
    /// just past the closing `/`, or 0 for none.
    close: Vec<u32>,
}

/// The text being lexed and what the walk carries along.
struct Lexer<'a> {
    b: &'a [u8],
    out: Lexed,
    goal: Goal,
    prev: Prev,
    /// The word of [`Lead`] the token before this one was, if it was
    /// one: taken at each token, and set again by a name.
    word: Option<Lead>,
    /// The word the token before the one at hand was.
    last: Option<Lead>,
    /// A line break stands between that token and the one at hand.
    broke: bool,
    /// What stood before an `async`, for the `function` behind it.
    before_async: Prev,
    /// The declarations that may be going on, the innermost last.
    declarations: Vec<Declaration>,
    /// Behind `import` or `export`, with nothing but names, `*`, `,`
    /// and braces since: where `from` is the word.
    importing: bool,
    /// Each open `(`: whether it is the head of an `if`, `while`, `for`
    /// or `with`.
    parens: Vec<bool>,
    braces: Vec<Brace>,
    /// How many `[` are open.
    squares: usize,
    /// Each `function` and `class` still waiting for its body.
    bodies: Vec<Body>,
    /// The depth in brackets of each `?` still waiting for its `:`.
    questions: Vec<usize>,
    /// Only white space and comments stand before this point on its
    /// line: where `-->` is a comment.
    fresh_line: bool,
    regex_line: RegexLine,
}

/* ===== the lexer ===== */

/**
The tokens of `text`, a `&str` or the bytes of a file, read as a script
([`Goal::Script`]). Never fails and never panics, whatever the input.

```
use minilex::Kind;
use minilex::js::lex;

let src = "x = a / 2 + /a\\/b/g.test(`v${ y }`); // done";
let lexed = lex(src);
let kinds: Vec<Kind> = lexed.tokens.iter().map(|t| t.kind).filter(|k| !k.is_space()).collect();
assert_eq!(kinds, [
    Kind::Ident, Kind::Punct, Kind::Ident, Kind::Punct, Kind::Number, Kind::Punct,
    Kind::Regex, Kind::Punct, Kind::Ident, Kind::Punct, Kind::Template, Kind::Ident,
    Kind::Template, Kind::Punct, Kind::Punct, Kind::LineComment,
]);
```
*/
pub fn lex(text: impl AsRef<[u8]>) -> Lexed {
    lex_as(text, Goal::Script)
}

/// [`lex`] with the goal named: see [`Goal`].
pub fn lex_as(text: impl AsRef<[u8]>, goal: Goal) -> Lexed {
    let b = text.as_ref();
    if Lexed::too_long(b.len()) {
        return Lexed::unaddressable();
    }
    let mut lexer = Lexer {
        b,
        /* A classic script that starts with a UTF-16 byte order mark is
           UTF-16 to a browser. Its bytes are lexed all the same, and one
           can be written whose first character opens a template here
           (the low byte of U+4E60 is a backtick) over text that runs. */
        out: Lexed { tagless: true, transcoded: BOM_UTF16.iter().any(|bom| b.starts_with(bom)), ..Lexed::default() },
        goal,
        prev: Prev::Statement,
        word: None,
        last: None,
        broke: false,
        before_async: Prev::Statement,
        declarations: Vec::new(),
        importing: false,
        parens: Vec::new(),
        braces: Vec::new(),
        squares: 0,
        bodies: Vec::new(),
        questions: Vec::new(),
        fresh_line: true,
        regex_line: RegexLine::default(),
    };
    lexer.out.reserve(b.len() / BYTES_PER_TOKEN);
    lexer.run()
}

impl Lexer<'_> {
    fn run(mut self) -> Lexed {
        let end = self.b.len();
        let mut at = 0;
        /* a byte order mark is the decoder's: an engine that is handed
           text never sees it, and the `#!` behind it starts the text */
        if self.b.starts_with(BOM) && self.b[BOM.len()..].starts_with(HASHBANG) {
            at = BOM.len();
            self.out.push(Kind::Whitespace, 0, at);
        }
        if self.b[at..].starts_with(HASHBANG) {
            let end = line_end(self.b, at);
            self.out.push(Kind::LineComment, at, end);
            at = end;
        }
        while at < end {
            at = self.token(at);
        }
        // an interpolation still open: its template never closed
        self.out.unterminated |= self.braces.contains(&Brace::Template);
        self.out
    }

    /// The one token at `i`; where the next one starts.
    fn token(&mut self, i: usize) -> usize {
        let b = self.b;
        let c = b[i];
        let rest = &b[i..];
        if IS_PLAIN_OP[c as usize] {
            self.begin(c, false);
            return self.punct(i, operator_len(rest).max(1));
        }
        if space_at(b, i).is_some() {
            return self.space(i);
        }
        if rest.starts_with(BLOCK_OPEN) {
            let end = block_comment_end(b, i).unwrap_or_else(|| {
                self.out.unterminated = true;
                b.len()
            });
            /* a comment that holds a line break is one, to what follows
               it; looked for in the comment alone, or a line of many
               comments is read to its end once for each */
            self.fresh_line |= line_end(&b[..end], i) < end;
            self.out.push(Kind::BlockComment, i, end);
            return end;
        }
        let html = self.goal == Goal::Script
            && (rest.starts_with(HTML_OPEN) || (self.fresh_line && rest.starts_with(HTML_CLOSE)));
        if html || rest.starts_with(LINE_COMMENT) {
            self.out.split |= html;
            let end = line_end(b, i);
            self.out.push(Kind::LineComment, i, end);
            return end;
        }
        let names = ident_start_len(b, i) > 0;
        self.begin(c, names);
        match c {
            b'\'' | b'"' => self.string(i),
            b'`' => self.template(i),
            b'}' if self.braces.last() == Some(&Brace::Template) => {
                self.braces.pop();
                self.closed();
                self.template(i)
            }
            b'/' if self.prev != Prev::Value => {
                /* `yield` and `await` are names outside a generator and
                   an async function, and a `/` behind a name divides:
                   which they are here is the parser's to know */
                self.out.split |= matches!(self.last, Some(Lead::Yield | Lead::Await));
                match self.regex_end(i) {
                    Some(end) => self.value(Kind::Regex, i, end),
                    /* an operator, so that the line goes on as code; and
                       a recovery like an unclosed string's, since the
                       engine refuses the text or `prev` was wrong */
                    None => {
                        self.out.unterminated = true;
                        self.punct(i, operator_len(rest).max(1))
                    }
                }
            }
            _ if names => self.name(i),
            _ if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) => {
                self.value(Kind::Number, i, number_end(b, i).max(i + 1))
            }
            _ => match operator_len(rest) {
                /* anything else: one byte, counted. A byte past ASCII is
                   part of a name or of white space, so what gets here is
                   ASCII, and a token never ends inside a character. */
                0 if !IS_PUNCT1[c as usize] => {
                    self.out.push(Kind::Unknown, i, i + 1);
                    self.out.unknown += 1;
                    self.prev = Prev::Operator;
                    i + 1
                }
                len => self.punct(i, len.max(1)),
            },
        }
    }

    /**
    A token that is no white space and no comment starts, with `c`, and
    is a name or is not: the word before it becomes `last`, and what a
    line break or this token ends has ended.
    */
    fn begin(&mut self, c: u8, names: bool) {
        self.broke = self.fresh_line;
        self.fresh_line = false;
        self.last = self.word.take();
        if self.broke {
            self.line_broke(c, names);
        }
        /* a `function` or `class` that nothing of one follows was a name
           (`{function: 1}`): no body is waited for */
        let follows = match self.last {
            Some(Lead::Function) => names || matches!(c, b'(' | b'*'),
            Some(Lead::Class) => names || c == b'{',
            _ => true,
        };
        if !follows {
            self.bodies.pop();
        }
    }

    /**
    A line break stands before the token at hand, which starts with `c`
    and is a name or is not: where the statement before it cannot go on
    past the break, it has ended, as if by a `;`.
    */
    fn line_broke(&mut self, c: u8, names: bool) {
        // nothing of a `return` or a `yield` follows a line break
        if matches!(self.last, Some(Lead::Return | Lead::Yield)) {
            self.prev = Prev::Statement;
        }
        /* a declaration goes on behind a name it binds with `,` or `=`
           alone, and behind a value with nothing that starts another */
        let starts = names || c.is_ascii_digit() || matches!(c, b'\'' | b'"' | b'`');
        let ended = match self.declaration() {
            Some(Declaration { value: false, .. }) => self.prev != Prev::Operator && !matches!(c, b',' | b'='),
            Some(Declaration { value: true, .. }) => self.prev == Prev::Value && starts,
            None => false,
        };
        if ended {
            self.declarations.pop();
        }
    }

    /// The declaration that is going on at this depth in brackets.
    fn declaration(&self) -> Option<Declaration> {
        let depth = self.depth();
        self.declarations.last().copied().filter(|d| d.depth == depth)
    }

    /// The statement at this depth has ended, and its declaration with it.
    fn undeclare(&mut self) {
        let depth = self.depth();
        self.declarations.pop_if(|d| d.depth == depth);
    }

    /// The token `i..end`, which is a value to what follows it.
    fn value(&mut self, kind: Kind, i: usize, end: usize) -> usize {
        self.out.push(kind, i, end);
        self.prev = Prev::Value;
        end
    }

    /// The run of white space at `i`.
    fn space(&mut self, i: usize) -> usize {
        let mut end = i;
        let mut breaks = false;
        while let Some((len, line)) = space_at(self.b, end) {
            end += len;
            breaks |= line;
        }
        self.fresh_line |= breaks;
        self.out.push(if breaks { Kind::Newline } else { Kind::Whitespace }, i, end);
        end
    }

    /**
    The `'...'` or `"..."` at `i`. A string ends with its line at the
    latest: the language allows no line break in one, and a text with
    such a string does not run at all. Ending it there shows a reader
    the rest of the text as the code it would be were the quote closed;
    reading on for the quote would make one string of everything up to
    the next one, anywhere.
    */
    fn string(&mut self, i: usize) -> usize {
        let b = self.b;
        let quote = b[i];
        let mut end = i + 1;
        let closed = loop {
            match b.get(end) {
                None | Some(b'\n' | b'\r') => break false,
                Some(&c) if c == quote => {
                    end += 1;
                    break true;
                }
                // a backslash takes what follows it: a line break too, both bytes of one
                Some(b'\\') => end += if b[end + 1..].starts_with(b"\r\n") { 3 } else { 2 },
                Some(_) => end += 1,
            }
        };
        self.out.unterminated |= !closed;
        let kind = if quote == b'\'' { Kind::SingleQuoted } else { Kind::DoubleQuoted };
        let end = self.value(kind, i, end.min(b.len()));
        // what an `import` or an `export` names its module with: no value, and the statement's end
        if matches!(self.last, Some(Lead::From | Lead::Import)) {
            self.prev = Prev::Statement;
        }
        end
    }

    /// A piece of a template literal from `i`, which is its opening
    /// backtick or the `}` that ends an interpolation.
    fn template(&mut self, i: usize) -> usize {
        let b = self.b;
        let (end, piece) = template_piece(b, i + 1);
        self.out.push(Kind::Template, i, end);
        match piece {
            Piece::Closed => self.prev = Prev::Value,
            Piece::Opens => {
                self.braces.push(Brace::Template);
                self.prev = Prev::Operator;
            }
            Piece::Unclosed => {
                self.out.unterminated = true;
                self.prev = Prev::Value;
            }
        }
        end
    }

    /// The name at `i`: a keyword, an identifier, or a private one
    /// (`#x`), with the `\u` escapes a name may be written with.
    fn name(&mut self, i: usize) -> usize {
        let b = self.b;
        let mut end = i + ident_start_len(b, i);
        loop {
            // the bytes nearly every name is made of, without a call each
            end += b[end..].iter().take_while(|&&c| IS_NAME_ASCII[c as usize]).count();
            match ident_part_len(b, end) {
                0 => break,
                len => end += len,
            }
        }
        self.out.push(Kind::Ident, i, end);
        // after `.` any name is a member, whatever it spells
        let lead = match self.prev {
            Prev::Member => None,
            _ => Lead::of(&b[i..end]),
        };
        /* `of` is a word in the head of a `for`, behind what it binds
           (a name, or the `}` or `]` of a pattern); a name anywhere else */
        let binds = self.parens.last() == Some(&true) && matches!(self.prev, Prev::Value | Prev::Statement);
        // and `from` one in an `import` or `export`
        let lead = lead.filter(|l| (*l != Lead::Of || binds) && (*l != Lead::From || self.importing));
        self.word = lead;
        let last = self.last;
        /* a name that `var`, `let` or `const` binds is no value until it
           is given one: nothing divides behind it */
        let named = matches!(lead, None | Some(Lead::From | Lead::Async | Lead::Yield | Lead::Await | Lead::Let));
        if self.prev != Prev::Member && named && self.declaration().is_some_and(|d| !d.value) {
            self.prev = Prev::Statement;
            return end;
        }
        // a word that is part of an expression ends no statement, and any other does
        let within = matches!(
            lead,
            None | Some(
                Lead::Typeof | Lead::Instanceof | Lead::New | Lead::Delete | Lead::Void | Lead::Yield
                    | Lead::Await | Lead::Extends | Lead::Function | Lead::Class | Lead::Async | Lead::From
            )
        );
        if !within {
            self.undeclare();
        }
        self.importing = match lead {
            Some(Lead::Import | Lead::Export) => true,
            None => self.importing,
            Some(_) => false,
        };
        self.prev = match lead {
            // the label of a `break` or a `continue`, which ends the statement
            None if !self.broke && matches!(last, Some(Lead::Break | Lead::Continue)) => Prev::Statement,
            None => Prev::Value,
            // `for await (...)`: the head is still the `for`'s
            Some(Lead::Await) if self.prev == Prev::Control => Prev::Control,
            Some(Lead::Do | Lead::Else | Lead::Try | Lead::Finally) => Prev::Block,
            Some(Lead::If | Lead::While | Lead::For | Lead::With) => Prev::Control,
            Some(Lead::Function | Lead::Class) => {
                /* an expression where a value is expected, a declaration
                   anywhere else and behind `export default` */
                let before = if last == Some(Lead::Async) { self.before_async } else { self.prev };
                let value = matches!(before, Prev::Operator | Prev::Expression | Prev::Arrow)
                    && last != Some(Lead::Default);
                self.bodies.push(Body { parens: self.parens.len(), braces: self.braces.len(), value });
                Prev::Value
            }
            Some(Lead::Async) => {
                self.before_async = if last == Some(Lead::Default) { Prev::Statement } else { self.prev };
                Prev::Value
            }
            Some(Lead::Var | Lead::Let | Lead::Const) => {
                self.declarations.push(Declaration { depth: self.depth(), value: false });
                Prev::Value
            }
            Some(Lead::Break | Lead::Continue | Lead::Debugger) => Prev::Statement,
            Some(Lead::Import | Lead::Export | Lead::From) => Prev::Value,
            Some(_) => Prev::Expression,
        };
        end
    }

    /// How many brackets of any kind are open.
    fn depth(&self) -> usize {
        self.parens.len() + self.braces.len() + self.squares
    }

    /// A bracket has closed: what was waited for inside it never comes.
    fn closed(&mut self) {
        let depth = self.depth();
        while self.questions.last().is_some_and(|q| *q > depth) {
            self.questions.pop();
        }
        let (parens, braces) = (self.parens.len(), self.braces.len());
        while self.bodies.last().is_some_and(|w| w.parens > parens || w.braces > braces) {
            self.bodies.pop();
        }
        while self.declarations.last().is_some_and(|d| d.depth > depth) {
            self.declarations.pop();
        }
    }

    /// The operator or bracket of `len` bytes at `i`, and what it leaves
    /// behind it.
    fn punct(&mut self, i: usize, len: usize) -> usize {
        let b = self.b;
        let op = &b[i..i + len];
        self.out.push(Kind::Punct, i, i + len);
        self.importing &= matches!(op, b"*" | b"," | b"{" | b"}");
        self.prev = match op {
            b"(" => {
                self.parens.push(self.prev == Prev::Control);
                Prev::Operator
            }
            b")" => {
                let head = self.parens.pop();
                self.closed();
                if head == Some(true) { Prev::Head } else { Prev::Value }
            }
            b"[" => {
                self.squares += 1;
                Prev::Operator
            }
            b"]" => {
                self.squares = self.squares.saturating_sub(1);
                self.closed();
                Prev::Value
            }
            b"{" => {
                /* an object where a value is expected, a block anywhere
                   else; the body of the `function` or `class` that waits
                   for one at this depth, which is no object even where
                   the word was a value */
                let object = matches!(self.prev, Prev::Operator | Prev::Expression);
                let (parens, braces) = (self.parens.len(), self.braces.len());
                let body = self.bodies.pop_if(|w| !object && w.parens == parens && w.braces == braces);
                let brace = match body {
                    Some(Body { value: true, .. }) => Brace::Value,
                    Some(_) => Brace::Block,
                    None if object => Brace::Object,
                    None => {
                        // a block is a statement of its own
                        self.undeclare();
                        Brace::Block
                    }
                };
                self.braces.push(brace);
                if object { Prev::Operator } else { Prev::Statement }
            }
            b"}" => {
                let brace = self.braces.pop();
                self.closed();
                match brace {
                    Some(Brace::Object | Brace::Value) => Prev::Value,
                    _ => Prev::Statement,
                }
            }
            b";" => {
                // no statement ends between a `function` and its body
                let (parens, braces) = (self.parens.len(), self.braces.len());
                while self.bodies.pop_if(|w| w.parens == parens && w.braces == braces).is_some() {}
                self.undeclare();
                Prev::Statement
            }
            b"=" | b"," => {
                let depth = self.depth();
                if let Some(d) = self.declarations.last_mut().filter(|d| d.depth == depth) {
                    d.value = op == b"=";
                }
                Prev::Operator
            }
            b"=>" => Prev::Arrow,
            b"?" => {
                self.questions.push(self.depth());
                Prev::Operator
            }
            /* a conditional's where a `?` waits at this depth, and a
               property's in an object: a value follows. Any other is a
               label's or a `case`'s, and a statement follows. */
            b":" => {
                let depth = self.depth();
                let conditional = self.questions.pop_if(|q| *q == depth).is_some();
                if conditional || self.braces.last() == Some(&Brace::Object) { Prev::Operator } else { Prev::Statement }
            }
            b"." | b"?." => Prev::Member,
            /* behind a line break they stand before a value, and the
               statement before them has ended; anywhere else what stood
               before them still does */
            b"++" | b"--" if self.broke && self.prev == Prev::Value => {
                self.undeclare();
                Prev::Operator
            }
            b"++" | b"--" => self.prev,
            _ => Prev::Operator,
        };
        i + len
    }

    /**
    Just past the regular expression literal that opens at `open` (a `/`
    where an expression may start) and its flags; `None` when the line
    ends before a `/` closes it, which makes the `/` a division after
    all.
    */
    fn regex_end(&mut self, open: usize) -> Option<usize> {
        let b = self.b;
        let close = match self.regex_line.close_from(b, open + 1) {
            Some(close) => close,
            None => match regex_close(b, open + 1, REGEX_DIRECT) {
                Ok(close) => close,
                Err(()) => {
                    self.regex_line = RegexLine::of(b, open + 1);
                    self.regex_line.close_from(b, open + 1).flatten()
                }
            },
        }?;
        let flags = b[close..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$'));
        Some(close + flags.count())
    }
}

/* ===== white space and lines ===== */

/**
The white space character at `i`: how many bytes it is, and whether it
ends a line. The language's own list, in UTF-8: a no-break space between
a name and its `(` is white space to the engine, and must not be part of
the name to a reader.
*/
fn space_at(b: &[u8], i: usize) -> Option<(usize, bool)> {
    let next = |k: usize| b.get(i + k).copied().unwrap_or(0);
    match *b.get(i)? {
        b'\n' | b'\r' => Some((1, true)),
        b'\t' | 0x0b | 0x0c | b' ' => Some((1, false)),
        // U+00A0
        0xc2 if next(1) == 0xa0 => Some((2, false)),
        // U+1680
        0xe1 if (next(1), next(2)) == (0x9a, 0x80) => Some((3, false)),
        SEPARATOR_LEAD => match (next(1), next(2)) {
            // U+2028 and U+2029: the line and paragraph separators
            (0x80, 0xa8 | 0xa9) => Some((3, true)),
            // U+2000 to U+200A, U+202F, U+205F
            (0x80, 0x80..=0x8a | 0xaf) | (0x81, 0x9f) => Some((3, false)),
            _ => None,
        },
        // U+3000
        0xe3 if (next(1), next(2)) == (0x80, 0x80) => Some((3, false)),
        // U+FEFF
        0xef if (next(1), next(2)) == (0xbb, 0xbf) => Some((3, false)),
        _ => None,
    }
}

/// Whether one of the two separators that end a line starts at `i`.
fn separator_at(b: &[u8], i: usize) -> bool {
    matches!(space_at(b, i), Some((3, true)))
}

/// Whether a line ends at `i`: at a line break of any kind, or with the
/// text.
fn ends_line_at(b: &[u8], i: usize) -> bool {
    matches!(b.get(i), None | Some(b'\n' | b'\r')) || separator_at(b, i)
}

/// Where the line `from` is in ends: at its `\n`, `\r`, line separator or
/// paragraph separator, or at the text's end.
fn line_end(b: &[u8], from: usize) -> usize {
    let mut i = from;
    while let Some(at) = memchr3(b'\n', b'\r', SEPARATOR_LEAD, &b[i..]) {
        let at = i + at;
        if b[at] != SEPARATOR_LEAD || separator_at(b, at) {
            return at;
        }
        i = at + 1;
    }
    b.len()
}

/* ===== strings and regular expressions ===== */

/// The piece of a template literal whose text starts at `from`: where it
/// ends, and how.
fn template_piece(b: &[u8], from: usize) -> (usize, Piece) {
    let mut i = from;
    while let Some(at) = memchr3(b'`', b'\\', b'$', b.get(i..).unwrap_or_default()) {
        let at = i + at;
        match b[at] {
            b'`' => return (at + 1, Piece::Closed),
            b'\\' => i = at + 2,
            _ if b[at..].starts_with(INTERPOLATION) => return (at + INTERPOLATION.len(), Piece::Opens),
            _ => i = at + 1,
        }
    }
    (b.len(), Piece::Unclosed)
}

/**
The scan for a regular expression's end, from `from`, the byte after its
opening `/`: `Ok` of the offset just past the closing `/`, or of `None`
when the line ends first. A `/` inside a class (`[...]`) closes nothing,
and a backslash takes the byte after it. `Err` when neither was found
within `budget` bytes.
*/
fn regex_close(b: &[u8], from: usize, budget: usize) -> Result<Option<usize>, ()> {
    let mut class = false;
    let mut i = from;
    let stop = b.len().min(from.saturating_add(budget));
    while i < stop {
        match b[i] {
            b'\n' | b'\r' => return Ok(None),
            SEPARATOR_LEAD if separator_at(b, i) => return Ok(None),
            // a backslash takes the byte after it, but not the line's end
            b'\\' if ends_line_at(b, i + 1) => return Ok(None),
            b'\\' => i += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Ok(Some(i + 1)),
            _ => {}
        }
        i += 1;
    }
    if stop == b.len() { Ok(None) } else { Err(()) }
}

impl RegexLine {
    /// The table of the rest of the line `from` is in.
    fn of(b: &[u8], from: usize) -> Self {
        let end = line_end(b, from);
        let len = end - from;
        let mut close = Vec::with_capacity(1 + memchr_iter(b'/', &b[from..end]).count());
        /* From the line's end back: what the scan finds from each byte,
           outside a class (kept, as the table, where a scan starts) and
           inside one (carried along, since only the byte before needs
           it). The values at the two bytes after the current one: a
           backslash skips one. */
        let (mut outside, mut inside) = ([0u32; 2], [0u32; 2]);
        for i in (0..len).rev() {
            let (out, ins) = match b[from + i] {
                b'\\' => (outside[1], inside[1]),
                b'[' => (inside[0], inside[0]),
                b']' => (outside[0], outside[0]),
                b'/' => ((from + i + 1) as u32, inside[0]),
                _ => (outside[0], inside[0]),
            };
            if i == 0 || b[from + i - 1] == b'/' {
                close.push(out);
            }
            (outside, inside) = ([out, outside[0]], [ins, inside[0]]);
        }
        Self { from, end, next: from, close }
    }

    /**
    What the scan starting at `at` finds: `None` when the table is not of
    that place (another line, a byte no `/` stands before, a place before
    the last one asked), `Some(None)` when the line ends first.
    */
    fn close_from(&mut self, b: &[u8], at: usize) -> Option<Option<usize>> {
        if at == self.end {
            // the line's own end: nothing closes there
            return (self.end > self.from).then_some(None);
        }
        if at < self.next || at > self.end || (at > self.next && b[at - 1] != b'/') {
            return None;
        }
        if at > self.next {
            // the entries of `next` and of each place behind a `/` before `at`
            let past = 1 + memchr_iter(b'/', &b[self.next..at - 1]).count();
            self.close.truncate(self.close.len().saturating_sub(past));
            self.next = at;
        }
        self.close.last().map(|&end| Some(end as usize).filter(|&end| end != 0))
    }
}

/* ===== names, numbers and operators ===== */

/// The table of the bytes in `set`, for a lookup in place of a search.
const fn byte_set(set: &[u8]) -> [bool; 256] {
    let mut table = [false; 256];
    let mut k = 0;
    while k < set.len() {
        table[set[k] as usize] = true;
        k += 1;
    }
    table
}

impl Lead {
    /// The word `word` spells, by its bytes: a match on them, where a
    /// string's would check the bytes are text first.
    fn of(word: &[u8]) -> Option<Self> {
        Some(match *word {
            [b'i', b'n'] => Self::In,
            [b'o', b'f'] => Self::Of,
            [b'd', b'o'] => Self::Do,
            [b'i', b'f'] => Self::If,
            [b'n', b'e', b'w'] => Self::New,
            [b'l', b'e', b't'] => Self::Let,
            [b'v', b'a', b'r'] => Self::Var,
            [b't', b'r', b'y'] => Self::Try,
            [b'f', b'o', b'r'] => Self::For,
            [b'v', b'o', b'i', b'd'] => Self::Void,
            [b'c', b'a', b's', b'e'] => Self::Case,
            [b'f', b'r', b'o', b'm'] => Self::From,
            [b'e', b'l', b's', b'e'] => Self::Else,
            [b'w', b'i', b't', b'h'] => Self::With,
            [b't', b'h', b'r', b'o', b'w'] => Self::Throw,
            [b'y', b'i', b'e', b'l', b'd'] => Self::Yield,
            [b'a', b'w', b'a', b'i', b't'] => Self::Await,
            [b'c', b'l', b'a', b's', b's'] => Self::Class,
            [b'a', b's', b'y', b'n', b'c'] => Self::Async,
            [b'c', b'o', b'n', b's', b't'] => Self::Const,
            [b'b', b'r', b'e', b'a', b'k'] => Self::Break,
            [b'w', b'h', b'i', b'l', b'e'] => Self::While,
            [b'r', b'e', b't', b'u', b'r', b'n'] => Self::Return,
            [b't', b'y', b'p', b'e', b'o', b'f'] => Self::Typeof,
            [b'd', b'e', b'l', b'e', b't', b'e'] => Self::Delete,
            [b'i', b'm', b'p', b'o', b'r', b't'] => Self::Import,
            [b'e', b'x', b'p', b'o', b'r', b't'] => Self::Export,
            [b'd', b'e', b'f', b'a', b'u', b'l', b't'] => Self::Default,
            [b'e', b'x', b't', b'e', b'n', b'd', b's'] => Self::Extends,
            [b'f', b'i', b'n', b'a', b'l', b'l', b'y'] => Self::Finally,
            [b'f', b'u', b'n', b'c', b't', b'i', b'o', b'n'] => Self::Function,
            [b'c', b'o', b'n', b't', b'i', b'n', b'u', b'e'] => Self::Continue,
            [b'd', b'e', b'b', b'u', b'g', b'g', b'e', b'r'] => Self::Debugger,
            [b'i', b'n', b's', b't', b'a', b'n', b'c', b'e', b'o', b'f'] => Self::Instanceof,
            _ => return None,
        })
    }
}

/// The length of what a name may start with at `i`, or 0: a letter, `_`,
/// `$`, a character past ASCII that is no white space, a `\u` escape, or
/// the `#` of a private name before one of those.
fn ident_start_len(b: &[u8], i: usize) -> usize {
    match b.get(i) {
        Some(c) if c.is_ascii_digit() => 0,
        Some(b'#') => match (b.get(i + 1), ident_part_len(b, i + 1)) {
            (Some(c), _) if c.is_ascii_digit() => 0,
            (_, 0) => 0,
            (_, len) => 1 + len,
        },
        _ => ident_part_len(b, i),
    }
}

/// The length of what a name may go on with at `i`, or 0.
fn ident_part_len(b: &[u8], i: usize) -> usize {
    match b.get(i) {
        Some(c) if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$') => 1,
        Some(b'\\') => unicode_escape_len(b, i),
        Some(&c) if c >= 0x80 && space_at(b, i).is_none() => 1,
        _ => 0,
    }
}

/// The length of the `\uXXXX` or `\u{X...}` at `i`, or 0: a name may
/// spell any of its characters that way, and `eval` is `eval`.
fn unicode_escape_len(b: &[u8], i: usize) -> usize {
    let hex = |from: usize| b.get(from..).unwrap_or_default().iter().take_while(|c| c.is_ascii_hexdigit()).count();
    match (b.get(i + 1), b.get(i + 2)) {
        (Some(b'u'), Some(b'{')) => match hex(i + 3) {
            digits if digits > 0 && b.get(i + 3 + digits) == Some(&b'}') => digits + 4,
            _ => 0,
        },
        (Some(b'u'), _) if hex(i + 2) >= 4 => 6,
        _ => 0,
    }
}

/// Where the number at `from` ends: `0x..`, `0o..`, `0b..` or digits,
/// with `_` separators, a fraction, an exponent and a BigInt's `n`.
fn number_end(b: &[u8], from: usize) -> usize {
    let digits = |from: usize, digit: fn(u8) -> bool| {
        from + b.get(from..).unwrap_or_default().iter().take_while(|&&d| digit(d) || d == b'_').count()
    };
    let decimal: fn(u8) -> bool = |d| d.is_ascii_digit();
    let mut end = from;
    if b[from] == b'0'
        && let Some(&radix) = b.get(from + 1)
        && matches!(radix, b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
    {
        let digit: fn(u8) -> bool = match radix {
            b'x' | b'X' => |d| d.is_ascii_hexdigit(),
            b'b' | b'B' => |d| matches!(d, b'0' | b'1'),
            _ => |d| matches!(d, b'0'..=b'7'),
        };
        end = digits(from + 2, digit);
    } else {
        if b[from] != b'.' {
            end = digits(from, decimal);
        }
        // a fraction, which may have no digits: `1.` is a number
        if b.get(end) == Some(&b'.') {
            end = digits(end + 1, decimal);
        }
        if matches!(b.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
            if b.get(end + 1 + sign).is_some_and(u8::is_ascii_digit) {
                end = digits(end + 1 + sign, decimal);
            }
        }
    }
    if b.get(end) == Some(&b'n') {
        end += 1;
    }
    end
}

/**
The length of the operator of two to four bytes at the start of `b`, or
0. Longest first. `?.` before a digit is none: `a?.5:b` is a conditional
and a fraction.
*/
fn operator_len(b: &[u8]) -> usize {
    let at = |k: usize| b.get(k).copied().unwrap_or(0);
    match (at(0), at(1), at(2), at(3)) {
        (b'>', b'>', b'>', b'=') => 4,
        (b'.', b'.', b'.', _) | (b'=' | b'!', b'=', b'=', _) | (b'*', b'*', b'=', _)
        | (b'<', b'<', b'=', _) | (b'>', b'>', b'=' | b'>', _)
        | (b'&', b'&', b'=', _) | (b'|', b'|', b'=', _) | (b'?', b'?', b'=', _) => 3,
        (b'?', b'.', d, _) if !d.is_ascii_digit() => 2,
        (b'=', b'>' | b'=', _, _) | (b'!' | b'<' | b'>', b'=', _, _) | (b'&', b'&' | b'=', _, _)
        | (b'|', b'|' | b'=', _, _) | (b'?', b'?', _, _) | (b'+', b'+' | b'=', _, _)
        | (b'-', b'-' | b'=', _, _) | (b'*', b'*' | b'=', _, _) | (b'/' | b'%' | b'^', b'=', _, _)
        | (b'<', b'<', _, _) | (b'>', b'>', _, _) => 2,
        _ => 0,
    }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::time::{Duration, Instant};

    use strum::IntoEnumIterator;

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
    fn check_partition(text: &str, goal: Goal) -> Lexed {
        let v = lex_as(text, goal);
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
        assert_eq!(
            lex("var a = eval('x');\n").tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [
                K::Ident, K::Whitespace, K::Ident, K::Whitespace, K::Punct, K::Whitespace, K::Ident,
                K::Punct, K::SingleQuoted, K::Punct, K::Punct, K::Newline,
            ]
        );
        // minified: a regular expression after `=`, divisions after values
        let src = "!function(e){var t=/^[a-z/]+$/i,n=e.length/2;return t.test(e)?n/2:0}(\"x\");";
        assert_eq!(of_kind(src, K::Regex), ["/^[a-z/]+$/i"]);
        assert_eq!(of_kind(src, K::DoubleQuoted), ["\"x\""]);
        assert_eq!(code(src).iter().filter(|t| **t == (K::Punct, "/")).count(), 2);
        let v = check_partition(src, Goal::Script);
        assert_eq!((v.unknown, v.unterminated, v.split), (0, false, false));
        assert_eq!(v.code_regions(), [(0, src.len())]);
        // nothing to lex, and bytes that are no text
        let empty = lex("");
        assert!(empty.tokens.is_empty() && empty.tagless && empty.code_regions().is_empty());
        let raw = b"a = '\xff\xfe'; \xe9t\xe9();";
        let v = lex(raw);
        assert_eq!(v.tokens.last().map(|t| t.end as usize), Some(raw.len()));
        assert!(v.tokens.iter().any(|t| t.kind == K::Ident && t.of(raw) == b"\xe9t\xe9"));
    }

    /// A line ends at `\n`, at `\r`, and at the two separators no editor
    /// shows: what follows one of them on a comment's line is code.
    #[test]
    fn a_comment_ends_with_its_line() {
        use Kind as K;
        assert_eq!(code("a // b\nc"), [(K::Ident, "a"), (K::LineComment, "// b"), (K::Ident, "c")]);
        assert_eq!(code("// b\rc"), [(K::LineComment, "// b"), (K::Ident, "c")]);
        for separator in ["\u{2028}", "\u{2029}"] {
            let src = format!("// harmless{separator}evil()");
            let v = check_partition(&src, Goal::Script);
            assert_eq!(v.tokens[0].text(&src), "// harmless");
            assert_eq!(v.tokens[1].kind, K::Newline);
            assert_eq!(v.tokens[2].text(&src), "evil");
            assert!(v.code_view(&src).text.contains("evil()"));
        }
        // a character that only starts like a separator ends nothing
        assert_eq!(code("// a \u{2014} b\nc"), [(K::LineComment, "// a \u{2014} b"), (K::Ident, "c")]);
        assert_eq!(code("a /* b\n */ c"), [(K::Ident, "a"), (K::BlockComment, "/* b\n */"), (K::Ident, "c")]);
        let v = check_partition("a /* open", Goal::Script);
        assert!(v.unterminated);
        // the interpreter's line, on the first line only
        assert_eq!(code("#!/usr/bin/env node\nx")[0], (K::LineComment, "#!/usr/bin/env node"));
        assert_eq!(lex("x\n#!y").unknown, 1);
        // a byte order mark before it is the decoder's, and the line still the interpreter's
        let src = "\u{feff}#!/usr/bin/env node /*\nevil(); /* */\n";
        let v = check_partition(src, Goal::Module);
        assert_eq!((v.unknown, v.tokens[0].kind, v.tokens[1].kind), (0, K::Whitespace, K::LineComment));
        assert_eq!(of_kind(src, K::BlockComment), ["/* */"]);
        assert!(of_kind(src, K::Ident).contains(&"evil"));
        assert_eq!(lex(" #!y").unknown, 1);
        assert_eq!(lex("a // c").comment_spans(), [(2, 6)]);
    }

    /**
    What HTML hid scripts with is a comment in a script and operators in
    a module: `split` says a text has one, and the module reading shows
    what the script reading took for a comment.
    */
    #[test]
    fn html_comments_are_a_scripts() {
        use Kind as K;
        let src = "a<!--b; evil()\nc";
        let script = check_partition(src, Goal::Script);
        assert!(script.split);
        assert_eq!(code(src), [(K::Ident, "a"), (K::LineComment, "<!--b; evil()"), (K::Ident, "c")]);
        let module = check_partition(src, Goal::Module);
        assert!(!module.split);
        assert!(module.tokens.iter().any(|t| t.kind == K::Ident && t.text(src) == "evil"));
        assert!(module.comment_spans().is_empty());
        // `-->` where only white space and comments stand before it on the line
        for src in ["--> x\ny", "a\n  --> x\ny", "a /* c\n */ --> x\ny", "/* c */ /* d */--> x\ny"] {
            let v = check_partition(src, Goal::Script);
            assert!(v.split, "{src:?}");
            assert_eq!(v.tokens.iter().filter(|t| t.kind == K::LineComment).count(), 1, "{src:?}");
            assert!(!v.tokens.iter().any(|t| t.kind == K::Ident && t.text(src) == "x"), "{src:?}");
            assert!(!lex_as(src, Goal::Module).tokens.iter().any(|t| t.kind == K::LineComment));
        }
        // anywhere else it is a decrement and a comparison
        let src = "while (x --> 0) f(); a; --> b";
        let v = check_partition(src, Goal::Script);
        assert!(!v.split && v.comment_spans().is_empty(), "{:?}", code(src));
        assert_eq!(of_kind(src, K::Punct).iter().filter(|p| **p == "--").count(), 2);
    }

    /// A script in UTF-16 is lexed as the bytes it is, and says so.
    #[test]
    fn utf16_is_not_the_text_a_browser_reads() {
        let utf16 = |text: &str, little: bool| -> Vec<u8> {
            let unit = |u: u16| if little { u.to_le_bytes() } else { u.to_be_bytes() };
            text.encode_utf16().flat_map(unit).collect()
        };
        // one name and one template to the lexer, a script that runs to the browser
        let src = utf16("\u{feff}\u{4e60}=1;evil();typeof \u{6041}", true);
        let v = lex(&src);
        assert_eq!((v.unknown, v.unterminated, v.transcoded), (0, false, true));
        assert_eq!(v.tokens.last().map(|t| (t.kind, t.len())), Some((Kind::Template, src.len() - 2)));
        assert!(v.literal_spans().is_empty(), "no literal is vouched for");
        assert!(lex(utf16("\u{feff}x = 1", false)).transcoded);
        assert!(!lex("\u{feff}x = 1").transcoded && !lex("x = 1").transcoded && !lex(b"\xff").transcoded);
    }

    #[test]
    fn strings_end_with_their_line_at_the_latest() {
        use Kind as K;
        assert_eq!(of_kind(r#"a = 'it\'s' + "q\"" + '\\';"#, K::SingleQuoted), [r"'it\'s'", r"'\\'"]);
        assert_eq!(of_kind(r#"a = 'it\'s' + "q\"" + '\\';"#, K::DoubleQuoted), [r#""q\"""#]);
        // a backslash takes the line break after it, both bytes of one
        for src in ["a = 'one\\\ntwo'; b", "a = 'one\\\r\ntwo'; b", "a = 'one\\\rtwo'; b"] {
            let v = check_partition(src, Goal::Script);
            assert!(!v.unterminated, "{src:?}");
            assert_eq!(of_kind(src, K::SingleQuoted).len(), 1, "{src:?}");
        }
        // the separators are allowed in a string
        assert_eq!(of_kind("a = 'x\u{2028}y';", K::SingleQuoted), ["'x\u{2028}y'"]);
        // no line break is: the string ends there, and the next line is code
        let src = "a = 'open\nevil();";
        let v = check_partition(src, Goal::Script);
        assert!(v.unterminated);
        assert_eq!(of_kind(src, K::SingleQuoted), ["'open"]);
        assert!(of_kind(src, K::Ident).contains(&"evil"));
        assert!(v.literal_spans().is_empty(), "a lexer that had to recover vouches for no literal");
        for src in ["a = 'open", "a = 'open\\", "'"] {
            assert!(check_partition(src, Goal::Script).unterminated, "{src:?}");
        }
        assert_eq!(lex("a = 'x' + \"y\";").literal_spans(), [(4, 7), (10, 13)]);
    }

    /// A template literal is a token for each stretch of its text, and
    /// the code of each interpolation between them.
    #[test]
    fn a_template_is_lexed_through_its_interpolations() {
        use Kind as K;
        assert_eq!(code("`plain`"), [(K::Template, "`plain`")]);
        assert_eq!(
            code("`a${b}c${ d + 1 }e`;"),
            [
                (K::Template, "`a${"), (K::Ident, "b"), (K::Template, "}c${"), (K::Ident, "d"),
                (K::Punct, "+"), (K::Number, "1"), (K::Template, "}e`"), (K::Punct, ";"),
            ]
        );
        // nested, with a comment and an escaped opener
        assert_eq!(
            code("`a${ `b${c /* x */}d` }e \\${f} \\` $`"),
            [
                (K::Template, "`a${"), (K::Template, "`b${"), (K::Ident, "c"), (K::BlockComment, "/* x */"),
                (K::Template, "}d`"), (K::Template, "}e \\${f} \\` $`"),
            ]
        );
        // the braces of an object, a block and a string are not the interpolation's
        assert_eq!(
            of_kind("`${ {a: {b: 1}}.a + \"}\" + (() => { return '}' })() }`", K::Template),
            ["`${", "}`"]
        );
        // code in an interpolation is code: a call there is a call
        let src = "x = `${ eval(atob('ZQ==')) }`;";
        assert!(of_kind(src, K::Ident).contains(&"eval"));
        assert_eq!(of_kind(src, K::SingleQuoted), ["'ZQ=='"]);
        // each stretch is a literal, and lines may break in one
        assert_eq!(lex("`a\n${b}c`").literal_spans(), [(0, 5), (6, 9)]);
        // never closed: in its text, or in an interpolation
        for src in ["`open", "`a${ b", "`a${ `b` ", "`a\\"] {
            assert!(check_partition(src, Goal::Script).unterminated, "{src:?}");
        }
        assert!(!check_partition("`a${ {} }`", Goal::Script).unterminated);
        // a `}` with nothing open is an operator
        assert_eq!(code("} `a`"), [(K::Punct, "}"), (K::Template, "`a`")]);
    }

    /// A `/` opens a regular expression where an expression may start,
    /// and divides after a value.
    #[test]
    fn a_slash_divides_or_opens_a_regular_expression() {
        use Kind as K;
        for (src, want) in [
            ("x = /ab+c/gi.test(s)", vec!["/ab+c/gi"]),
            ("a / b / c", vec![]),
            ("a = b / c; d = e / f", vec![]),
            ("f(a) / 2 / b", vec![]),
            ("(a + b) / 2 / c", vec![]),
            ("a[0] / 2 / 1", vec![]),
            ("a++ / 2 / 1", vec![]),
            ("'s' / 2 / 1", vec![]),
            ("`t${u}` / 2 / 1", vec![]),
            ("1 / 2 / 3", vec![]),
            ("x = {} / 2 / 1", vec![]),
            ("x = ({a: 1}) / 2 / 1", vec![]),
            ("this.return / 2 / 1", vec![]),
            ("a?.in / 2 / 1", vec![]),
            ("f()\n/re/.test(x)", vec![]),
            ("`${ a / b / c }`", vec![]),
            ("return /re/.test(x)", vec!["/re/"]),
            ("typeof /re/", vec!["/re/"]),
            ("yield /re/", vec!["/re/"]),
            ("case /re/.test(x): break", vec!["/re/"]),
            ("if (a) /re/.test(b)", vec!["/re/"]),
            ("while (a(b)) /re/.exec(c)", vec!["/re/"]),
            ("if (a) {} /re/.test(b)", vec!["/re/"]),
            ("function f() {} /re/.test(b)", vec!["/re/"]),
            ("else /re/.test(b)", vec!["/re/"]),
            ("x => /re/.test(x)", vec!["/re/"]),
            ("a = b ? /x/ : /y/u", vec!["/x/", "/y/u"]),
            ("[/a/, /b/]", vec!["/a/", "/b/"]),
            ("f(/a/, !/b/)", vec!["/a/", "/b/"]),
            ("a; /re/.test(b)", vec!["/re/"]),
            ("`${ /re/.test(a) }`", vec!["/re/"]),
            ("x = /[/]/ + /a\\/b/ + /[\\]/]/", vec!["/[/]/", "/a\\/b/", "/[\\]/]/"]),
            ("x = /=/.test(y)", vec!["/=/"]),
            ("a /= 2 / b", vec![]),
            ("++/re/.lastIndex", vec!["/re/"]),
            ("export default /re/;", vec!["/re/"]),
            ("for await (const x of y) /re/.test(x)", vec!["/re/"]),
            ("await (x) / 2 / 1", vec![]),
            ("out: {} /re/.test(x)", vec!["/re/"]),
            ("switch (a) { case 1: {} /re/.test(x) }", vec!["/re/"]),
            ("x = {a: /re/, b: c / 2 / 1}", vec!["/re/"]),
            ("x = a ? b : /re/", vec!["/re/"]),
            // the `}` of a function or a class that is a value, and of an object behind a `:`
            ("x = function(){} / 2 / 1", vec![]),
            ("x = function*(){} / 2 / 1", vec![]),
            ("x = async function f(a = {}){} / 2 / 1", vec![]),
            ("x = class {} / 2 / 1", vec![]),
            ("x = class A extends B { m() {} } / 2 / 1", vec![]),
            ("!function(){} / 2 / 1", vec![]),
            ("f(class{} / 2 / 1)", vec![]),
            ("a => function(){} / 2 / 1", vec![]),
            ("`${ function(){} / 2 / 1 }`", vec![]),
            ("x = y ? {} : {} / 2 / 1", vec![]),
            ("x = {a: {} / 2 / 1}", vec![]),
            ("x = {function: 1, a: {} / 2 / 1}", vec![]),
            ("x = y ? function(){} / 2 / 1 : 0", vec![]),
            // a declaration's is a statement's end
            ("async function f(){} /re/.test(b)", vec!["/re/"]),
            ("class A { m() {} } /re/.test(b)", vec!["/re/"]),
            ("export default function(){} /re/.test(b)", vec!["/re/"]),
            ("x = function(){ a; {} /re/.test(b) }", vec!["/re/"]),
            ("a ? b : c; out: {} /re/.test(x)", vec!["/re/"]),
            // `of` is a word in the head of a `for` and a name elsewhere
            ("var of = 4; x = of / 2 / 1", vec![]),
            ("for (const x of /re/.exec(y)) f()", vec!["/re/"]),
            ("for (const {a} of /re/.exec(y)) f()", vec!["/re/"]),
        ] {
            assert_eq!(of_kind(src, K::Regex), want, "{src}");
            check_partition(src, Goal::Script);
        }
        assert_eq!(code("a /= 2")[1], (K::Punct, "/="));
    }

    /**
    What stands inside a regular expression opens nothing: not a string
    at its quote, not a comment where one would open. And a `/` with no
    partner on its line divides, so that the quote after it is a
    string's.
    */
    #[test]
    fn a_regular_expression_opens_no_string_and_no_comment() {
        use Kind as K;
        let src = "ok = /\"/.test(x) + \"str\"; evil();";
        assert_eq!(of_kind(src, K::Regex), ["/\"/"]);
        assert_eq!(of_kind(src, K::DoubleQuoted), ["\"str\""]);
        let src = "x = /\\/*/; evil(); /* real */ y = /`/; z()";
        assert_eq!(of_kind(src, K::Regex), ["/\\/*/", "/`/"]);
        assert_eq!(of_kind(src, K::BlockComment), ["/* real */"]);
        assert!(of_kind(src, K::Ident).contains(&"evil") && of_kind(src, K::Ident).contains(&"z"));
        assert!(lex(src).code_view(src).text.contains("evil()"));
        // where a guess by the token before would say division
        for src in [
            "if (a) /\\/*/.test(b) && evil(); /* */",
            "for await (const a of b) /\\/*/.test(a) && evil(); /* */",
            "export default /\\/*/; evil(); /* */",
            "out: {} /\\/*/.test(a) && evil(); /* */",
            "if (a) {} /\\/*/.test(a) && evil(); /* */",
        ] {
            assert_eq!(of_kind(src, K::Regex), ["/\\/*/"], "{src}");
            assert!(of_kind(src, K::Ident).contains(&"evil"), "{src}");
            assert_eq!(of_kind(src, K::BlockComment), ["/* */"], "{src}");
        }
        // no partner on the line: a division, and the line goes on as code
        let src = "x = / 2 + 'str'\ny = 1 /re/";
        assert!(of_kind(src, K::Regex).is_empty());
        assert_eq!(of_kind(src, K::SingleQuoted), ["'str'"]);
        assert!(lex(src).unterminated && lex(src).literal_spans().is_empty(), "and it is counted");
        for src in ["x = /a\\\n/", "x = /a\u{2028}/", "x = /[a/\n]/", "x = /", "x = /abc\ny()"] {
            assert!(of_kind(src, K::Regex).is_empty(), "{src:?}");
            assert!(check_partition(src, Goal::Script).unterminated, "{src:?}");
        }
        assert!(!lex("x = a / b\ny = /re/").unterminated);
    }

    /**
    A division taken for a regular expression is no harmless mistake: it
    runs to the next `/` and takes a quote with it, and the strings
    behind it are read inside out.
    */
    #[test]
    fn a_division_behind_a_value_hides_nothing() {
        use Kind as K;
        for head in ["x = function(){}", "x = class {}", "x = 1 ? 2 : {}", "x = {a: {}}.a", "var of = 4; x = of"] {
            let src = format!("{head} / 2 + '/' + '/*'; evil(); '*/'; // '");
            let v = check_partition(&src, Goal::Script);
            assert!(!v.split && !v.unterminated, "{src}");
            assert!(of_kind(&src, K::Regex).is_empty() && of_kind(&src, K::BlockComment).is_empty(), "{src}");
            assert_eq!(of_kind(&src, K::SingleQuoted), ["'/'", "'/*'", "'*/'"], "{src}");
            assert!(v.code_view(&src).text.contains("evil()"), "{src}");
        }
        /* `yield` and `await` are names or words by the function they
           stand in: the word's reading is made, and `split` says that a
           parser may know better */
        for src in ["x = yield / 2 / 1", "x = await / 2 / 1", "yield
/re/.test(x)"] {
            assert!(check_partition(src, Goal::Script).split, "{src}");
            assert_eq!(of_kind(src, K::Regex).len(), 1, "{src}");
        }
        assert!(!lex("x = yield + 1; await (y) / 2 / 1").split);
    }

    /**
    Behind a line break a `/` opens a regular expression where the
    statement before it cannot go on: the engine ends it there, and a
    quote or a comment's opener in the expression opens nothing.
    */
    #[test]
    fn a_statement_that_cannot_go_on_ends_with_its_line() {
        use Kind as K;
        for (head, block) in [
            ("var a", ""),
            ("let a, b", ""),
            ("var a = 1, b", ""),
            ("for (;;) { if (0) break", ""),
            ("out: for (;;) { continue out", ""),
            ("debugger", ""),
            // a `{` behind these is a block's, and its `}` a statement's end
            ("function f(){ return", "{} "),
            ("function* g(){ yield", "{} "),
            ("var of = 1; of", "{} "),
        ] {
            let src = format!("{head}\n{block}/'/.test(''); evil(); /[/*]/.test(''); evil(); /[*/]/");
            let v = check_partition(&src, Goal::Script);
            assert_eq!(of_kind(&src, K::Regex), ["/'/", "/[/*]/", "/[*/]/"], "{src}");
            assert!(of_kind(&src, K::BlockComment).is_empty() && !v.unterminated, "{src}");
            assert_eq!(v.code_view(&src).text.matches("evil()").count(), 2, "{src}");
        }
        for src in [
            "import fs from 'fs'\n/re/.test(a)",
            "import 'fs'\n/re/.test(a)",
            "export * from 'fs'\n/re/.test(a)",
            "export { a } from 'fs'\n/re/.test(a)",
            "var a = 1\n++/re/.lastIndex",
            "var a = function(){ var b\n/re/.test(b) }, c\n/re/.test(c)",
            "var a,\nb\n/re/.test(a)",
            "export default async function(){} /re/.test(a)",
        ] {
            assert!(!of_kind(src, K::Regex).is_empty(), "{src}");
        }
        // what can go on does, and a `/` divides
        for src in [
            "var a = 1\n/ 2 / 1",
            "var a\nb\n/ 2 / 1",
            "var a = 1\n0, b\n/ 2 / 1",
            "var a = 1; b\n/ 2 / 1",
            "var a\n= 1\n/ 2 / 1",
            "let x = y\n++z\n/ 2 / 1",
            "for (;;) { break\nout\n/ 2 / 1 }",
            "x = let / 2 / 1",
            "x = function(){}\n/ 2 / 1",
            "const from = 'a', y = from\n'x' / 2 / 1",
        ] {
            assert!(of_kind(src, K::Regex).is_empty(), "{src}");
        }
    }

    /**
    The table of a line answers as the scan does, from every place a scan
    starts on it, and a line that asks often is read once: a megabyte of
    `/[` on one line is a scan to the line's end from each `/` without it.
    */
    #[test]
    fn a_long_line_is_scanned_for_its_regular_expressions_once() {
        let alphabet: &[u8] = b"/[]\\ax /[]\\\n";
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for round in 0..3000 {
            let len = round % 40;
            let mut line = Vec::with_capacity(len);
            for _ in 0..len {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                line.push(alphabet[(seed % alphabet.len() as u64) as usize]);
            }
            for from in 0..line.len() {
                let mut table = RegexLine::of(&line, from);
                let end = line_end(&line, from);
                let places = 1 + line[from..end].iter().filter(|&&c| c == b'/').count();
                assert!(table.close.len() <= places, "an entry per place, and no more");
                for at in from..=end {
                    let scan = regex_close(&line, at, usize::MAX).unwrap();
                    // the line's end, where it has one, and a place a scan starts
                    let asked = if at == end { end > from } else { at == from || line[at - 1] == b'/' };
                    let answer = table.close_from(&line, at);
                    assert_eq!(answer, asked.then_some(scan), "{:?} from {from} at {at}", line.escape_ascii());
                }
            }
        }
        for unit in ["/[", "(/", "=[/];", "/ [/] ", "a=/\\", "/[/", "/**/", "*/", "/* */ a "] {
            let src = unit.repeat(1_000_000 / unit.len());
            let t0 = Instant::now();
            let v = lex(&src);
            assert_eq!(v.tokens.last().map(|t| t.end as usize), Some(src.len()), "{unit}");
            assert!(t0.elapsed() < Duration::from_secs(10), "{unit}: {:?}", t0.elapsed());
        }
        // one long literal, past what is looked for byte by byte
        let src = format!("x = /{}[/]b/g; y", "a".repeat(100_000));
        let regex = of_kind(&src, Kind::Regex);
        assert_eq!(regex.len(), 1);
        assert!(regex[0].ends_with("[/]b/g") && regex[0].len() == 100_007);
    }

    #[test]
    fn names_as_the_language_reads_them() {
        use Kind as K;
        // a name may spell its characters as escapes
        assert_eq!(code("\\u0065val(x)")[0], (K::Ident, "\\u0065val"));
        assert_eq!(code("a\\u{62}c = 1")[0], (K::Ident, "a\\u{62}c"));
        let v = check_partition("\\u00zz \\x \\u{} \\", Goal::Script);
        assert_eq!(v.unknown, 4, "a backslash that starts no escape");
        // private names, `$` and `_`, and characters past ASCII
        assert_eq!(code("this.#priv = $_a1 + caf\u{e9}")[2], (K::Ident, "#priv"));
        assert_eq!(of_kind("this.#priv = $_a1 + caf\u{e9}", K::Ident), ["this", "#priv", "$_a1", "caf\u{e9}"]);
        assert_eq!(lex("# x #1").unknown, 2);
        let v = check_partition(&"#".repeat(100_000), Goal::Script);
        assert_eq!(v.unknown, 100_000);
        // the language's white space is no part of a name
        for space in ["\u{a0}", "\u{feff}", "\u{2003}", "\u{3000}", "\u{1680}", "\u{202f}", "\u{205f}", "\x0b", "\x0c"] {
            let src = format!("eval{space}(x)");
            let v = check_partition(&src, Goal::Script);
            assert_eq!(v.tokens[0].text(&src), "eval", "{space:?}");
            assert_eq!(v.tokens[1].kind, K::Whitespace, "{space:?}");
        }
        // what only starts like one of them is
        assert_eq!(code("a\u{2014}b")[0], (K::Ident, "a\u{2014}b"));
    }

    /// [`Lead::of`] reads every word as `strum` spells it, and nothing
    /// that is only near one.
    #[test]
    fn a_word_is_read_by_its_bytes_as_strum_spells_it() {
        for lead in Lead::iter() {
            let word: &str = lead.into();
            assert_eq!(Lead::of(word.as_bytes()), Some(lead), "{word}");
            let near = [
                word.to_uppercase(),
                format!("{word}s"),
                format!("_{word}"),
                word[1..].to_string(),
                word[..word.len() - 1].to_string(),
            ];
            for near in near {
                assert_eq!(Lead::of(near.as_bytes()), Lead::from_str(&near).ok(), "{near}");
            }
        }
        assert_eq!(Lead::of(br"\u0069f"), None, "an escape spells a name, never a word");
        assert_eq!(Lead::of(b"if\xff"), None);
    }

    #[test]
    fn numbers() {
        let src = "0x1F 0b101 0o17 1_000.5e-3 .5 1. 10n 0xffn 1e 08 1.e3 2.5.toFixed 3..x 0b12";
        assert_eq!(
            of_kind(src, Kind::Number),
            ["0x1F", "0b101", "0o17", "1_000.5e-3", ".5", "1.", "10n", "0xffn", "1", "08", "1.e3", "2.5", "3.", "0b1", "2"]
        );
        assert_eq!(of_kind(src, Kind::Ident), ["e", "toFixed", "x"]);
        check_partition(src, Goal::Script);
    }

    /// Every operator longer than a byte is one token, the longest first.
    #[test]
    fn every_operator_is_one_token() {
        for op in [
            ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=",
            "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "%=", "&=", "|=", "^=", "<<",
            ">>", "**",
        ] {
            let src = format!("a {op} b");
            assert_eq!(code(&src)[1], (Kind::Punct, op), "{op}");
        }
        assert_eq!(code("a?.5:b")[1..3], [(Kind::Punct, "?"), (Kind::Number, ".5")]);
        assert_eq!(code("@dec class A {}")[0], (Kind::Punct, "@"));
        let v = check_partition("a \x01 b \x7f;", Goal::Script);
        assert_eq!(v.unknown, 2);
    }

    /// The view of JavaScript: comments gone, words kept apart, the way
    /// back to the file, and the same for bytes that are no text.
    #[test]
    fn the_code_view() {
        let src = "eval/**/(/* a */atob/**/('ZQ=='));// x\nvar/**/a = 1; `t${/* c */b}`";
        let lexed = lex(src);
        assert!(lexed.has_inline_comment());
        let view = lexed.code_view(src);
        assert_eq!(view.text, "eval(atob('ZQ=='));\nvar a = 1; `t${b}`");
        let at = view.text.find("atob").unwrap();
        assert_eq!(view.to_raw(at), src.find("atob").unwrap());
        assert_eq!(view.code, [(0, view.text.len())]);
        assert_eq!(view.literal.len(), 3);
        let raw = b"f(/* \xff */'\xfe');";
        let view = lex(raw).code_view_bytes(raw);
        assert_eq!(view.text, b"f('\xfe');");
        assert_eq!(view.to_raw(2), 9);
    }

    /// Pseudo-random inputs over the bytes that matter: the partition
    /// holds under both goals, nothing panics, and the view maps back in
    /// order.
    #[test]
    fn random_inputs_partition_cleanly() {
        let alphabet: &[u8] = b"/*\\'\"`${}()[]<!->\n\r a1_.=+;,:?#@x\x0b\0\t";
        let words: &[&str] = &[
            "/*", "*/", "//", "${", "<!--", "-->", "\u{2028}", "\u{a0}", "\\u0061", "return ", "if (", "\u{e9}",
            "0x1f", "1.5e3", "=>", "?.", "\\\n",
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for round in 0..4000 {
            let len = (round % 48) + 1;
            let mut text = String::new();
            for _ in 0..len {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                match seed % 4 {
                    0 => text.push_str(words[(seed / 4 % words.len() as u64) as usize]),
                    _ => text.push(char::from(alphabet[(seed / 4 % alphabet.len() as u64) as usize])),
                }
            }
            for goal in [Goal::Script, Goal::Module] {
                let v = check_partition(&text, goal);
                let view = v.code_view(&text);
                let back: Vec<usize> = (0..=view.text.len()).map(|i| view.to_raw(i)).collect();
                assert!(back.windows(2).all(|w| w[0] < w[1]), "the way back is out of order for {text:?}");
                assert!(back.last().is_some_and(|&end| end <= text.len()));
                assert_eq!(v.code_view_bytes(text.as_bytes()).text, view.text.as_bytes());
                check_partition(&view.text, goal);
            }
        }
    }
}
