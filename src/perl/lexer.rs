// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The Perl lexer: [`lex`]. What it reads and why is in the
[module's](crate::perl) docs; the notes here are for whoever changes it.

Perl cannot be lexed without knowing what came before: a `/` divides or
opens a pattern, a `{` opens a block or a hash, a `<` compares or reads
a handle, and `=head1` is documentation only where a statement could
start. perl's own lexer (`toke.c`) answers all of these from one
variable, what it expects next (`PL_expect`), and from the stack of open
brackets, each remembering what to expect when it closes. This is that
lexer, function for function: [`Expect`] is `PL_expect`, a method here is
the `yyl_*` or `scan_*` function it names, and one call of
[`Lexer::token`] is one call of `yylex`, which is what "the token
before" is counted in (`step`, `last_lop`, `last_uni`).

What perl knows and a lexer cannot is which names are subroutines, and
with what prototypes. The ones a file declares itself are remembered
(`subs`); for the rest the reading is perl's for a name it has not seen,
with the one guess [`Lexer::behind_unknown`] makes.

The replacement of a substitution that evaluates (`s///e`) is code, and
perl lexes it as a program of its own once the whole literal has been
found. [`Lexer::code`] does the same on the stretch between the
delimiters, with the expectation, the brackets and the declaration
state of the text around it put aside and brought back.

A heredoc's body starts on the line after the one that names it, while
the rest of that line is still code. The tokens stay in the order of the
text: the bodies wait in `bodies` until the walk reaches the end of the
line (`gap`), and whatever scans across a line break steps over them.
*/

use std::borrow::Cow;
use std::collections::HashMap;
use std::mem;
use std::str::{self, FromStr};

use memchr::memmem;
use memchr::{memchr, memchr2, memchr3, memrchr};
use strum::EnumString;

use super::words::{Class, Keyword, Operand};
use crate::scan::{BOM, find_byte, ident_end, is_ident_char, is_ident_start, line_break, newline};
use crate::token::{Kind, Lexed, Span, Token};

/* ===== consts and statics ===== */

static FAT_COMMA: &[u8] = b"=>";
/// What a heredoc is named behind.
static HEREDOC: &[u8] = b"<<";
/// What opens code in a literal that interpolates.
static INTERPOLATED: [&[u8]; 2] = [b"@{", b"${"];
static PACKAGE_SEP: &[u8] = b"::";
/// What a line starts with to end the documentation above it, when no
/// letter follows.
static POD_END: &[u8] = b"\n=cut";
static CORE: &[u8] = b"CORE";
/// The package a file starts in.
static MAIN: &[u8] = b"main";
/// The pragma that declares a name a constant: a sub that takes nothing.
static CONSTANT: &[u8] = b"constant";
static SUB: &[u8] = b"sub";
static UNDERSCORE: &[u8] = b"_";
static YADA: &[u8] = b"...";
/// `<<>>`, the readline that opens no file by its name's magic.
static DOUBLE_DIAMOND: &[u8] = b"<<>>";
/// What ends a default in a signature besides `=`.
static SIGNATURE_DEFAULTS: [&[u8]; 2] = [b"//=", b"||="];

/// The delimiters that close with their mirror image, and those images.
const OPENERS: &[u8] = b"([{<";
static CLOSERS: &[u8] = b")]}>";
/// The letters that test a file behind a `-`.
const FILE_TESTS: &[u8] = b"rwxoRWXOezsfdlpSugkbctTBMAC";
/// What a prototype is written in.
const PROTOTYPE: &[u8] = b"$@%&*;+\\[]_";
/// The punctuation that may follow `$^` in a variable's name, beside
/// the capital letters.
const CONTROL_NAMES: &[u8] = b"[\\]^_?";
/// What makes `$#` the last index of an array, beside a name.
const ARRAY_LENGTH: &[u8] = b"{$:+-@";
/// What a field of a format's picture starts with: a line that has one
/// has its arguments on the next.
const FORMAT_FIELDS: &[u8] = b"@^";
/// The flags of a transliteration; a pattern takes any letters.
const TRANS_FLAGS: &[u8] = b"cdsr";
/// The bytes that end the text where they stand as code: control-D and
/// control-Z.
const END_OF_TEXT: [u8; 2] = [0x04, 0x1a];

/// The package separator of perl 4, which perl 5.38 still reads.
const OLD_PACKAGE_SEP: u8 = b'\'';
/// The flag of a substitution that makes its replacement code.
const EVAL_FLAG: u8 = b'e';
/// How deep substitutions inside each other's code are followed.
const CODE_DEPTH: u32 = 8;

/// The pragmas that turn features on and off by name.
static FEATURE: &[u8] = b"feature";
static EXPERIMENTAL: &[u8] = b"experimental";
/// The pragma that says the source is UTF-8.
static UTF8_PRAGMA: &[u8] = b"utf8";
/// The module that is `use experimental 'signatures'`.
static EXPERIMENTAL_SIGNATURES: &[u8] = b"experimental::signatures";
/// What some modules are asked for signatures with (`use Mojo::Base -signatures`).
static SIGNATURES_FLAG: &[u8] = b"-signatures";
/// The bundle of every feature, and of none but the defaults.
static BUNDLE_ALL: &[u8] = b"all";
static QW: &[u8] = b"qw";
/// How far behind a pragma's name its list is read: a list of names,
/// never a page.
const PRAGMA_MAX: usize = 512;

/// What `use v5.10` and later turn on, `use v5.16` and later, `use
/// v5.36` and later (which turns `switch` off again), and `use v5.40`.
const BUNDLE_5_10: Features = Features::of(&[Feature::Say, Feature::State, Feature::Switch]);
const BUNDLE_5_16: Features = BUNDLE_5_10.with(Features::of(&[Feature::Fc, Feature::Evalbytes]));
const BUNDLE_5_36: Features = Features::of(&[
    Feature::Say,
    Feature::State,
    Feature::Fc,
    Feature::Evalbytes,
    Feature::Isa,
    Feature::Signatures,
]);
const BUNDLE_5_40: Features = BUNDLE_5_36.with(Features::of(&[Feature::Try]));
const EVERY_FEATURE: Features = BUNDLE_5_40.with(Features::of(&[Feature::Switch, Feature::Defer, Feature::Class]));
const SIGNATURES: Features = Features::of(&[Feature::Signatures]);
/// `use utf8` is in force: no feature, but scoped as one is.
const UTF8: Features = Features(1 << 14);
/// Signatures are on by a module's word for it (`-signatures`), which
/// is the word of whatever module the file names.
const CLAIMED_SIGNATURES: Features = Features(1 << 15);

/// The first bytes of the byte order marks: a text that starts with one
/// and has no mark is not guessed to be UTF-16 from its NULs.
const UTF16_NOT_FIRST: [u8; 3] = [0xff, 0xfe, 0xef];

/// The most bytes a character takes in UTF-8.
const CHAR_MAX: usize = 4;

/// The token vector's opening reservation, as bytes of source per token.
const BYTES_PER_TOKEN: usize = 4;

/* ===== types ===== */

/// What perl's lexer expects next (`PL_expect`), under perl's names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// An operator: a value has just ended.
    Operator,
    /// A term.
    Term,
    /// A term a sigil or a list operator dereferences: a `{` is a block.
    Ref,
    /// A statement.
    State,
    /// A block.
    Block,
    /// A named sub's attributes or its block.
    AttrBlock,
    /// An anonymous sub's attributes or its block.
    AttrTerm,
    /// A block that is a term (`do {`, `sub {`): an operator follows it.
    TermBlock,
    /// A block a term follows (`try {`).
    BlockTerm,
    /// What `->` dereferences with (`->@*`).
    PostDeref,
    /// A term, but `//` is the defined-or.
    TermOrDor,
}

/// The features of perl that change what its lexer reads, under the
/// names `use feature` knows them by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumString)]
#[strum(serialize_all = "lowercase")]
enum Feature {
    Say,
    State,
    Switch,
    Fc,
    Evalbytes,
    Isa,
    Try,
    Defer,
    Class,
    Signatures,
}

/// The features that are on where the walk stands, as far as the text
/// itself says: none in a file that asks for none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Features(u16);

/// What is known of a subroutine the file declared: what follows a call
/// of it without parentheses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proto {
    /// A list, as for a sub without a prototype.
    List,
    /// Nothing (`()`): an operator follows.
    Nullary,
    /// A block first (`&`).
    Block,
    /// A handle first (`*`).
    Glob,
}

/// Where a declaration (`my`, `our`, `state`, `field`) stands: a `:`
/// right behind what it declares opens attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum My {
    No,
    /// The keyword was just read.
    Declaring,
    /// Inside the parentheses of a list.
    InList,
    /// The variable or the list has ended.
    Declared,
}

/// A signature that is open.
#[derive(Debug, Clone, Copy)]
struct Signature {
    /// A parameter is next, and a sigil alone is one (`$,` is no
    /// variable here).
    parameter: bool,
    /// How many brackets the default being read has open.
    nest: u32,
}

/// What a block changed, to be put back when it closes.
#[derive(Debug, Clone, Copy)]
struct Scope<'a> {
    /// How many brackets are open inside the block.
    depth: usize,
    features: Features,
    package: &'a [u8],
}

/// A quoting delimiter and what closes it.
#[derive(Debug, Clone, Copy)]
struct Delim<'a> {
    open: &'a [u8],
    close: &'a [u8],
}

/// Whether a delimiter of `delim` stands behind a backslash in `text`.
fn has_escaped(text: &[u8], delim: &Delim<'_>) -> bool {
    let mut at = 0;
    while let Some(k) = memchr(b'\\', &text[at..]) {
        let next = &text[at + k + 1..];
        if next.starts_with(delim.open) || next.starts_with(delim.close) {
            return true;
        }
        at += k + 2;
        if at >= text.len() {
            break;
        }
    }
    false
}

/// The second part of a substitution: where it starts and ends between
/// its delimiters, and those.
type Replacement<'a> = (usize, usize, Delim<'a>);

/// A line of the text, its end found only as far as it is read: a
/// look ahead that must not cost the line each time it is made.
struct Line<'a> {
    b: &'a [u8],
    /// Where the line ends, once its break has been read.
    end: usize,
}

/// The text being lexed and what the walk carries along.
struct Lexer<'a> {
    /// The text being walked: all of it, or in the code of a
    /// substitution the text to where that code ends.
    b: &'a [u8],
    /// All of the text.
    whole: &'a [u8],
    out: Lexed,
    expect: Expect,
    /// The braces and square brackets open, innermost last: what to
    /// expect when each closes.
    brackets: Vec<Expect>,
    /// Calls of [`Lexer::token`] so far, counted as perl counts tokens
    /// (a `(` right behind a list operator is not one).
    step: usize,
    /// The step that read the last list operator, and the last unary.
    last_lop: usize,
    last_uni: usize,
    /// What the last named operator takes.
    last_op: Operand,
    my: My,
    signature: Option<Signature>,
    /// The subroutines declared so far, by their package and name.
    subs: HashMap<(&'a [u8], &'a [u8]), Proto>,
    /// From the start of the line after one that named heredocs to the
    /// end of their bodies; unset once the walk is behind it.
    gap: Option<(usize, usize)>,
    /// The bodies of those heredocs, to be given when the gap is
    /// reached.
    bodies: Vec<Token>,
    /// From the end of the last heredoc's name to the end of its line:
    /// there a carriage return breaks the line as a line feed does.
    cr_line: (usize, usize),
    /// For each quote a heredoc's name may stand in (`"`, `'` and the
    /// backtick), a stretch of a line known to hold none that closes.
    no_quote: [(usize, usize); 3],
    /// A stretch of a line known to hold no `>`.
    no_angle: (usize, usize),
    /// How many substitutions' code the walk is inside.
    depth: u32,
    /// The walk is in the arguments of a format, where no other starts.
    in_format: bool,
    /// The delimiters of the substitution whose code the walk is in,
    /// where they stand escaped in that code.
    escaped: Option<Delim<'a>>,
    /// The features the pragmas read so far have turned on.
    features: Features,
    /// The package the walk is in.
    package: &'a [u8],
    /// What was on, and which package it was, before a pragma or a
    /// `package` inside a block changed it: both end with their block.
    scopes: Vec<Scope<'a>>,
    /// The step whose token left the expectation to a guess: a name
    /// perl would have to know, or the block behind one.
    doubt: usize,
    /// The blocks opened behind such a name, by how many brackets were
    /// open with each.
    guessed: Vec<usize>,
}

/* ===== the lexer ===== */

/**
The tokens of `text`, a `&str` or the bytes of a file, read as Perl
source. Never fails and never panics, whatever the input.

```
use minilex::Kind;
use minilex::perl::lex;

let src = "my $n = @list / 2; s/#//g for keys %h; # done";
let lexed = lex(src);
let code: Vec<(Kind, &str)> =
    lexed.tokens.iter().filter(|t| !t.kind.is_space()).map(|t| (t.kind, t.text(src))).collect();
assert_eq!(code, [
    (Kind::Ident, "my"), (Kind::Variable, "$n"), (Kind::Punct, "="), (Kind::Variable, "@list"),
    (Kind::Punct, "/"), (Kind::Number, "2"), (Kind::Punct, ";"),
    (Kind::Regex, "s/#//g"), (Kind::Ident, "for"), (Kind::Ident, "keys"), (Kind::Variable, "%h"),
    (Kind::Punct, ";"), (Kind::LineComment, "# done"),
]);
```
*/
pub fn lex(text: impl AsRef<[u8]>) -> Lexed {
    let b = text.as_ref();
    if Lexed::too_long(b.len()) {
        return Lexed::unaddressable();
    }
    let mut lexer = Lexer {
        b,
        whole: b,
        out: Lexed { tagless: true, ..Lexed::default() },
        expect: Expect::State,
        brackets: Vec::new(),
        step: 1,
        last_lop: 0,
        last_uni: 0,
        last_op: Operand::Any,
        my: My::No,
        signature: None,
        subs: HashMap::new(),
        gap: None,
        bodies: Vec::new(),
        cr_line: (0, 0),
        no_quote: [(0, 0); 3],
        no_angle: (0, 0),
        depth: 0,
        in_format: false,
        escaped: None,
        features: Features::default(),
        package: MAIN,
        scopes: Vec::new(),
        doubt: 0,
        guessed: Vec::new(),
    };
    lexer.out.reserve(b.len() / BYTES_PER_TOKEN);
    lexer.out.transcoded = is_utf16(b);
    lexer.run()
}

impl<'a> Lexer<'a> {
    fn run(mut self) -> Lexed {
        let mut at = 0;
        if self.b.starts_with(BOM) {
            at = self.emit(Kind::Whitespace, 0, BOM.len());
        }
        self.walk(at);
        self.flush();
        self.out
    }

    /// Lexes from `at` to the end of the text.
    fn walk(&mut self, mut at: usize) {
        loop {
            at = self.space(at);
            if at >= self.b.len() {
                break;
            }
            at = self.next(at);
        }
    }

    /// The token at `at`, counted as one; where the next one starts.
    fn next(&mut self, at: usize) -> usize {
        self.step += 1;
        let my = self.my;
        let end = self.token(at);
        // a declaration lasts one token past what it declares
        if self.my == my && matches!(my, My::Declaring | My::Declared) {
            self.my = My::No;
        }
        end
    }

    /**
    Lexes `from..to` as the code it is: the replacement of a
    substitution that evaluates it (`s{...}{ code }e`). The code is a
    text of its own to perl, read after the substitution has been cut
    out of the file, so what does not close in it ends with it.

    `escaped` is the substitution's delimiters where one stands escaped
    in the code. perl takes that backslash out before it reads the
    code, so the bytes lexed here are not quite its program: the
    backslash is a token of its own where it stands between tokens,
    and [`Lexed::split`] says that inside one (`"\/"`) the two differ.
    */
    fn code(&mut self, from: usize, to: usize, escaped: Option<Delim<'a>>) {
        let whole = self.b;
        let outer = mem::replace(&mut self.escaped, escaped);
        self.out.split |= escaped.is_some();
        let expect = self.expect;
        let brackets = mem::take(&mut self.brackets);
        let (my, signature) = (self.my, self.signature.take());
        let (features, package) = (self.features, self.package);
        let (scopes, guessed) = (mem::take(&mut self.scopes), mem::take(&mut self.guessed));
        self.b = &whole[..to];
        self.expect = Expect::State;
        self.my = My::No;
        self.depth += 1;
        // nothing in here stands right behind an operator outside
        self.step += 1;
        self.walk(from);
        self.step += 1;
        self.depth -= 1;
        self.escaped = outer;
        self.b = whole;
        self.expect = expect;
        self.brackets = brackets;
        self.my = my;
        self.signature = signature;
        self.features = features;
        self.package = package;
        self.scopes = scopes;
        self.guessed = guessed;
    }

    /// The byte at `i`, and a NUL past the end: the terminator perl's
    /// own lexer reads there.
    fn at(&self, i: usize) -> u8 {
        self.b.get(i).copied().unwrap_or(0)
    }

    fn starts(&self, i: usize, with: &[u8]) -> bool {
        self.b.get(i..).is_some_and(|rest| rest.starts_with(with))
    }

    /* ----- the frame: tokens, white space, the gap ----- */

    /**
    Give `start..end` to one token of `kind`; where the walk goes on.

    A token that reaches the line break before the bodies of heredocs is
    followed by them, and one that runs across (a string that started on
    the line naming the heredoc) is given in two pieces around them.
    */
    fn emit(&mut self, kind: Kind, start: usize, end: usize) -> usize {
        if end <= start {
            return end;
        }
        // `isn't`, `$'name`: one name to perl 5.38, and no longer to the perls behind it
        if matches!(kind, Kind::Ident | Kind::Variable)
            && let Some(quote) = memchr(OLD_PACKAGE_SEP, &self.b[start..end])
            && is_ident_start(self.at(start + quote + 1))
            && start + quote + 1 < end
        {
            self.out.split = true;
        }
        match self.gap {
            Some((from, to)) if end >= from => {
                debug_assert!(end == from || end >= to, "a token ends inside a heredoc");
                if from > start {
                    self.out.push(kind, start, from);
                }
                self.flush();
                if end > to {
                    self.out.push(kind, to.max(start), end);
                    end
                } else {
                    to
                }
            }
            _ => {
                self.out.push(kind, start, end);
                end
            }
        }
    }

    /// The bodies of the heredocs the line named, now that it has ended.
    fn flush(&mut self) {
        self.out.tokens.append(&mut self.bodies);
        self.gap = None;
    }

    /// An operator of `len` bytes at `i`, and what follows it.
    fn op(&mut self, i: usize, len: usize, expect: Expect) -> usize {
        self.expect = expect;
        self.emit(Kind::Punct, i, i + len)
    }

    fn unknown(&mut self, i: usize) -> usize {
        self.out.unknown += 1;
        self.emit(Kind::Unknown, i, i + 1)
    }

    /// The white space and comments from `at` on, as tokens; where the
    /// next token starts.
    fn space(&mut self, mut at: usize) -> usize {
        let b = self.b;
        loop {
            match b.get(at) {
                Some(&c) if is_space(c) => {
                    let mut end = at + b[at..].iter().take_while(|&&c| is_space(c)).count();
                    if let Some((from, _)) = self.gap
                        && at < from
                    {
                        end = end.min(from);
                    }
                    let breaks = b[at..end].iter().any(|&c| c == b'\n' || c == b'\r');
                    at = self.emit(if breaks { Kind::Newline } else { Kind::Whitespace }, at, end);
                }
                Some(b'#') => at = self.emit(Kind::LineComment, at, self.comment_end(at)),
                _ => return at,
            }
        }
    }

    /// Where the next token starts behind `i`, past white space and
    /// comments (`skipspace`): a look ahead that gives no token.
    fn peek(&self, mut i: usize) -> usize {
        let b = self.b;
        loop {
            match b.get(i) {
                Some(&c) if is_space(c) => {
                    i += 1;
                    if let Some((from, to)) = self.gap
                        && i == from
                        && from < b.len()
                    {
                        i = to;
                    }
                }
                Some(b'#') => i = self.comment_end(i),
                _ => return i,
            }
        }
    }

    /**
    Where the comment at `at` ends: before its line break. Behind the
    name of a heredoc perl rewrites the rest of the line, every carriage
    return to a line feed (`scan_heredoc`, where `PERL_STRICT_CR` is not
    set), so there a carriage return alone ends a comment too.
    */
    fn comment_end(&self, at: usize) -> usize {
        if self.in_cr_line(at) { line_break(self.b, at) } else { comment_end(self.b, at) }
    }

    /// Whether `i` is on the rest of a line behind a heredoc's name.
    fn in_cr_line(&self, i: usize) -> bool {
        self.cr_line.0 <= i && i < self.cr_line.1
    }

    /// Past the white space at `i`, and the comments in it: a `#` that
    /// no white space stands before is not one where this is asked.
    fn past_space(&self, i: usize) -> usize {
        if is_space(self.at(i)) { self.peek(i) } else { i }
    }

    /// `from..to` less the bodies of heredocs that lie in it: the
    /// stretch before them and the one behind, either of which may be
    /// empty.
    fn around_gap(&self, from: usize, to: usize) -> (Span, Span) {
        match self.gap {
            Some((start, end)) if start < to && end > from => ((from, start.max(from)), (end.min(to), to)),
            _ => ((from, to), (to, to)),
        }
    }

    /// Closes the innermost bracket: what to expect behind it, where one
    /// was open. The pragmas of a block end with it.
    fn close(&mut self) -> Option<Expect> {
        let restore = self.brackets.pop();
        let open = self.brackets.len();
        while let Some(scope) = self.scopes.last().filter(|scope| scope.depth > open) {
            (self.features, self.package) = (scope.features, scope.package);
            self.scopes.pop();
        }
        // behind a block that was guessed to be one, what follows is a guess too
        while let Some(&depth) = self.guessed.last().filter(|depth| **depth > open) {
            if depth == open + 1 {
                self.doubt = self.step;
            }
            self.guessed.pop();
        }
        restore
    }

    /// The features that are on from here to the end of the block.
    fn set_features(&mut self, features: Features) {
        if features != self.features {
            self.scope(self.brackets.len());
            self.features = features;
        }
    }

    /// Remembers what is on and which package this is, to be put back
    /// when the block with `depth` brackets open in it closes.
    fn scope(&mut self, depth: usize) {
        if depth > 0 && self.scopes.last().is_none_or(|scope| scope.depth != depth) {
            self.scopes.push(Scope { depth, features: self.features, package: self.package });
        }
    }

    /**
    The package and the name a sub is known by: `Foo::bar` is `bar` of
    `Foo` wherever it is written, and a name alone is of the package the
    walk is in.
    */
    fn sub_key(&self, name: &'a [u8]) -> (&'a [u8], &'a [u8]) {
        match memmem::rfind(name, PACKAGE_SEP) {
            Some(sep) => {
                let package = &name[..sep];
                let package = package.strip_prefix(PACKAGE_SEP).unwrap_or(package);
                (if package.is_empty() { MAIN } else { package }, &name[sep + PACKAGE_SEP.len()..])
            }
            None => (self.package, name),
        }
    }

    fn known(&self, name: &'a [u8]) -> Option<Proto> {
        self.subs.get(&self.sub_key(name)).copied()
    }

    /// Whether what is expected here rests on a guess the token before
    /// made.
    fn doubted(&self) -> bool {
        self.doubt != 0 && self.doubt == self.step - 1
    }

    /// Counts a bracket opened or closed in a signature's default.
    fn nest(&mut self, open: bool) {
        if let Some(signature) = &mut self.signature
            && !signature.parameter
        {
            signature.nest = if open { signature.nest + 1 } else { signature.nest.saturating_sub(1) };
        }
    }

    /* ----- one token ----- */

    /// The token at `i`, with whatever perl reads along with it (the
    /// name behind `sub`, the method behind `->`); where the next one
    /// starts. One call of `yylex`.
    fn token(&mut self, i: usize) -> usize {
        if self.signature.is_some_and(|s| s.parameter) {
            return self.parameter(i);
        }
        let c = self.b[i];
        /* A backslash before a delimiter of the substitution this code
           is in is not in the code perl reads: it is a token, and
           nothing is expected behind it that was not before. */
        if c == b'\\'
            && let Some(delim) = self.escaped
            && (self.b[i + 1..].starts_with(delim.open) || self.b[i + 1..].starts_with(delim.close))
        {
            return self.emit(Kind::Punct, i, i + 1);
        }
        match c {
            b'$' => self.dollar(i),
            b'@' => self.array(i),
            b'%' => self.percent(i),
            b'&' => self.ampersand(i),
            b'*' => self.star(i),
            b'-' => self.hyphen(i),
            b'+' => self.plus(i),
            b'{' => self.left_curly(i),
            b'}' => self.right_curly(i),
            b'[' => {
                self.nest(true);
                self.brackets.push(Expect::Operator);
                self.op(i, 1, Expect::Term)
            }
            b']' => {
                self.nest(false);
                self.close();
                self.op(i, 1, Expect::Operator)
            }
            b'(' => self.left_paren(i),
            b')' => self.right_paren(i),
            b';' => self.op(i, 1, Expect::State),
            b',' => {
                if let Some(signature) = &mut self.signature
                    && signature.nest == 0
                {
                    signature.parameter = true;
                }
                self.op(i, 1, Expect::Term)
            }
            b':' => self.colon(i),
            b'=' => self.equals(i),
            b'<' => self.left_angle(i),
            b'/' => self.slash(i),
            b'.' => self.dot(i),
            b'0'..=b'9' => self.number(i),
            b'\'' | b'"' | b'`' => self.quoted(i),
            b'v' if self.is_vstring(i) => self.number(i),
            // `$a x3`
            b'x' if self.expect == Expect::Operator && self.at(i + 1).is_ascii_digit() => {
                self.expect = Expect::Term;
                self.emit(Kind::Ident, i, i + 1)
            }
            // perl reads no further
            _ if END_OF_TEXT.contains(&c) => self.emit(Kind::Dead, i, self.b.len()),
            _ if is_ident_start(c) => self.word(i),
            _ => self.punct(i),
        }
    }

    /// The operators that are the same wherever they stand.
    fn punct(&mut self, i: usize) -> usize {
        let (next, third) = (self.at(i + 1), self.at(i + 2));
        let len = match self.b[i] {
            b'!' if next == b'=' || next == b'~' => 2,
            b'>' | b'|' if next == self.b[i] && third == b'=' => 3,
            b'>' | b'|' if next == self.b[i] || next == b'=' => 2,
            b'^' if next == b'=' => 2,
            b'~' if next == b'~' && matches!(self.expect, Expect::Operator | Expect::TermOrDor) => 2,
            b'!' | b'>' | b'|' | b'^' | b'~' | b'?' | b'\\' => 1,
            _ => return self.unknown(i),
        };
        self.op(i, len, Expect::Term)
    }

    /* ----- variables ----- */

    /// `$name`, `$#name`, or the `$` that dereferences (`yyl_dollar`).
    fn dollar(&mut self, i: usize) -> usize {
        if self.expect == Expect::PostDeref {
            // `->$*` and `->$#*`
            let sharp = usize::from(self.at(i + 1) == b'#');
            let star = usize::from(self.at(i + 1 + sharp) == b'*');
            return self.op(i, 1 + sharp + star, Expect::Operator);
        }
        let third = self.at(i + 2);
        let length = self.at(i + 1) == b'#' && (is_ident_start(third) || ARRAY_LENGTH.contains(&third));
        let sigil = 1 + usize::from(length);
        let Some(end) = self.variable_end(i + sigil - 1) else {
            return self.op(i, sigil, Expect::Ref);
        };
        self.variable(i, sigil, end);
        self.declared();
        self.expect = Expect::Operator;
        /* A scalar right behind a list operator may be the handle it
           prints to, and then a term follows it: perl guesses from the
           space behind the variable and from what comes next. */
        if !length && is_space(self.at(end)) && self.last_lop == self.step - 1 && self.last_op != Operand::Grep {
            self.expect = self.after_handle(self.peek(end));
        }
        end
    }

    /// What follows `print $fh `, by the character at `s`: a term where
    /// that reads as the start of one.
    fn after_handle(&self, s: usize) -> Expect {
        let (c, next, third) = (self.at(s), self.at(s + 1), self.at(s + 2));
        let term = match c {
            b'$' | b'@' | b'"' | b'\'' | b'`' | b'q' => true,
            b'&' | b'*' | b'<' | b'%' if is_ident_start(next) => true,
            _ if is_ident_start(c) => {
                use Keyword as K;
                let word = Keyword::of(&self.b[s..name_end(self.b, s, false)]);
                !matches!(word, Some(K::X | K::Eq | K::Ne | K::Gt | K::Lt | K::Ge | K::Le | K::Cmp))
            }
            _ if c.is_ascii_digit() => true,
            b'.' => next.is_ascii_digit(),
            b'?' | b'-' | b'+' => !is_space(next) && next != b'=',
            b'/' => !is_space(next) && next != b'=' && next != b'/',
            b'<' => next == b'<' && !is_space(third) && third != b'=',
            _ => false,
        };
        if term { Expect::Term } else { Expect::Operator }
    }

    /// `@name`, or the `@` that dereferences (`yyl_snail`).
    fn array(&mut self, i: usize) -> usize {
        if self.expect == Expect::PostDeref {
            return self.op(i, 1 + usize::from(self.at(i + 1) == b'*'), Expect::Operator);
        }
        self.sigil(i)
    }

    /// `%name`, or the operator.
    fn percent(&mut self, i: usize) -> usize {
        match self.expect {
            Expect::Operator => self.op(i, 1 + usize::from(self.at(i + 1) == b'='), Expect::Term),
            Expect::PostDeref => self.op(i, 1 + usize::from(self.at(i + 1) == b'*'), Expect::Operator),
            _ => self.sigil(i),
        }
    }

    /// `&name`, or the operators.
    fn ampersand(&mut self, i: usize) -> usize {
        let next = self.at(i + 1);
        if self.expect == Expect::PostDeref {
            return self.op(i, 1 + usize::from(next == b'*'), Expect::Operator);
        }
        if next == b'&' {
            return self.op(i, 2 + usize::from(self.at(i + 2) == b'='), Expect::Term);
        }
        if self.expect == Expect::Operator {
            return self.op(i, 1 + usize::from(next == b'='), Expect::Term);
        }
        self.sigil(i)
    }

    /// `*name`, or the operators.
    fn star(&mut self, i: usize) -> usize {
        let next = self.at(i + 1);
        match self.expect {
            Expect::PostDeref => self.op(i, 1 + usize::from(next == b'*'), Expect::Operator),
            Expect::Operator => {
                let power = usize::from(next == b'*');
                self.op(i, 1 + power + usize::from(self.at(i + 1 + power) == b'='), Expect::Term)
            }
            _ => self.sigil(i),
        }
    }

    /// A variable from its sigil at `i`, or the sigil alone where it
    /// dereferences what follows.
    fn sigil(&mut self, i: usize) -> usize {
        match self.variable_end(i) {
            Some(end) => {
                self.variable(i, 1, end);
                self.declared();
                self.expect = Expect::Operator;
                end
            }
            None => self.op(i, 1, Expect::Ref),
        }
    }

    /**
    The variable `i..end` whose sigil is `sigil` bytes: one token, or,
    where white space and comments stand between the sigil and the name
    (`$ # which\n name`), the sigil and the name as a token each around
    theirs.
    */
    fn variable(&mut self, i: usize, sigil: usize, end: usize) -> usize {
        if !is_space(self.at(i + sigil)) {
            return self.emit(Kind::Variable, i, end);
        }
        self.emit(Kind::Variable, i, i + sigil);
        let name = self.space(i + sigil);
        self.emit(Kind::Variable, name, end.max(name))
    }

    /// A declared variable has been read.
    fn declared(&mut self) {
        if self.my == My::Declaring {
            self.my = My::Declared;
        }
    }

    /**
    Where the variable ends whose sigil (or the `#` of `$#`) is at
    `at`; `None` where the sigil names nothing itself and dereferences
    what follows (`scan_ident`).

    A name is letters, digits and package separators; failing that one
    character, which may be nearly any (`$;`, `$"`, `$)`); and either may
    stand in braces (`${name}`, `${^WARNING_BITS}`). `${name[` and
    `${name{` end before the subscript, and the brace that closes them is
    remembered as part of the variable.

    White space and comments may stand between the sigil and all of
    that, and what follows them is the name whatever it spells: `$ q` is
    the variable `$q` and `$ '` is `$'`.
    */
    fn variable_end(&mut self, at: usize) -> Option<usize> {
        let b = self.b;
        let mut s = self.past_space(at + 1);
        let c = self.at(s);
        if c.is_ascii_digit() {
            return Some(digits_end(b, s));
        }
        let named = name_end(b, s, false);
        if named > s {
            return Some(named);
        }
        if s >= b.len() {
            return None;
        }
        let next = self.at(s + 1);
        let named = is_ident_start(next) || next.is_ascii_digit() || self.starts(s + 1, PACKAGE_SEP);
        if c == b'$' && (named || matches!(next, b'$' | b'{')) {
            return None;
        }
        let braced = c == b'{';
        if braced {
            s = self.past_space(s + 1);
        }
        // the one character that names it
        let first = s;
        let mut caret = false;
        if let Some(&c) = b.get(s).filter(|c| c.is_ascii_graphic() || **c >= 0x80) {
            s += 1;
            if c.is_ascii_digit() {
                s = digits_end(b, s);
            } else if c == b'^' && b.get(s).is_some_and(|&n| n.is_ascii_uppercase() || CONTROL_NAMES.contains(&n)) {
                s += 1;
                caret = true;
            }
        }
        if !braced {
            return (s > first).then_some(s);
        }
        if s > first && (is_ident_start(b[first]) || (caret && is_ident_char(self.at(s)))) {
            s = if caret { ident_end(b, s) } else { name_end(b, first, true) };
            let after = self.at(self.past_space(s));
            if after == b'[' || (after == b'{' && &b[first..s] != SUB) {
                self.brackets.push(Expect::Operator);
                return Some(s);
            }
        }
        let close = self.past_space(s);
        // no `}` where the name ends: the braces are a block
        (s > first && self.at(close) == b'}').then_some(close + 1)
    }

    /* ----- operators that depend on where they stand ----- */

    /// `-`, the file tests, `--`, `->` and the method behind it
    /// (`yyl_hyphen`).
    fn hyphen(&mut self, i: usize) -> usize {
        let letter = self.at(i + 1);
        if letter.is_ascii_alphabetic() && !is_ident_char(self.at(i + 2)) {
            let b = self.b;
            let after = i + 2 + b[i + 2..].iter().take_while(|&&c| c == b' ' || c == b'\t').count();
            if self.starts(after, FAT_COMMA) {
                // `-e => 1`: a minus and a string
                self.emit(Kind::Punct, i, i + 1);
                self.expect = Expect::Term;
                return self.emit(Kind::Ident, i + 1, i + 2);
            }
            if FILE_TESTS.contains(&letter) {
                self.last_uni = self.step;
                self.last_op = Operand::Stat;
                return self.op(i, 2, Expect::TermOrDor);
            }
        }
        match self.at(i + 1) {
            b'-' => {
                let expect = if self.expect == Expect::Operator { Expect::Operator } else { Expect::Term };
                self.op(i, 2, expect)
            }
            b'>' => self.arrow(i),
            b'=' if self.expect == Expect::Operator => self.op(i, 2, Expect::Term),
            _ => self.op(i, 1, Expect::Term),
        }
    }

    /// `->`, and the method's name where one follows: whatever it
    /// spells, it is a name.
    fn arrow(&mut self, i: usize) -> usize {
        self.emit(Kind::Punct, i, i + 2);
        let s = self.space(i + 2);
        let (c, next, third) = (self.at(s), self.at(s + 1), self.at(s + 2));
        let postfix = match c {
            b'$' => next == b'*' || (next == b'#' && third == b'*'),
            b'&' => next == b'*',
            b'@' | b'%' => matches!(next, b'*' | b'[' | b'{'),
            b'*' => matches!(next, b'*' | b'{'),
            _ => false,
        };
        if postfix {
            self.expect = Expect::PostDeref;
        } else if is_ident_start(c) {
            let end = name_end(self.b, s, true);
            self.emit(Kind::Ident, s, end);
            self.expect = if self.at(self.peek(end)) == b'(' { Expect::Term } else { Expect::Operator };
            return end;
        } else {
            self.expect = if c == b'$' { Expect::Term } else { Expect::Operator };
        }
        s
    }

    fn plus(&mut self, i: usize) -> usize {
        match self.at(i + 1) {
            b'+' => {
                let expect = if self.expect == Expect::Operator { Expect::Operator } else { Expect::Term };
                self.op(i, 2, expect)
            }
            b'=' if self.expect == Expect::Operator => self.op(i, 2, Expect::Term),
            _ => self.op(i, 1, Expect::Term),
        }
    }

    /// `{`: a block, an anonymous hash or a subscript, by what is
    /// expected and, where that does not say, by what stands first
    /// inside (`yyl_leftcurly`).
    fn left_curly(&mut self, i: usize) -> usize {
        self.nest(true);
        let after_lop = self.last_lop == self.step - 1;
        let restore = match self.expect {
            Expect::Term | Expect::TermOrDor => {
                self.brackets.push(Expect::Operator);
                return self.op(i, 1, Expect::Term);
            }
            Expect::Operator => {
                if let Some(end) = self.subscript_word(i) {
                    return end;
                }
                Expect::Operator
            }
            Expect::AttrTerm | Expect::TermBlock => Expect::Operator,
            Expect::AttrBlock | Expect::Block => Expect::State,
            Expect::BlockTerm => {
                if self.doubted() {
                    self.guessed.push(self.brackets.len() + 1);
                }
                Expect::Term
            }
            Expect::State | Expect::Ref | Expect::PostDeref => {
                let restore = if after_lop { Expect::Term } else { Expect::Operator };
                let s = self.peek(i + 1);
                let deref = self.expect == Expect::Ref && !after_lop;
                if self.at(s) == b'}' || (!deref && first_term_is_key(self.b, s)) {
                    self.brackets.push(restore);
                    return self.op(i, 1, Expect::Term);
                }
                if self.expect == Expect::Ref {
                    /* `${{...}}` and `&{sub:attr...}` are terms; anything
                       else is statements, so that `map {no strict; ...}`
                       works */
                    let term = self.at(s) == b'{' || (self.starts(s, SUB) && self.at(self.peek(s + SUB.len())) == b':');
                    self.brackets.push(restore);
                    return self.op(i, 1, if term { Expect::Term } else { Expect::State });
                }
                Expect::State
            }
        };
        self.brackets.push(restore);
        self.op(i, 1, Expect::State)
    }

    /// `{word}` and `{-word}` as a subscript: the word is a string,
    /// whatever it spells (`$h{s}`, `$h{-y}`). Gives the tokens through
    /// the word, where it is one.
    fn subscript_word(&mut self, i: usize) -> Option<usize> {
        let b = self.b;
        let blanks = |from: usize| from + b[from..].iter().take_while(|&&c| c == b' ' || c == b'\t').count();
        let mut word = blanks(i + 1);
        let minus = self.at(word) == b'-';
        if minus {
            word = blanks(word + 1);
        }
        if !is_ident_start(self.at(word)) || self.at(blanks(ident_end(b, word))) != b'}' {
            return None;
        }
        self.brackets.push(Expect::Operator);
        self.emit(Kind::Punct, i, i + 1);
        let mut s = self.space(i + 1);
        if minus {
            self.emit(Kind::Punct, s, s + 1);
            s = self.space(s + 1);
        }
        self.expect = Expect::State;
        Some(self.emit(Kind::Ident, s, name_end(b, s, true)))
    }

    fn right_curly(&mut self, i: usize) -> usize {
        self.nest(false);
        /* A brace the text never opened closes the loop that `-n` or
           `-p` on the `#!` line wraps the file in, and a statement
           starts behind it; without the switch perl refuses the file. */
        self.expect = self.close().unwrap_or(Expect::State);
        self.emit(Kind::Punct, i, i + 1)
    }

    fn left_paren(&mut self, i: usize) -> usize {
        self.nest(true);
        if self.my == My::Declaring {
            self.my = My::InList;
        }
        if self.last_lop == self.step - 1 || self.last_uni == self.step - 1 {
            // `print (STDOUT 1)`: what follows is as near the operator as this was
            self.step -= 1;
        } else {
            self.expect = Expect::Term;
        }
        self.emit(Kind::Punct, i, i + 1)
    }

    fn right_paren(&mut self, i: usize) -> usize {
        match &mut self.signature {
            Some(signature) if signature.nest == 0 => self.signature = None,
            Some(signature) => signature.nest -= 1,
            None => {}
        }
        if self.my == My::InList {
            self.my = My::Declared;
        }
        // a brace behind a `)` is a block, whatever the parentheses were
        let expect = if self.at(self.peek(i + 1)) == b'{' { Expect::Block } else { Expect::Operator };
        self.op(i, 1, expect)
    }

    /// `:`, `::name`, or the attributes of a sub or a declaration
    /// (`yyl_colon`).
    fn colon(&mut self, i: usize) -> usize {
        if self.at(i + 1) == b':' {
            return self.name(i, i);
        }
        match self.expect {
            Expect::Operator if self.my == My::Declared => self.attributes(i),
            Expect::AttrBlock => {
                self.expect = Expect::Block;
                self.attributes(i)
            }
            Expect::AttrTerm => {
                self.expect = Expect::TermBlock;
                self.attributes(i)
            }
            _ => self.op(i, 1, Expect::Term),
        }
    }

    /// The attributes behind the `:` at `i`: names, each with what
    /// stands in parentheses behind it as one string, which is how perl
    /// reads it.
    fn attributes(&mut self, i: usize) -> usize {
        use Keyword as K;
        let b = self.b;
        self.emit(Kind::Punct, i, i + 1);
        let mut s = self.space(i + 1);
        let mut any = false;
        while is_ident_start(self.at(s)) {
            let mut end = ident_end(b, s);
            let stops = matches!(
                Keyword::of(&b[s..end]),
                Some(K::Or | K::And | K::For | K::Foreach | K::Unless | K::If | K::While | K::Until)
            );
            if stops && b[s].is_ascii_lowercase() {
                break;
            }
            any = true;
            self.emit(Kind::Ident, s, end);
            if self.at(end) == b'(' {
                let close = self.delimited(end).unwrap_or_else(|| self.unclosed());
                self.emit(Kind::SingleQuoted, end, close);
                end = close;
            }
            s = self.space(end);
            if self.at(s) == b':' && self.at(s + 1) != b':' {
                self.emit(Kind::Punct, s, s + 1);
                s = self.space(s + 1);
            } else if s == end {
                break;
            }
        }
        // behind a declaration, a `:` no attribute follows is the `:` of `?:`
        if !any && self.expect == Expect::Operator {
            self.expect = Expect::Term;
        }
        s
    }

    /// `=` and its operators; the documentation and the format that
    /// start with one.
    fn equals(&mut self, i: usize) -> usize {
        let b = self.b;
        let next = self.at(i + 1);
        if matches!(next, b'=' | b'>' | b'~') {
            return self.op(i, 2, Expect::Term);
        }
        // perl takes a byte order mark off the first line before it reads it
        let line_start = i == 0
            || b[i - 1] == b'\n'
            || (i == BOM.len() && b.starts_with(BOM))
            // which a carriage return starts behind the name of a heredoc
            || (b[i - 1] == b'\r' && self.in_cr_line(i - 1));
        if self.expect == Expect::State && line_start && next.is_ascii_alphabetic() {
            return self.pod(i);
        }
        if self.expect == Expect::Block && !self.in_format {
            let rest = i + 1 + b[i + 1..].iter().take_while(|&&c| matches!(c, b' ' | b'\t' | b'\r')).count();
            if matches!(self.at(rest), b'\n' | b'#') {
                return self.format(i);
            }
        }
        self.op(i, 1, Expect::Term)
    }

    /// The documentation from the `=` at `i`, at the start of a line
    /// where a statement could start, to the end of the line that
    /// starts with `=cut`, or to the end of the text.
    fn pod(&mut self, i: usize) -> usize {
        let b = self.b;
        let mut from = i;
        let end = loop {
            let Some(at) = memmem::find(&b[from..], POD_END).map(|k| from + k) else { break b.len() };
            from = at + POD_END.len();
            if !self.at(from).is_ascii_alphabetic() {
                break comment_end(b, from);
            }
        };
        self.emit(Kind::BlockComment, i, end)
    }

    /**
    A format from the `=` at `i` behind its name, to the line that is a
    `.` (`scan_formline`). Its picture lines are [`Kind::Heredoc`]
    tokens; the line behind one that has a field in it (`@<<<`, `^*`)
    holds the arguments, which are code and lexed as code, through the
    line break that no brace or bracket of theirs is open at.
    */
    fn format(&mut self, i: usize) -> usize {
        let b = self.b;
        self.emit(Kind::Punct, i, i + 1);
        // the rest of the line, and only it: a blank line belongs to the picture
        let line = newline(b, i);
        let comment = find_byte(&b[..line], i, b'#').unwrap_or(line);
        let blank = comment_end(b, i + 1).min(comment);
        self.emit(Kind::Whitespace, i + 1, blank);
        self.emit(Kind::LineComment, comment, comment_end(b, comment).max(comment));
        self.expect = Expect::State;
        let Some(body) = (line < b.len()).then_some(line + 1) else { return b.len() };
        let mut from = self.emit(Kind::Newline, blank.max(comment_end(b, comment)).min(line), body);
        self.in_format = true;
        let end = loop {
            // picture lines, through the first that has a field or to the `.`
            let picture = from;
            let (end, arguments) = loop {
                if from >= b.len() {
                    self.out.unterminated = true;
                    break (b.len(), false);
                }
                let line = newline(b, from);
                if b[from] == b'.' && b[from + 1..line].iter().all(|&c| matches!(c, b' ' | b'\t' | b'\r')) {
                    break (comment_end(b, from).max(from + 1), false);
                }
                let fields = b[from] != b'#' && b[from..line].iter().any(|c| FORMAT_FIELDS.contains(c));
                from = (line + 1).min(b.len());
                if fields {
                    break (from, true);
                }
            };
            from = self.emit(Kind::Heredoc, picture, end);
            if !arguments {
                break from;
            }
            from = self.format_arguments(from);
        };
        self.in_format = false;
        self.expect = Expect::State;
        end
    }

    /// The arguments of a format's picture line, from the start of
    /// their line at `at`: code, to the first line break outside the
    /// braces and brackets it opens.
    fn format_arguments(&mut self, mut at: usize) -> usize {
        let b = self.b;
        let open = self.brackets.len();
        let blanks = |from: usize| from + b[from..].iter().take_while(|&&c| is_space(c) && c != b'\n').count();
        // braces first are a block that is the argument
        self.expect = if self.at(blanks(at)) == b'{' { Expect::TermBlock } else { Expect::State };
        while at < b.len() {
            at = self.emit(Kind::Whitespace, at, blanks(at));
            match self.at(at) {
                b'\n' if self.brackets.len() <= open => return self.emit(Kind::Newline, at, at + 1),
                b'\n' => at = self.emit(Kind::Newline, at, at + 1),
                b'#' => at = self.emit(Kind::LineComment, at, self.comment_end(at)),
                _ if at < b.len() => at = self.next(at),
                _ => {}
            }
        }
        at
    }

    /// `<`: a heredoc, a handle read or a glob where a term may start,
    /// else the operators (`yyl_leftpointy`).
    fn left_angle(&mut self, i: usize) -> usize {
        self.out.split |= self.doubted();
        let (next, third) = (self.at(i + 1), self.at(i + 2));
        if self.expect != Expect::Operator {
            let read = if next == b'<' && third != b'>' { self.heredoc(i) } else { self.input(i) };
            if let Some(end) = read {
                return end;
            }
            // perl stops here; the `<` is read as the operator it also is
        }
        let len = match (next, third) {
            (b'<', b'=') | (b'=', b'>') => 3,
            (b'<', _) | (b'=', _) => 2,
            _ => 1,
        };
        self.op(i, len, Expect::Term)
    }

    /**
    The heredoc named at `i` (`<<EOF`, `<<"EOF"`, `<<'EOF'`, `<<~EOF`):
    the token of its name, and its body found and kept for the end of
    the line (`scan_heredoc`). `None` where no name follows the `<<`.
    */
    fn heredoc(&mut self, i: usize) -> Option<usize> {
        let b = self.b;
        let mut s = i + 2;
        let indented = self.at(s) == b'~';
        s += usize::from(indented);
        let quote = s + b[s..].iter().take_while(|&&c| c == b' ' || c == b'\t').count();
        let (kind, label, end) = if matches!(self.at(quote), b'"' | b'\'' | b'`') {
            /* the name is quoted on this line, a backslash keeping the next
               byte; a line found to have no closing quote is not walked
               again for the next `<<` on it */
            let memo = match b[quote] {
                b'"' => 0,
                b'\'' => 1,
                _ => 2,
            };
            let (from, to) = self.no_quote[memo];
            if (from..to).contains(&quote) {
                return None;
            }
            let mut close = quote + 1;
            loop {
                let c = self.at(close);
                if close >= b.len() || c == b'\n' || (c == b'\\' && matches!(self.at(close + 1), b'\n' | 0)) {
                    self.no_quote[memo] = (quote, close);
                    return None;
                }
                if c == b[quote] {
                    break;
                }
                close += 1 + usize::from(c == b'\\');
            }
            let kind = match b[quote] {
                b'\'' => Kind::Nowdoc,
                b'`' => Kind::Backtick,
                _ => Kind::Heredoc,
            };
            (kind, heredoc_name(&b[quote + 1..close], b[quote]), close + 1)
        } else {
            let bare = self.at(s) == b'\\';
            let from = s + usize::from(bare);
            if !is_ident_char(self.at(from)) {
                return None;
            }
            let end = ident_end(b, from);
            (if bare { Kind::Nowdoc } else { Kind::Heredoc }, Cow::Borrowed(&b[from..end]), end)
        };
        self.emit(kind, i, end);
        self.expect = Expect::Operator;
        // the line's end is looked for once, however many heredocs it names
        self.cr_line = (end, if self.in_cr_line(end) { self.cr_line.1 } else { newline(b, end) });
        /* The body: behind the bodies this line already has, or on the
           next line. The code of a substitution that has no line left
           behind the name is not where perl looks: it takes the body
           from the file, behind the line the substitution ends on. */
        let line = || find_byte(b, end, b'\n');
        let (text, from) = match self.gap {
            Some((_, to)) if to <= b.len() => (b, to),
            Some((_, to)) if line().is_none() => (self.whole, to),
            Some(_) => {
                /* a line of the code is left, and the line the
                   substitution stands in has bodies waiting behind it:
                   two places for bodies at once are not followed */
                self.out.unterminated = true;
                return Some(end);
            }
            None => match line() {
                Some(line) => (b, line + 1),
                None => (self.whole, find_byte(self.whole, b.len(), b'\n').map_or(self.whole.len(), |line| line + 1)),
            },
        };
        let to = heredoc_end(text, from, &label, indented).unwrap_or_else(|| {
            self.out.unterminated = true;
            text.len()
        });
        if to > from {
            self.bodies.push(Token::new(kind, from as u32, to as u32));
        }
        self.gap = Some((self.gap.map_or(from, |(start, _)| start), to));
        Some(end)
    }

    /**
    `<...>` where a term may start: reading a handle (`<STDIN>`, `<$fh>`,
    `<>`) is an operator, and anything else between the angles is a
    pattern of file names, a string (`scan_inputsymbol`). `None` where
    the line has no `>`.
    */
    fn input(&mut self, i: usize) -> Option<usize> {
        let b = self.b;
        self.expect = Expect::Operator;
        if self.starts(i, DOUBLE_DIAMOND) {
            return Some(self.emit(Kind::Punct, i, i + DOUBLE_DIAMOND.len()));
        }
        if (self.no_angle.0..self.no_angle.1).contains(&i) {
            return None;
        }
        let mut close = i + 1;
        loop {
            match self.at(close) {
                b'>' => break,
                b'\n' | 0 if close >= b.len() || b[close] == b'\n' => {
                    self.no_angle = (i, close);
                    return None;
                }
                b'\\' => close += 2,
                _ => close += 1,
            }
        }
        let inner = &b[i + 1..close.min(b.len())];
        let name = usize::from(inner.len() > 1 && inner[0] == b'$');
        if inner[name..].iter().all(|&c| is_ident_char(c) || c == b'\'' || c == b':') {
            return Some(self.emit(Kind::Punct, i, close + 1));
        }
        let end = self.delimited(i).unwrap_or_else(|| self.unclosed());
        self.interpolation(i, end);
        Some(self.emit(Kind::DoubleQuoted, i, end))
    }

    /// `/`: a pattern where a term may start, else a division or the
    /// defined-or (`yyl_slash`).
    fn slash(&mut self, i: usize) -> usize {
        // a pattern or a division by what a name is that perl knows and the text does not say
        self.out.split |= self.doubted();
        let dor = self.at(i + 1) == b'/';
        match self.expect {
            Expect::Operator | Expect::TermOrDor if dor => {
                self.op(i, 2 + usize::from(self.at(i + 2) == b'='), Expect::Term)
            }
            Expect::Operator => self.op(i, 1 + usize::from(self.at(i + 1) == b'='), Expect::Term),
            _ => self.quote(i, i, Keyword::M),
        }
    }

    fn dot(&mut self, i: usize) -> usize {
        if self.expect == Expect::State && self.starts(i, YADA) {
            return self.op(i, YADA.len(), Expect::Term);
        }
        let next = self.at(i + 1);
        if self.expect != Expect::Operator && next.is_ascii_digit() {
            return self.number(i);
        }
        let len = match next {
            b'.' => 2 + usize::from(self.at(i + 2) == b'.'),
            b'=' => 2,
            _ => 1,
        };
        self.op(i, len, Expect::Term)
    }

    /* ----- literals ----- */

    fn number(&mut self, i: usize) -> usize {
        self.expect = Expect::Operator;
        self.emit(Kind::Number, i, number_end(self.b, i))
    }

    /// Whether the `v` at `i` starts a version string (`v5.36.0`,
    /// `v65`) and no name.
    fn is_vstring(&self, i: usize) -> bool {
        let b = self.b;
        if !self.at(i + 1).is_ascii_digit() || self.expect == Expect::Operator {
            return false;
        }
        let end = i + 2 + b[i + 2..].iter().take_while(|&&c| c.is_ascii_digit() || c == b'_').count();
        if self.at(end) == b'.' && self.at(end + 1).is_ascii_digit() {
            return true;
        }
        let after = self.peek(end);
        !(is_ident_char(self.at(end))
            || self.starts(end, PACKAGE_SEP)
            || self.starts(after, FAT_COMMA)
            || (self.expect == Expect::State && self.at(after) == b':')
            || self.known(&b[i..end]).is_some())
            && matches!(self.expect, Expect::Term | Expect::Ref | Expect::State | Expect::TermOrDor)
    }

    /// `'...'`, `"..."` and `` `...` ``.
    fn quoted(&mut self, i: usize) -> usize {
        let kind = match self.b[i] {
            b'\'' => Kind::SingleQuoted,
            b'"' => Kind::DoubleQuoted,
            _ => Kind::Backtick,
        };
        let end = self.delimited(i).unwrap_or_else(|| self.unclosed());
        self.expect = Expect::Operator;
        if kind != Kind::SingleQuoted {
            self.interpolation(i, end);
        }
        self.emit(kind, i, end)
    }

    /// The end of the text, for what never closes.
    fn unclosed(&mut self) -> usize {
        self.out.unterminated = true;
        self.b.len()
    }

    /**
    A quoting operator: `start` is where its token starts and `word_end`
    where its word ends (the same place for a bare `/.../`). The
    delimiter is the next byte, or, behind white space, the first byte
    past white space and comments; `s`, `tr` and `y` take a second part,
    which bracketing delimiters let start with a delimiter of its own
    (`s{a}(b)`); flags follow (`scan_str`, `scan_pat`, `scan_subst`,
    `scan_trans`).
    */
    fn quote(&mut self, start: usize, word_end: usize, op: Keyword) -> usize {
        use Keyword as K;
        let b = self.b;
        let open = self.past_space(word_end);
        self.expect = Expect::Operator;
        if open >= b.len() {
            // nothing to delimit with: the word is all there is
            return self.emit(Kind::Ident, start, word_end);
        }
        let kind = match op {
            K::Q | K::Qw => Kind::SingleQuoted,
            K::Qq => Kind::DoubleQuoted,
            K::Qx => Kind::Backtick,
            _ => Kind::Regex,
        };
        let delim = self.opening(open, op);
        // a character past ASCII delimits by itself or by its first byte, as the perl is that reads it
        self.out.split |= delimiter(b, open).open.len() > 1;
        let (close, replacement) = self.quote_ends(open, op, &delim);
        let Some(close) = close else {
            let end = self.unclosed();
            return self.emit(kind, start, end);
        };
        let end = match op {
            K::Q | K::Qq | K::Qw | K::Qx => close,
            K::Tr | K::Y => close + b[close..].iter().take_while(|c| TRANS_FLAGS.contains(c)).count(),
            // perl takes every letter here, and complains of the ones that are no flag
            _ => close + b[close..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count(),
        };
        if op == K::S
            && b[close..end].contains(&EVAL_FLAG)
            && let Some((from, to, delim)) = replacement
            && self.is_code(from, to)
        {
            self.interpolation(start, from);
            self.emit(kind, start, from);
            let escaped = has_escaped(&self.b[from..to], &delim).then_some(delim);
            self.code(from, to, escaped);
            self.expect = Expect::Operator;
            return self.emit(kind, to, end);
        }
        if kind != Kind::SingleQuoted && !matches!(op, K::Tr | K::Y) && delim.open != b"'" {
            self.interpolation(start, end);
        }
        self.emit(kind, start, end)
    }

    /**
    Looks in the interpolating literal `start..end` for a heredoc named
    in code it interpolates (`"@{[ <<A ]}"`, `"${\ <<A}"`) with no line
    of the literal left behind the name. perl takes the body of such a
    one from the lines behind the literal's last, and what the lexer
    reads there as code is not what perl runs: the walk goes on, and
    `unterminated` says that it is a guess from here.

    What a literal interpolates is not lexed, so this is a look at its
    bytes: a `<<` and what can start a heredoc's name, behind a `@{` or
    a `${`.
    */
    fn interpolation(&mut self, start: usize, end: usize) {
        let text = &self.b[start..end];
        // only on the literal's last line is no line of it left for a body
        let last_line = memrchr(b'\n', text).map_or(0, |at| at + 1);
        if memmem::find(&text[last_line..], HEREDOC).is_none() {
            return;
        }
        let Some(code) = INTERPOLATED.iter().filter_map(|open| memmem::find(text, open)).min() else { return };
        // a name glued to the `<<` or its `~`, or a quoted one behind blanks
        let named = |at: usize| {
            let at = at + usize::from(text.get(at) == Some(&b'~'));
            let glued = text.get(at).copied().unwrap_or(0);
            let quote = text[at.min(text.len())..].iter().find(|c| !matches!(c, b' ' | b'\t'));
            glued == b'\\' || is_ident_char(glued) || matches!(quote, Some(b'"' | b'\'' | b'`'))
        };
        // how many braces the interpolated code has open
        let mut depth = 0u32;
        let mut at = code;
        while at < text.len() {
            match text[at] {
                b'@' | b'$' if depth == 0 && text.get(at + 1) == Some(&b'{') => {
                    depth = 1;
                    at += 1;
                }
                b'{' if depth > 0 => depth += 1,
                b'}' if depth > 0 => depth -= 1,
                b'<' if depth > 0 && at >= last_line && text[at..].starts_with(HEREDOC) && named(at + HEREDOC.len()) => {
                    self.out.unterminated = true;
                    return;
                }
                _ => {}
            }
            at += 1;
        }
    }

    /**
    Where the quoting operator `op` closes, its delimiter `delim` at
    `open`: just past the last closing delimiter, before the flags, or
    `None` when a part never closes. With it the second part of a
    substitution or a transliteration, between its delimiters.
    */
    fn quote_ends(&self, open: usize, op: Keyword, delim: &Delim<'a>) -> (Option<usize>, Option<Replacement<'a>>) {
        use Keyword as K;
        let b = self.b;
        let close = self.body_end(open + delim.open.len(), delim);
        let Some(first) = close.filter(|_| matches!(op, K::S | K::Tr | K::Y)) else { return (close, None) };
        if delim.open == delim.close {
            let end = self.body_end(first, delim);
            return (end, end.map(|end| (first, end - delim.close.len(), *delim)));
        }
        let second = self.past_space(first);
        let end = (second < b.len()).then(|| self.delimited(second)).flatten();
        let replacement = end.map(|end| {
            let delim = delimiter(b, second);
            (second + delim.open.len(), end - delim.close.len(), delim)
        });
        (end, replacement)
    }

    /**
    The delimiter of the quoting operator `op` at `open`. A character
    past ASCII is the delimiter whole under `use utf8`. Without it perl
    quotes with the character's first byte, and so does this where
    that reading can run: where the byte that closes it stands alone.
    In text that is UTF-8 it never does (the rest of a character
    follows it, which perl refuses in code), and the character is
    taken whole there too.
    */
    fn opening(&self, open: usize, op: Keyword) -> Delim<'a> {
        let whole = delimiter(self.b, open);
        if whole.open.len() > 1 && self.byte_delimited(open, op) { byte_delimiter(self.b, open) } else { whole }
    }

    /// Whether perl without `use utf8` reads the quoting operator `op`
    /// with the byte at `open` as its delimiter, and this file has no
    /// `use utf8` in force.
    fn byte_delimited(&self, open: usize, op: Keyword) -> bool {
        if self.features.0 & UTF8.0 != 0 {
            return false;
        }
        let (close, _) = self.quote_ends(open, op, &byte_delimiter(self.b, open));
        close.is_some_and(|close| !(0x80..0xc0).contains(&self.at(close)))
    }

    /**
    Whether the replacement `from..to` of a substitution with the `e`
    flag is lexed as code. It is not when it holds only white space,
    nor past [`CODE_DEPTH`] substitutions inside each other: code left
    in its token there is said by [`Lexed::split`].
    */
    fn is_code(&mut self, from: usize, to: usize) -> bool {
        if !self.b[from..to].iter().any(|&c| !is_space(c)) {
            return false;
        }
        self.out.split |= self.depth >= CODE_DEPTH;
        self.depth < CODE_DEPTH
    }

    /// Just past what closes the delimiter at `open`; `None` when
    /// nothing does.
    fn delimited(&self, open: usize) -> Option<usize> {
        let delim = delimiter(self.b, open);
        self.body_end(open + delim.open.len(), &delim)
    }

    /**
    Just past the closing delimiter of the text that starts at `from`,
    its opening delimiter behind it; `None` when it never closes
    (`scan_str`). A backslash keeps the byte behind it, unless the
    delimiter is the backslash; bracketing delimiters nest. The bodies
    of heredocs named on the line are stepped over.
    */
    fn body_end(&self, from: usize, delim: &Delim<'_>) -> Option<usize> {
        let b = self.b;
        let (open, close) = (delim.open, delim.close);
        let nests = open != close;
        let escapes = close != b"\\";
        let mut depth = 1u32;
        let mut i = from;
        loop {
            let mut limit = b.len();
            // a gap past the end is the business of the text this code stands in
            if let Some((start, end)) = self.gap
                && start < b.len()
            {
                if i == start {
                    i = end;
                } else if i < start {
                    limit = start;
                }
            }
            if i >= b.len() {
                return None;
            }
            let hay = &b[i..limit];
            let found = match (escapes, nests) {
                (false, _) => memchr(close[0], hay),
                (true, false) => memchr2(b'\\', close[0], hay),
                (true, true) => memchr3(b'\\', open[0], close[0], hay),
            };
            let Some(at) = found.map(|k| i + k) else {
                i = limit;
                if limit == b.len() {
                    return None;
                }
                continue;
            };
            if escapes && b[at] == b'\\' {
                i = at + 2;
            } else if b[at..].starts_with(close) {
                depth -= 1;
                if depth == 0 {
                    return Some(at + close.len());
                }
                i = at + close.len();
            } else if nests && b[at..].starts_with(open) {
                depth += 1;
                i = at + open.len();
            } else {
                i = at + 1;
            }
        }
    }

    /* ----- words ----- */

    /// A word: a string before `=>`, a label, a keyword or a name
    /// (`yyl_keylookup`).
    fn word(&mut self, i: usize) -> usize {
        let b = self.b;
        /* A quoting word ends where its ASCII does when what is glued
           to it is no letter: perl quotes with that byte or character
           (`q\xff...\xff`, `q«...«`). */
        let ascii = i + b[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
        let glued = self.at(ascii) >= 0x80
            && Keyword::of(&b[i..ascii])
                .filter(|word| word.is_quote())
                .is_some_and(|word| !is_letter(b, ascii) || self.byte_delimited(ascii, word));
        let end = if glued { ascii } else { ident_end(b, ascii) };
        // a word a feature turns on is a name like any other where the feature is off
        let keyword = Keyword::of(&b[i..end]).filter(|word| feature_of(*word).is_none_or(|f| self.features.has(f)));
        let quote = keyword.is_some_and(Keyword::is_quote);
        if !quote && self.starts(end, PACKAGE_SEP) {
            let core = ident_end(b, end + PACKAGE_SEP.len());
            return match Keyword::of(&b[end + PACKAGE_SEP.len()..core]) {
                Some(keyword) if &b[i..end] == CORE => self.keyword(i, core, keyword),
                _ => self.name(i, end),
            };
        }
        /* Before `=>` a word is a string. perl looks for the `=>` past
           line breaks and comments, but for the two words that end the
           program, which it looks behind on their own line only. */
        let arrow = if matches!(keyword, Some(Keyword::EndMarker | Keyword::DataMarker)) {
            end + b[end..].iter().take_while(|&&c| is_space(c) && c != b'\n').count()
        } else {
            self.peek(end)
        };
        // a quoting operator takes a `#` right behind it as its delimiter
        if !(quote && self.at(end) == b'#') && self.starts(arrow, FAT_COMMA) {
            self.expect = Expect::Operator;
            return self.emit(Kind::Ident, i, end);
        }
        if !quote && self.expect == Expect::State {
            let colon = end + b[end..].iter().take_while(|&&c| is_space(c)).count();
            if self.at(colon) == b':' && self.at(colon + 1) != b':' && self.peek(end) == colon {
                self.emit(Kind::Ident, i, end);
                let colon = self.space(end);
                return self.emit(Kind::Punct, colon, colon + 1);
            }
        }
        match keyword {
            Some(keyword) => self.keyword(i, end, keyword),
            None => self.name(i, end),
        }
    }

    /// A keyword whose word is `i..end`, and what perl reads along with
    /// it (`yyl_word_or_keyword`).
    fn keyword(&mut self, i: usize, end: usize, keyword: Keyword) -> usize {
        use Keyword as K;
        let b = self.b;
        match keyword {
            _ if keyword.is_quote() => return self.quote(i, end, keyword),
            K::EndMarker | K::DataMarker => {
                self.emit(Kind::Ident, i, end);
                return self.emit(Kind::Dead, end, b.len());
            }
            // the blocks that run by themselves are subs named so, where a statement starts
            K::Autoload | K::Destroy | K::Begin | K::Unitcheck | K::Check | K::Init | K::End => {
                if self.expect != Expect::State {
                    return self.name(i, end);
                }
                self.expect = Expect::AttrBlock;
                return self.emit(Kind::Ident, i, end);
            }
            K::X if self.expect != Expect::Operator => return self.name(i, end),
            _ => {}
        }
        self.emit(Kind::Ident, i, end);
        let next = self.peek(end);
        let brace = self.at(next) == b'{';
        self.expect = match keyword.class() {
            Class::Value => Expect::Operator,
            Class::Operator => Expect::Term,
            Class::PreBlock => Expect::Block,
            Class::List { block, operand } => {
                self.last_lop = self.step;
                self.last_op = operand;
                if block { Expect::Ref } else { Expect::Term }
            }
            Class::Unary { dor, operand } => {
                self.last_uni = self.step;
                self.last_op = operand;
                if dor { Expect::TermOrDor } else { Expect::Term }
            }
            // a label behind it is a name, unless it is a keyword
            Class::Loop => return self.forced(end, false, true).unwrap_or(end),
            Class::Other => match keyword {
                K::Sub | K::Method | K::Format => return self.sub(end, keyword),
                K::My | K::Our | K::State | K::Field => return self.declaration(end),
                K::Use | K::No => return self.module(end, Expect::Term, Some(keyword == K::Use)),
                K::Package => return self.module(end, Expect::Block, None),
                K::Class => return self.module(end, Expect::AttrBlock, None),
                K::Require => {
                    self.last_uni = self.step;
                    self.last_op = Operand::Any;
                    // a module's name is a name; a file's is an expression
                    return self.forced(end, true, true).unwrap_or(end);
                }
                K::Sort => {
                    self.last_lop = self.step;
                    self.last_op = Operand::Sort;
                    // `sort by_name @list`: the sub's name, where one stands there
                    return match self.forced(end, true, true) {
                        Some(end) => {
                            self.expect = Expect::Term;
                            end
                        }
                        None => {
                            self.expect = Expect::Ref;
                            end
                        }
                    };
                }
                K::Do => {
                    if brace {
                        Expect::TermBlock
                    } else {
                        Expect::Term
                    }
                }
                K::Eval | K::Evalbytes => {
                    self.last_uni = self.step;
                    self.last_op = Operand::Any;
                    if brace && keyword == K::Eval { Expect::TermBlock } else { Expect::Term }
                }
                K::Continue if brace => Expect::Block,
                K::Not | K::Continue if self.at(next) == b'(' || keyword == K::Continue => Expect::Operator,
                _ => Expect::Term,
            },
        };
        end
    }

    /**
    The word behind a keyword that takes one as a name (`force_word`):
    the label of `next`, the module of `require`, the sub of `sort`.
    Gives its token and expects an operator; `None`, expecting a term,
    where no word follows or, with `not_keyword`, where it is a keyword.
    */
    fn forced(&mut self, from: usize, package: bool, not_keyword: bool) -> Option<usize> {
        let b = self.b;
        let s = self.peek(from);
        self.expect = Expect::Term;
        if !(is_ident_start(self.at(s)) || (package && self.starts(s, PACKAGE_SEP))) {
            return None;
        }
        let end = if package { name_end(b, s, true) } else { ident_end(b, s) };
        let word = &b[s..end];
        let core = word.strip_prefix(CORE).and_then(|w| w.strip_prefix(PACKAGE_SEP)).filter(|_| package);
        if end == s || (not_keyword && Keyword::of(core.unwrap_or(word)).is_some()) {
            return None;
        }
        let s = self.space(from);
        self.expect = Expect::Operator;
        Some(self.emit(Kind::Ident, s, end))
    }

    /// Behind `my`, `our`, `state` or `field`: a class may be named
    /// before the variable (`my Dog $spot`), and `my sub` declares a
    /// sub.
    fn declaration(&mut self, end: usize) -> usize {
        self.my = My::Declaring;
        match self.forced(end, true, false) {
            Some(word) if self.b[..word].ends_with(SUB) && word - SUB.len() == self.peek(end) => {
                self.my = My::No;
                self.sub(word, Keyword::Sub)
            }
            word => {
                self.expect = Expect::Term;
                word.unwrap_or(end)
            }
        }
    }

    /**
    Behind `use`, `no`, `package` or `class`: the module's name and the
    version that may follow it (`tokenize_use`). `pragma` is whether the
    word was `use`, for the two that load one: what it says of the
    features is remembered.
    */
    fn module(&mut self, end: usize, expect: Expect, pragma: Option<bool>) -> usize {
        let b = self.b;
        let versioned = |lexer: &Self, at: usize| {
            let s = lexer.peek(at);
            lexer.at(s).is_ascii_digit() || (lexer.at(s) == b'v' && lexer.at(s + 1).is_ascii_digit())
        };
        let mut end = end;
        let name = self.peek(end);
        if versioned(self, end) {
            // `use 5.036;` reads the number itself, and asks for what that perl has on
            if pragma == Some(true)
                && let Some(minor) = version_minor(&b[name..number_end(b, name)])
            {
                self.set_features(Features::bundle(minor).with(self.features.without(EVERY_FEATURE.with(CLAIMED_SIGNATURES))));
            }
        } else if let Some(named) = self.forced(end, true, false) {
            end = named;
            if versioned(self, end) {
                let s = self.peek(end);
                let version = number_end(b, s);
                if version >= b.len() || is_space(b[version]) || matches!(b[version], b';' | b'{' | b'}') {
                    let s = self.space(end);
                    end = self.emit(Kind::Number, s, version);
                }
            }
            match pragma {
                Some(on) => self.pragma(&b[name..named], end, on),
                None => {
                    /* `package Name;` holds to the end of the block it
                       stands in, `package Name { ... }` for its own */
                    let block = self.at(self.peek(end)) == b'{';
                    self.scope(self.brackets.len() + usize::from(block));
                    let package = &b[name..named];
                    self.package = package.strip_prefix(PACKAGE_SEP).unwrap_or(package);
                }
            }
        }
        self.expect = expect;
        end
    }

    /**
    What `use module` (or, with `on` false, `no module`) says of the
    features, its list starting at `from`: `use feature 'say'`, `use
    experimental qw(signatures)`, `no feature ':all'`, and the modules
    asked for signatures with `-signatures`.

    Only a list of plain words is believed. One that is computed may
    name a feature and turn nothing on, so it turns nothing on here
    either; and a `no` that is computed turns everything off, which is
    the reading that takes no name for a keyword.
    */
    fn pragma(&mut self, module: &[u8], from: usize, on: bool) {
        if on && module == CONSTANT {
            return self.constant(from);
        }
        if module == UTF8_PRAGMA {
            let features = if on { self.features.with(UTF8) } else { self.features.without(UTF8) };
            return self.set_features(features);
        }
        let named = module == FEATURE || module == EXPERIMENTAL;
        if !(named || on) {
            return;
        }
        let rest = &self.b[from..self.b.len().min(from + PRAGMA_MAX)];
        let words = memchr(b';', rest).and_then(|end| plain_list(&rest[..end]));
        // `use module ()` asks the module for nothing
        if on && rest.iter().filter(|c| !is_space(**c)).take_while(|c| **c != b';').eq(b"()") {
            return;
        }
        let mut features = self.features;
        if !named && module != EXPERIMENTAL_SIGNATURES {
            if words.is_some_and(|words| words.contains(&SIGNATURES_FLAG)) && !features.has(Feature::Signatures) {
                features = features.with(SIGNATURES).with(CLAIMED_SIGNATURES);
            }
            return self.set_features(features);
        }
        let listed = match words {
            _ if module == EXPERIMENTAL_SIGNATURES => Some(SIGNATURES),
            Some(words) if !on && words.is_empty() => None,
            Some(words) => Some(words.into_iter().fold(Features::default(), |all, word| all.with(Features::named(word)))),
            None if on => Some(Features::default()),
            None => None,
        };
        features = match listed {
            Some(listed) if on => features.with(listed),
            Some(listed) => features.without(listed),
            None => features.without(EVERY_FEATURE),
        };
        // what perl's own pragma says of signatures is no module's claim
        if listed.is_none_or(|listed| listed.has(Feature::Signatures)) {
            features = features.without(CLAIMED_SIGNATURES);
        }
        self.set_features(features);
    }

    /// `use constant NAME => ...`, its list starting at `from`: the name
    /// is a sub that takes nothing, and an operator follows a call of it.
    fn constant(&mut self, from: usize) {
        let b = self.b;
        let s = self.peek(from);
        let end = ident_end(b, s);
        let after = self.peek(end);
        if is_ident_start(self.at(s)) && (self.starts(after, FAT_COMMA) || matches!(self.at(after), b',' | b';')) {
            self.subs.insert(self.sub_key(&b[s..end]), Proto::Nullary);
        }
    }

    /**
    Behind `sub`, `method` or `format`: the name, and the prototype or
    the signature in parentheses (`yyl_sub`). A named sub is remembered
    with what its prototype says of a call without parentheses.
    */
    fn sub(&mut self, end: usize, keyword: Keyword) -> usize {
        let b = self.b;
        let mut end = end;
        let s = self.peek(end);
        let mut name = None;
        self.expect = Expect::AttrTerm;
        if is_ident_start(self.at(s)) || self.at(s) == b'\'' || self.starts(s, PACKAGE_SEP) {
            let named = name_end(b, s, false);
            if named > s {
                let s = self.space(end);
                end = self.emit(Kind::Ident, s, named);
                name = Some(&b[s..named]);
                self.expect = Expect::AttrBlock;
            }
        }
        if keyword == Keyword::Format {
            self.expect = Expect::Block;
            return end;
        }
        let mut proto = Proto::List;
        if self.at(self.peek(end)) == b'(' {
            let open = self.space(end);
            let signature = keyword == Keyword::Method || self.features.has(Feature::Signatures);
            (end, proto) = self.prototype(open, signature);
        }
        if let Some(name) = name {
            self.subs.insert(self.sub_key(name), proto);
        }
        end
    }

    /**
    The parentheses at `open` behind a sub's name. Holding nothing but
    the characters of a prototype they are one, or a signature of
    nameless parameters, which reads the same: each character is a token
    of its own.

    Anything else is a signature, lexed as the code it is, where
    `signature` says the file has signatures on. Where it has not, perl
    reads the parentheses as one string to their closing one
    (`scan_str` in `yyl_sub`), whatever it holds, and so does this: a
    `#` or a quote in there opens nothing. That the text has two
    readings is said in `split`.

    The parentheses may close on a later line, and then behind the
    bodies of the heredocs this line named, which are no part of them.
    */
    fn prototype(&mut self, open: usize, signature: bool) -> (usize, Proto) {
        let b = self.b;
        let mut close = open + 1;
        loop {
            if let Some((start, end)) = self.gap
                && close == start
                && start < b.len()
            {
                close = end;
            }
            let c = self.at(close);
            // a backslash keeps the parenthesis behind it open
            if !(PROTOTYPE.contains(&c) || is_space(c)) || (c == b'\\' && self.at(close + 1) == b')') {
                break;
            }
            close += 1;
        }
        let plain = self.at(close) == b')';
        if !plain && signature {
            // on a module's word alone, perl may still read a string here
            self.out.split |= self.features.0 & CLAIMED_SIGNATURES.0 != 0;
            self.signature = Some(Signature { parameter: true, nest: 0 });
            return (self.emit(Kind::Punct, open, open + 1), Proto::List);
        }
        if !plain {
            self.out.split = true;
            close = self.delimited(open).unwrap_or_else(|| self.unclosed()) - 1;
        }
        // what a call takes, read before the tokens are given and the bodies with them
        let (before, behind) = self.around_gap((open + 1).min(close), close);
        let inside = b[before.0..before.1].iter().chain(&b[behind.0..behind.1]);
        let mut first = inside.filter(|c| !is_space(**c)).skip_while(|c| **c == b';');
        let proto = match first.next() {
            None => Proto::Nullary,
            Some(b'&') => Proto::Block,
            Some(b'*') => Proto::Glob,
            Some(_) => Proto::List,
        };
        if !plain {
            return (self.emit(Kind::SingleQuoted, open, close + 1), proto);
        }
        let mut at = open;
        while at <= close {
            at = self.space(at);
            if at <= close {
                at = self.emit(Kind::Punct, at, at + 1);
            }
        }
        (close + 1, proto)
    }

    /// A parameter of a signature at `i`: a sigil with or without a
    /// name, and the operator of its default (`yyl_sigvar`).
    fn parameter(&mut self, i: usize) -> usize {
        let b = self.b;
        match b[i] {
            b'$' | b'@' | b'%' => {
                let end = if is_ident_start(self.at(i + 1)) { ident_end(b, i + 1) } else { i + 1 };
                self.emit(if end > i + 1 { Kind::Variable } else { Kind::Punct }, i, end);
                self.expect = Expect::Operator;
                let s = self.peek(end);
                let assign = if self.at(s) == b'=' && !matches!(self.at(s + 1), b'=' | b'~' | b'>') {
                    1
                } else {
                    SIGNATURE_DEFAULTS.iter().find(|op| self.starts(s, op)).map_or(0, |op| op.len())
                };
                if assign == 0 {
                    return end;
                }
                self.signature = Some(Signature { parameter: false, nest: 0 });
                let s = self.space(end);
                self.op(s, assign, Expect::Term)
            }
            b',' => self.emit(Kind::Punct, i, i + 1),
            b')' => {
                self.signature = None;
                self.op(i, 1, Expect::Block)
            }
            // no parameter: perl gives the signature up here
            _ => {
                self.signature = None;
                self.token(i)
            }
        }
    }

    /**
    A name that is no keyword, from `i`; `plain` is where its first word
    ends (`yyl_just_a_word`). The name runs on over `::` and over the
    old separator `'` (`isn't`).

    What follows it is where a lexer knows less than perl, to which the
    name of every sub in scope is known. Here the ones the file declared
    are; any other name is read as perl reads one it has not seen, and
    expects an operator.
    */
    fn name(&mut self, i: usize, plain: usize) -> usize {
        let b = self.b;
        let end = if (self.at(plain) == b'\'' && is_ident_start(self.at(plain + 1))) || self.starts(plain, PACKAGE_SEP)
        {
            name_end(b, plain, true)
        } else {
            plain
        };
        if end == i {
            // `::` naming nothing
            let expect = self.expect;
            return self.op(i, PACKAGE_SEP.len(), expect);
        }
        let word = &b[i..end];
        self.emit(Kind::Ident, i, end);
        if word.len() > PACKAGE_SEP.len() && word.ends_with(PACKAGE_SEP) {
            // a package's name, quoted by its colons
            return end;
        }
        let known = self.known(word);
        let before = self.step - 1;
        let s = self.peek(end);
        let c = self.at(s);
        let wordy = is_ident_start(c) || c == b'$';
        /* Right behind an operator that takes a handle or a block, a
           name is the handle (`print STDERR ...`, `close FH`) or the
           class of a method called the old way. */
        if (self.last_lop == before || self.last_uni == before)
            && (self.expect == Expect::Ref
                || matches!(self.last_op, Operand::Handle | Operand::Stat | Operand::Print | Operand::Say))
        {
            if wordy && let Some(end) = self.method(end, s, word, known) {
                return end;
            }
            let handle = self.last_op == Operand::Sort
                || (known.is_none() && !matches!(self.last_op, Operand::Map | Operand::Grep));
            if (self.at(end) != b'(' && handle) || (word == UNDERSCORE && self.last_op == Operand::Stat) {
                self.expect = if self.last_lop == before { Expect::Term } else { Expect::Operator };
                return end;
            }
        }
        self.expect = Expect::Operator;
        if c == b'(' || self.starts(s, FAT_COMMA) {
            return end;
        }
        if (c == b'$' || c == b'{') && known.is_none() {
            // `name $object ...` and `name { ... }`: a method called the old way, or a sub taking a block
            self.doubt = self.step;
            self.last_lop = self.step;
            self.last_op = Operand::Method;
            self.expect = Expect::BlockTerm;
            return end;
        }
        if wordy && let Some(end) = self.method(end, s, word, known) {
            return end;
        }
        match known {
            Some(proto) => {
                self.last_lop = self.step;
                self.last_op = Operand::Call;
                self.expect = match proto {
                    Proto::Nullary => Expect::Operator,
                    Proto::Block if c == b'{' => Expect::Block,
                    _ => Expect::Term,
                };
            }
            None => {
                self.doubt = self.step;
                self.expect = self.behind_unknown(end, s);
            }
        }
        end
    }

    /**
    What follows a name perl would have to know and this lexer does not,
    `end` being where the name ends and `s` where the next token starts.

    perl reads an unknown name as a string and expects an operator, and
    so does this, with one exception where the operator reading makes no
    sense and the name must be a sub imported from elsewhere: a heredoc
    (`croak <<"EOF"`, `croak <<~EOF`, `croak <<EOF`) is no shift by a
    string. A `/` behind such a name divides, as it does to perl: in the
    files this was measured on, no pattern stood there.
    */
    fn behind_unknown(&self, end: usize, s: usize) -> Expect {
        let b = self.b;
        if !(self.at(s) == b'<' && self.at(s + 1) == b'<') {
            return Expect::Operator;
        }
        let third = self.at(s + 2);
        let quote = s + 2 + b[s + 2..].iter().take_while(|&&c| c == b' ' || c == b'\t').count();
        let heredoc = third == b'~' || matches!(self.at(quote), b'"' | b'\'') || (s > end && is_ident_start(third));
        if heredoc { Expect::Term } else { Expect::Operator }
    }

    /**
    Whether the name `word`, ending at `end`, calls a method the old way
    on what stands at `s` (`new Foo`, `meth $obj`), which perl guesses
    for a name it does not know before another (`intuit_method`). Where
    it does, gives the class its token and says where that ends.
    */
    fn method(&mut self, end: usize, s: usize, word: &[u8], known: Option<Proto>) -> Option<usize> {
        let b = self.b;
        if known == Some(Proto::Glob) {
            return None;
        }
        if self.at(s) == b'$' {
            if known.is_some() || matches!(self.last_op, Operand::Print | Operand::Say) || word[0].is_ascii_uppercase()
            {
                return None;
            }
            self.expect = Expect::Ref;
            return Some(end);
        }
        let class_end = name_end(b, s, true);
        let class = &b[s..class_end];
        if Keyword::of(class).is_some() {
            return None;
        }
        if !(class.len() > PACKAGE_SEP.len() && class.ends_with(PACKAGE_SEP))
            && (known.is_some() || self.known(class).is_some() || self.starts(self.peek(class_end), FAT_COMMA))
        {
            return None;
        }
        let s = self.space(end);
        self.expect = Expect::Term;
        Some(self.emit(Kind::Ident, s, class_end))
    }
}

/* ===== scanning ===== */

impl Line<'_> {
    /// The byte at `i`, and a NUL past the end of the line. Read in
    /// order: the line ends behind the first break this has given.
    fn at(&mut self, i: usize) -> u8 {
        if i >= self.end {
            return 0;
        }
        let c = self.b[i];
        if c == b'\n' {
            self.end = i + 1;
        }
        c
    }
}

/**
Whether perl reads `b` as UTF-16 and decodes it before it lexes a line
(`swallow_bom`): by a byte order mark, or by a first line of four bytes
or more that starts with two ASCII characters of two bytes each. The
tokens of such a text are of its bytes, not of what perl runs.
*/
fn is_utf16(b: &[u8]) -> bool {
    let first_line = memchr(b'\n', b).map_or(b.len(), |at| at + 1);
    match *b {
        [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => true,
        [0, second, 0, fourth, ..] => first_line > 3 && second != 0 && fourth != 0,
        [first, 0, third, 0, ..] => first_line > 3 && third != 0 && !UTF16_NOT_FIRST.contains(&first),
        _ => false,
    }
}

impl Features {
    const fn of(features: &[Feature]) -> Self {
        let mut bits = 0;
        let mut i = 0;
        while i < features.len() {
            bits |= 1 << features[i] as u16;
            i += 1;
        }
        Self(bits)
    }

    const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    const fn has(self, feature: Feature) -> bool {
        self.0 & (1 << feature as u16) != 0
    }

    /// What `use v5.minor` turns on, everything else off.
    const fn bundle(minor: u32) -> Self {
        match minor {
            0..=9 => Self(0),
            10..=15 => BUNDLE_5_10,
            16..=35 => BUNDLE_5_16,
            36..=39 => BUNDLE_5_36,
            _ => BUNDLE_5_40,
        }
    }

    /// What a word of a pragma's list names: a feature, or a bundle of
    /// them (`:5.10`, `:all`); nothing where it is neither.
    fn named(word: &[u8]) -> Self {
        match word.strip_prefix(b":") {
            Some(bundle) if bundle == BUNDLE_ALL => EVERY_FEATURE,
            Some(bundle) => version_minor(bundle).map_or(Self(0), Self::bundle),
            None => str::from_utf8(word).ok().and_then(|name| Feature::from_str(name).ok()).map_or(Self(0), |f| Self::of(&[f])),
        }
    }
}

/// The feature that makes `word` a keyword, for the words that are
/// names without one (`keyword` in perl's `keywords.c`).
const fn feature_of(word: Keyword) -> Option<Feature> {
    use Keyword as K;
    Some(match word {
        K::Say => Feature::Say,
        K::State => Feature::State,
        K::Given | K::When | K::Default | K::Break => Feature::Switch,
        K::Fc => Feature::Fc,
        K::Evalbytes => Feature::Evalbytes,
        K::Isa => Feature::Isa,
        K::Try | K::Catch | K::Finally => Feature::Try,
        K::Defer => Feature::Defer,
        K::Class | K::Field | K::Method | K::Adjust => Feature::Class,
        _ => return None,
    })
}

/**
The minor version a perl version number names, where its major is 5:
36 of `v5.36`, `5.36.1` and `5.036`, 10 of `5.010_001` and of `5.01`.
*/
fn version_minor(version: &[u8]) -> Option<u32> {
    let dotted = version.first() == Some(&b'v');
    let mut parts = version[usize::from(dotted)..].split(|&c| c == b'.');
    let number = |part: &[u8]| str::from_utf8(part).ok().and_then(|digits| digits.parse::<u32>().ok());
    if number(parts.next()?) != Some(5) {
        return None;
    }
    let Some(minor) = parts.next() else { return Some(0) };
    if dotted || parts.next().is_some() {
        return number(minor);
    }
    // a decimal fraction: three digits to the minor version
    let digits = minor.iter().filter(|c| c.is_ascii_digit()).take(3);
    let (value, count) = digits.fold((0, 0), |(value, count), c| (value * 10 + u32::from(c - b'0'), count + 1));
    Some(value * 10u32.pow(3 - count))
}

/**
The words of a pragma's list, where it is nothing but words: quoted
ones (`'say'`, `"say"`), the words of a `qw`, and bare ones behind a
`-`, with commas and parentheses between them. `None` for a list that
holds anything else, which may come to any value when perl runs it.
*/
fn plain_list(list: &[u8]) -> Option<Vec<&[u8]>> {
    let wordy = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b':' | b'.' | b'-');
    let mut words = Vec::new();
    let mut at = 0;
    while at < list.len() {
        let c = list[at];
        if is_space(c) || matches!(c, b',' | b'(' | b')') {
            at += 1;
        } else if c == b'\'' || c == b'"' {
            let close = at + 1 + memchr(c, &list[at + 1..])?;
            words.push(&list[at + 1..close]);
            at = close + 1;
        } else if c == b'-' {
            let end = at + 1 + list[at + 1..].iter().take_while(|c| wordy(c)).count();
            words.push(&list[at..end]);
            at = end;
        } else if list[at..].starts_with(QW) {
            let open = at + QW.len() + list[at + QW.len()..].iter().take_while(|c| is_space(**c)).count();
            let delim = *list.get(open).filter(|c| c.is_ascii_punctuation())?;
            let close = OPENERS.iter().position(|&o| o == delim).map_or(delim, |k| CLOSERS[k]);
            let end = open + 1 + memchr(close, &list[open + 1..])?;
            words.extend(list[open + 1..end].split(|c| is_space(*c)).filter(|word| !word.is_empty()));
            at = end + 1;
        } else {
            return None;
        }
    }
    words.iter().all(|word| word.iter().all(wordy)).then_some(words)
}

/// perl's white space: the five of ASCII and the vertical tab.
const fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Where the comment at `at` ends: before the line break, a carriage
/// return in front of it included.
fn comment_end(b: &[u8], at: usize) -> usize {
    let end = newline(b, at);
    if end > at + 1 && b[end - 1] == b'\r' { end - 1 } else { end }
}

fn digits_end(b: &[u8], from: usize) -> usize {
    from + b[from..].iter().take_while(|c| c.is_ascii_digit()).count()
}

/**
Where the name from `from` on ends, package separators included:
`Foo::Bar`, `::main`, and the old `Foo'Bar` (`parse_ident`). With
`before_dollar` a `::` in front of a `$` is left out (`Foo::$name`).
*/
fn name_end(b: &[u8], from: usize, before_dollar: bool) -> usize {
    let mut s = from;
    loop {
        let word = ident_end(b, s);
        let next = b.get(word).copied().unwrap_or(0);
        let after = b.get(word + 1).copied().unwrap_or(0);
        s = if next == b'\'' && is_ident_start(after) {
            word + 1
        } else if next == b':' && after == b':' && !(before_dollar && b.get(word + 2) == Some(&b'$')) {
            word + 2
        } else {
            return word;
        };
    }
}

/// Whether a character past ASCII starts at `at` that is a letter or a
/// digit: one a name goes on with for a perl that reads the text as
/// UTF-8. Bytes that are no character are none.
fn is_letter(b: &[u8], at: usize) -> bool {
    let rest = &b[at..b.len().min(at + CHAR_MAX)];
    let valid = match str::from_utf8(rest) {
        Ok(text) => text,
        Err(e) => str::from_utf8(&rest[..e.valid_up_to()]).unwrap_or_default(),
    };
    valid.chars().next().is_some_and(char::is_alphanumeric)
}

/// The byte at `at` as a delimiter that closes itself.
fn byte_delimiter(b: &[u8], at: usize) -> Delim<'_> {
    Delim { open: &b[at..at + 1], close: &b[at..at + 1] }
}

/// The delimiter at `at` and what closes it: its mirror image for a
/// bracket, else itself. A character past ASCII is taken whole.
fn delimiter(b: &[u8], at: usize) -> Delim<'_> {
    let c = b[at];
    if let Some(k) = OPENERS.iter().position(|&open| open == c) {
        return Delim { open: &b[at..at + 1], close: &CLOSERS[k..k + 1] };
    }
    let len = match c {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    };
    let whole = b.get(at..at + len).filter(|ch| ch[1..].iter().all(|c| (0x80..0xc0).contains(c)));
    let open = whole.unwrap_or(&b[at..at + 1]);
    Delim { open, close: open }
}

/**
The name of a heredoc as the line that ends it spells it, from the name
`quoted` between two `quote`s: a backslash before the quote is not part
of it, and any other is (`delimcpy`).
*/
fn heredoc_name(quoted: &[u8], quote: u8) -> Cow<'_, [u8]> {
    if !quoted.windows(2).any(|pair| pair == [b'\\', quote]) {
        return Cow::Borrowed(quoted);
    }
    let mut name = Vec::with_capacity(quoted.len());
    let mut at = 0;
    while at < quoted.len() {
        let next = quoted.get(at + 1).copied();
        if quoted[at] == b'\\' && next == Some(quote) {
            at += 1;
        } else if quoted[at] == b'\\' && next == Some(b'\\') {
            // two backslashes are two, and the second keeps nothing
            name.push(b'\\');
            at += 1;
        }
        name.push(quoted[at]);
        at += 1;
    }
    Cow::Owned(name)
}

/**
Just past the line that ends the heredoc whose body starts at `from`:
the line that is `label` and nothing else, behind white space when the
heredoc is an indented one, whose name may start with white space of
its own (`<<~" A"`). `None` when no line is.
*/
fn heredoc_end(b: &[u8], from: usize, label: &[u8], indented: bool) -> Option<usize> {
    let mut at = from;
    while at < b.len() {
        let line = newline(b, at);
        let mut text = &b[at..line];
        text = text.strip_suffix(b"\r").unwrap_or(text);
        let ends = match text.strip_suffix(label) {
            Some(indent) => indent.is_empty() || (indented && indent.iter().all(|&c| c == b' ' || c == b'\t')),
            None => false,
        };
        if ends {
            return Some((line + 1).min(b.len()));
        }
        at = line + 1;
    }
    None
}

/**
Whether the first term in the braces whose content starts at `s` is
followed by a comma or a `=>`: perl's test for an anonymous hash where
a block could stand as well. It looks no further than the line.
*/
fn first_term_is_key(b: &[u8], s: usize) -> bool {
    let mut line = Line { b, end: b.len() };
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let first = line.at(s);
    let mut t = s;
    if matches!(first, b'\'' | b'"' | b'`') {
        t += 1;
        loop {
            let c = line.at(t);
            if c == 0 || c == first {
                break;
            }
            t += 1 + usize::from(c == b'\\' && line.at(t + 1) != 0);
        }
        t += 1;
    } else if first == b'q' {
        t += 1;
        let mut quoting = line.at(t) != 0 && !word(line.at(t));
        if !quoting && matches!(line.at(t), b'q' | b'x') {
            t += 1;
            quoting = line.at(t) != 0 && !word(line.at(t));
        }
        if quoting {
            while is_space(line.at(t)) {
                t += 1;
            }
            if line.at(t) == b'=' && line.at(t + 1) == b'>' {
                return true;
            }
            let open = line.at(t);
            let close = OPENERS.iter().position(|&o| o == open).map_or(open, |k| CLOSERS[k]);
            let mut depth = 1;
            t += 1;
            loop {
                let c = line.at(t);
                if c == 0 {
                    break;
                }
                if c == b'\\' && line.at(t + 1) != 0 && (open != close || open != b'\\') {
                    t += 1;
                } else if c == close {
                    depth -= 1;
                    if depth <= 0 {
                        break;
                    }
                } else if c == open {
                    depth += 1;
                }
                t += 1;
            }
            t += 1;
        } else {
            while word(line.at(t)) {
                t += 1;
            }
        }
    } else if word(first) {
        while word(line.at(t)) {
            t += 1;
        }
    }
    while is_space(line.at(t)) {
        t += 1;
    }
    let (c, next) = (line.at(t), line.at(t + 1));
    (c == b',' && (first == b'q' || !first.is_ascii_lowercase())) || (c == b'=' && next == b'>')
}

/**
Where the number at `start` ends (`scan_num`): decimal with `_`
between digits, a fraction and an exponent; `0x`, `0b`, `0o` and the
octal that a leading zero means; a hexadecimal fraction with its `p`
exponent; and the version strings (`v1.2.3`, `1.2.3`).
*/
fn number_end(b: &[u8], start: usize) -> usize {
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let run = |from: usize, of: fn(u8) -> bool| from + b[from..].iter().take_while(|&&c| of(c) || c == b'_').count();
    let digit = |c: u8| c.is_ascii_digit();
    let exponent = |s: usize| {
        let sign = s + 1 + usize::from(matches!(at(s + 1), b'+' | b'-'));
        let end = run(sign, digit);
        if b[sign.min(b.len())..end].iter().any(u8::is_ascii_digit) { end } else { s }
    };
    let mut s = start;
    if at(s) == b'v' {
        s = run(s + 1, digit);
        while at(s) == b'.' && digit(at(s + 1)) {
            s = run(s + 1, digit);
        }
        return s;
    }
    let lead = at(s + 1).to_ascii_lowercase();
    if at(s) == b'0' && lead != b'.' && lead != b'e' {
        if lead == b'x' {
            s = run(s + 2, |c| c.is_ascii_hexdigit());
            // a fraction counts only with the exponent that makes it one
            let fraction = if at(s) == b'.' { run(s + 1, |c| c.is_ascii_hexdigit()) } else { s };
            let end = if at(fraction).eq_ignore_ascii_case(&b'p') { exponent(fraction) } else { fraction };
            return if end > fraction { end } else { s };
        }
        let prefix = if lead == b'b' || lead == b'o' { 2 } else { 1 };
        return run(s + prefix, digit);
    }
    s = run(s, digit);
    if at(s) == b'.' && at(s + 1) != b'.' {
        s = run(s + 1, digit);
        if at(s) == b'.' && digit(at(s + 1)) {
            // a version string without its `v`
            while at(s) == b'.' && digit(at(s + 1)) {
                s = run(s + 1, digit);
            }
            return s;
        }
    }
    if at(s).eq_ignore_ascii_case(&b'e') { exponent(s) } else { s }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use Kind as K;

    /// Every token but white space, with its text.
    fn code(text: &str) -> Vec<(Kind, &str)> {
        check_partition(text).tokens.iter().filter(|t| !t.kind.is_space()).map(|t| (t.kind, t.text(text))).collect()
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
        let src = "#!/usr/bin/perl -w\nuse strict;\nmy ($n, @l) = (0x1f, 'a', \"b\");\nprint STDERR \"$n\\n\" if @l > 1; # done\n";
        assert_eq!(
            code(src),
            [
                (K::LineComment, "#!/usr/bin/perl -w"),
                (K::Ident, "use"),
                (K::Ident, "strict"),
                (K::Punct, ";"),
                (K::Ident, "my"),
                (K::Punct, "("),
                (K::Variable, "$n"),
                (K::Punct, ","),
                (K::Variable, "@l"),
                (K::Punct, ")"),
                (K::Punct, "="),
                (K::Punct, "("),
                (K::Number, "0x1f"),
                (K::Punct, ","),
                (K::SingleQuoted, "'a'"),
                (K::Punct, ","),
                (K::DoubleQuoted, "\"b\""),
                (K::Punct, ")"),
                (K::Punct, ";"),
                (K::Ident, "print"),
                (K::Ident, "STDERR"),
                (K::DoubleQuoted, "\"$n\\n\""),
                (K::Ident, "if"),
                (K::Variable, "@l"),
                (K::Punct, ">"),
                (K::Number, "1"),
                (K::Punct, ";"),
                (K::LineComment, "# done"),
            ]
        );
        let v = check_partition(src);
        assert_eq!((v.unknown, v.unterminated, v.split), (0, false, false));
        assert!(check_partition("").tokens.is_empty());
        // white space is told by whether a line breaks in it; a comment ends before its line does
        let kinds: Vec<Kind> = lex("1 # c\r\n\t2").tokens.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, [K::Number, K::Whitespace, K::LineComment, K::Newline, K::Number]);
        assert_eq!(of_kind("1 # c\r\n2", K::LineComment), ["# c"]);
    }

    #[test]
    fn a_slash_divides_or_opens_a_pattern() {
        // behind a value it divides
        for src in ["$a / $b / 2", "f() / 2 / 3", "$h{a} / 2 / 3", "$l[0] /2/ 3", "\"a\" / 2 / 3", "time / 60 / 1", "__LINE__ /2/ 1"] {
            assert_eq!(of_kind(src, K::Regex), [""; 0], "{src}");
        }
        // where a term may start it is a pattern, flags and all
        assert_eq!(of_kind("@a = split /,/, $s; if (/x#y/i) { }", K::Regex), ["/,/", "/x#y/i"]);
        assert_eq!(
            of_kind("return /a/ ? 1 : /b/; $x && /c/; $x and /d/; !/e/; ($x) = /f/g;", K::Regex),
            ["/a/", "/b/", "/c/", "/d/", "/e/", "/f/g"]
        );
        assert_eq!(of_kind("f(/x/); [/y/]; grep { /z/ } @l;", K::Regex), ["/x/", "/y/", "/z/"]);
        // behind a named unary operator `//` is the defined-or, behind a list operator an empty pattern
        assert_eq!(texts("$x = shift // 0;"), ["$x", "=", "shift", "//", "0", ";"]);
        assert_eq!(texts("$x //= 1; $y = $h{a} // 'd';")[1], "//=");
        assert_eq!(code("split //, $x")[1], (K::Regex, "//"));
        // behind a block a statement starts; behind `do {}` and an anonymous hash a value has ended
        assert_eq!(of_kind("if ($x) { 1 } /a/; sub f { } /b/;", K::Regex), ["/a/", "/b/"]);
        assert_eq!(of_kind("$x = do { 1 } /2/ 3; $y = { a => 1 } /2/ 3; $z = eval { 1 } /2/ 3;", K::Regex), [""; 0]);
        // a `#` or a quote inside a pattern is neither a comment nor a string
        assert_eq!(code("$x =~ m{^a/b#c'$}x and 1; # real").last(), Some(&(K::LineComment, "# real")));
        assert_eq!(of_kind("s/#//; tr/#//d; $n = $#l; $s = '#'; # c", K::LineComment), ["# c"]);
    }

    #[test]
    fn a_brace_is_a_block_a_hash_or_a_subscript() {
        // what follows the closing brace tells them apart: a pattern behind a block, a division behind a value
        let pattern = |src: &str| !of_kind(src, K::Regex).is_empty();
        assert!(pattern("{ local $_ = 1; } /x/"));
        assert!(pattern("for (;;) { } /x/"));
        assert!(pattern("map { lc } /x/, @l"));
        assert!(pattern("else { } /x/") && pattern("BEGIN { } /x/") && pattern("sub f { } /x/"));
        assert!(!pattern("$r = { a => 1 } /2/ 1"));
        assert!(!pattern("f({ a => 1 } /2/ 1)"));
        assert!(!pattern("return { 'a', 1 } /2/ 1"));
        assert!(!pattern("$c = sub { 1 } /2/ 1"));
        assert!(!pattern("$h{a}{b} /2/ 1") && !pattern("$r->{a} /2/ 1") && !pattern("@{$r} /2/ 1"));
        // perl guesses a hash from the first thing in the braces
        assert!(!pattern("{ a => 1 } /2/ 1;"));
        assert!(!pattern("{ 'a', 1 } /2/ 1;"));
        assert!(!pattern("{} /2/ 1;"));
        assert!(pattern("{ a; } /x/"));
        // a brace the text never opened ends a block all the same (PERL-15)
        assert_eq!(of_kind("#!/usr/bin/perl -n\n1 } /1;#/; print 1; {\n", K::Regex), ["/1;#/"]);
        assert_eq!(of_kind("#!/usr/bin/perl -n\n1 } /1;#/; print 1; {\n", K::LineComment), ["#!/usr/bin/perl -n"]);
        // a word alone in a subscript is a string, whatever it spells
        assert_eq!(code("$h{s}{y}{q}{-tr}{ m } = 1;").iter().filter(|(k, _)| *k == K::Ident).count(), 5);
        assert_eq!(texts("$h{-x}"), ["$h", "{", "-", "x", "}"]);
        assert_eq!(of_kind("$h{s}{a}{b}", K::Regex), [""; 0]);
        // more than a word is code
        assert_eq!(code("$h{shift()}")[2], (K::Ident, "shift"));
        assert_eq!(code("$h{q(a)}")[2], (K::SingleQuoted, "q(a)"));
    }

    #[test]
    fn a_quote_takes_any_delimiter() {
        let src = "q{a{b}c} qq<a<b>c> qw(a b # c) qx/ls/ q#a# q'b' q\\a\\ qq[a\\]b]";
        assert_eq!(code(src), [
            (K::SingleQuoted, "q{a{b}c}"),
            (K::DoubleQuoted, "qq<a<b>c>"),
            (K::SingleQuoted, "qw(a b # c)"),
            (K::Backtick, "qx/ls/"),
            (K::SingleQuoted, "q#a#"),
            (K::SingleQuoted, "q'b'"),
            (K::SingleQuoted, "q\\a\\"),
            (K::DoubleQuoted, "qq[a\\]b]"),
        ]);
        assert_eq!(code("'it''s' \"a\\\"b\" `ls -l`"), [
            (K::SingleQuoted, "'it'"),
            (K::SingleQuoted, "'s'"),
            (K::DoubleQuoted, "\"a\\\"b\""),
            (K::Backtick, "`ls -l`"),
        ]);
        // patterns, with their second part and their flags
        let src = "m!x!i; qr/a#b/x; s{a}{b}g; s/a/b/; tr/a-z/A-Z/r; y###; s(\\()[\\[]; m'a'; s{a} {b};";
        assert_eq!(
            of_kind(src, K::Regex),
            ["m!x!i", "qr/a#b/x", "s{a}{b}g", "s/a/b/", "tr/a-z/A-Z/r", "y###", "s(\\()[\\[]", "m'a'", "s{a} {b}"]
        );
        // a transliteration takes its own flags and no more
        assert_eq!(texts("tr/a/b/cdsrx"), ["tr/a/b/cdsr", "x"]);
        /* white space behind the operator lets comments stand before the
           delimiter; without it a `#` is the delimiter */
        assert_eq!(texts("q # c\n (a); s {a} # c\n {b}x;"), ["q # c\n (a)", ";", "s {a} # c\n {b}x", ";"]);
        assert_eq!(code("q#a#")[0], (K::SingleQuoted, "q#a#"));
        /* a delimiter past ASCII is taken whole, and closes itself, glued
           to the word as well (PERL-2); a letter there is part of a name */
        assert_eq!(code("q \u{ab}a\u{bb}b\u{ab} 1"), [(K::SingleQuoted, "q \u{ab}a\u{bb}b\u{ab}"), (K::Number, "1")]);
        assert_eq!(code("q\u{ab}a#\u{ab}; 1"), [(K::SingleQuoted, "q\u{ab}a#\u{ab}"), (K::Punct, ";"), (K::Number, "1")]);
        assert_eq!(code("s\u{ab}a\u{ab}b\u{ab}g")[0], (K::Regex, "s\u{ab}a\u{ab}b\u{ab}g"));
        assert_eq!(code("q\u{e9}a\u{e9}"), [(K::Ident, "q\u{e9}a\u{e9}")]);
        // a byte that is no character quotes too
        let raw = b"my $x = q\xff#\xff; print 1;";
        let v = lex(raw);
        assert_eq!(v.tokens.iter().find(|t| t.kind == K::SingleQuoted).map(|t| t.of(raw)), Some(&b"q\xff#\xff"[..]));
        assert!(v.comment_spans().is_empty());
        // before `=>`, as a method and alone in a subscript these words quote nothing
        assert_eq!(
            of_kind("(s => 1, q => 2, y => 3, m => 4, tr => 5); $o->s(1); $h{q}", K::Ident),
            ["s", "q", "y", "m", "tr", "s", "q"]
        );
        assert_eq!(texts("print # c\n => 1"), ["print", "# c", "=>", "1"]);
    }

    #[test]
    fn a_substitution_that_evaluates_is_code() {
        assert_eq!(
            code("s{(\\w+)}{ uc($1) # why\n }gex; 1"),
            [
                (K::Regex, "s{(\\w+)}{"),
                (K::Ident, "uc"),
                (K::Punct, "("),
                (K::Variable, "$1"),
                (K::Punct, ")"),
                (K::LineComment, "# why"),
                (K::Regex, "}gex"),
                (K::Punct, ";"),
                (K::Number, "1"),
            ]
        );
        assert_eq!(texts("s/a/$h{b} + 1/e"), ["s/a/", "$h", "{", "b", "}", "+", "1", "/e"]);
        assert_eq!(texts("s{a} {b}e"), ["s{a} {", "b", "}e"]);
        // code in code
        assert_eq!(texts("s{a}{ s{b}{ 1 }e }e;"), ["s{a}{", "s{b}{", "1", "}e", "}e", ";"]);
        // what does not close in the code ends with it
        let v = check_partition("s{a}{ \"b }e; 1;");
        assert!(v.unterminated);
        assert_eq!(texts("s{a}{ \"b }e; 1;"), ["s{a}{", "\"b ", "}e", ";", "1", ";"]);
        // without the flag, and empty, the replacement stays in the token
        assert_eq!(texts("s/a/b/g; s{a}{}e;"), ["s/a/b/g", ";", "s{a}{}e", ";"]);
        assert!(!check_partition("s/a/b/g; s{a}{}e; s{a}{ f(\\$x) }e").split);
        // a delimiter escaped in the code leaves it code, and is said (PERL-19)
        let src = "$_ = \"a\"; s{a}{ print \"after\\n\"; 1 # \\}\n }e;\n";
        assert!(check_partition(src).split);
        assert_eq!(texts(src)[4..], ["s{a}{", "print", "\"after\\n\"", ";", "1", "# \\}", "}e", ";"]);
        assert_eq!(texts("s/a/\"\\/\" . f()/e;"), ["s/a/", "\"\\/\"", ".", "f", "(", ")", "/e", ";"]);
        // the backslash is not in perl's code: behind it the `/` divides as it would without
        assert_eq!(texts("s/a/4 \\/ 2/e; 1 / 2"), ["s/a/", "4", "\\", "/", "2", "/e", ";", "1", "/", "2"]);
        assert_eq!(of_kind("s/a/f(\\$x) \\/ 2/e", K::Regex), ["s/a/", "/e"]);
        // a value has ended behind it
        assert_eq!(of_kind("s/a/1/e / 2 / 3", K::Regex), ["s/a/", "/e"]);
        // only so deep
        let deep = format!("{}1{}", "s{a}{".repeat(20), "}e".repeat(20));
        let v = check_partition(&deep);
        assert!(!v.unterminated);
        assert!(v.split, "code left in a token is said");
        assert_eq!(v.tokens.len(), CODE_DEPTH as usize * 2 + 1);
    }

    #[test]
    fn a_heredoc_is_its_name_and_its_body() {
        let src = "print <<EOF . \"x\"; # c\nbody # not $one\nEOF\nprint 1;\n";
        assert_eq!(
            code(src),
            [
                (K::Ident, "print"),
                (K::Heredoc, "<<EOF"),
                (K::Punct, "."),
                (K::DoubleQuoted, "\"x\""),
                (K::Punct, ";"),
                (K::LineComment, "# c"),
                (K::Heredoc, "body # not $one\nEOF\n"),
                (K::Ident, "print"),
                (K::Number, "1"),
                (K::Punct, ";"),
            ]
        );
        // quoted names, and what the quote says of the body
        let src = "f(<<\"A\", <<'B', <<`C`, <<\\D);\na\nA\nb\nB\nc\nC\nd\nD\n1;";
        assert_eq!(
            code(src),
            [
                (K::Ident, "f"),
                (K::Punct, "("),
                (K::Heredoc, "<<\"A\""),
                (K::Punct, ","),
                (K::Nowdoc, "<<'B'"),
                (K::Punct, ","),
                (K::Backtick, "<<`C`"),
                (K::Punct, ","),
                (K::Nowdoc, "<<\\D"),
                (K::Punct, ")"),
                (K::Punct, ";"),
                (K::Heredoc, "a\nA\n"),
                (K::Nowdoc, "b\nB\n"),
                (K::Backtick, "c\nC\n"),
                (K::Nowdoc, "d\nD\n"),
                (K::Number, "1"),
                (K::Punct, ";"),
            ]
        );
        // indented, with a space before a quoted name, with a name of several words, with no name at all
        assert_eq!(of_kind("$t = <<~EOT;\n    a\n    EOT\n1", K::Heredoc), ["<<~EOT", "    a\n    EOT\n"]);
        assert_eq!(of_kind("print << \"X Y\";\na\nX Y\n1", K::Heredoc), ["<< \"X Y\"", "a\nX Y\n"]);
        assert_eq!(of_kind("print <<\"\";\na\n\n1", K::Heredoc), ["<<\"\"", "a\n\n"]);
        assert_eq!(of_kind("print <<EOF;\r\na\r\nEOF\r\n1", K::Heredoc), ["<<EOF", "a\r\nEOF\r\n"]);
        // an indented one's name may start with white space of its own (PERL-16)
        let src = "print <<~\" A\";\n  text\n   A\nprint 1;\n";
        assert_eq!(of_kind(src, K::Heredoc), ["<<~\" A\"", "  text\n   A\n"]);
        assert_eq!(of_kind("print <<~\" A\";\n  x A\n A\n1;", K::Heredoc)[1], "  x A\n A\n");
        assert!(!check_partition(src).unterminated);
        // the end of the text ends the last line
        assert_eq!(of_kind("print <<EOF;\na\nEOF", K::Heredoc), ["<<EOF", "a\nEOF"]);
        // a name indented is no end, unless the heredoc is
        let v = check_partition("print <<EOF;\na\n EOF\n1;");
        assert!(v.unterminated);
        assert_eq!(v.tokens.last().map(|t| t.kind), Some(K::Heredoc));
        // behind a value it is a shift
        assert_eq!(of_kind("$x = 1 << 3; $y = $x <<2; $z = 1 <<EOF;\n", K::Heredoc), [""; 0]);
        assert_eq!(of_kind("$x <<= 2; 1 <<EOF", K::Punct), ["<<=", ";", "<<"]);
        // the body starts on the next line, whatever is open there: a string is given around it
        let src = "f(<<A, \"x\nbody\nA\ny\");\nz";
        assert_eq!(
            code(src),
            [
                (K::Ident, "f"),
                (K::Punct, "("),
                (K::Heredoc, "<<A"),
                (K::Punct, ","),
                (K::DoubleQuoted, "\"x\n"),
                (K::Heredoc, "body\nA\n"),
                (K::DoubleQuoted, "y\""),
                (K::Punct, ")"),
                (K::Punct, ";"),
                (K::Ident, "z"),
            ]
        );
        // a quote escaped in the name is the quote in the line that ends it (PERL-9)
        let src = "print <<\"a\\\"b\";\ntext\na\"b\nprint 1;\nprint <<'x';\na\\\"b\nx\n";
        assert_eq!(of_kind(src, K::Heredoc), ["<<\"a\\\"b\"", "text\na\"b\n"]);
        assert_eq!(of_kind(src, K::Nowdoc), ["<<'x'", "a\\\"b\nx\n"]);
        assert_eq!(heredoc_name(b"a\\\\\\'b\\c", b'\'').as_ref(), b"a\\\\'b\\c");
        /* behind the name, a carriage return breaks the line: it ends a
           comment, and documentation may start behind it (PERL-8) */
        let src = "print <<A; # c\rprint 1;\nbody\nA\n";
        assert_eq!(texts(src), ["print", "<<A", ";", "# c", "print", "1", ";", "body\nA\n"]);
        let src = "print <<A;\r=pod\nbody\nA\nprint 0;\n=cut\nprint 1;\n";
        assert_eq!(texts(src), ["print", "<<A", ";", "=pod\n", "body\nA\n", "print 0;\n=cut", "print", "1", ";"]);
        assert_eq!(of_kind("1; # c\rprint 1;\n", K::LineComment), ["# c\rprint 1;"]);
        // a name perl does not know takes one too, where a shift would make no sense
        assert_eq!(
            of_kind("croak <<EOF if $x;\nit's\nEOF\ncarp << \"A\";\nb\nA\n", K::Heredoc),
            ["<<EOF", "it's\nEOF\n", "<< \"A\"", "b\nA\n"]
        );
    }

    #[test]
    fn documentation_starts_where_a_statement_could() {
        let src = "=pod\n\ntext 'it\n\n=cut\n$x = 1;\n=head1 A\nb\n=cut x\n$y = 2;\n";
        assert_eq!(of_kind(src, K::BlockComment), ["=pod\n\ntext 'it\n\n=cut", "=head1 A\nb\n=cut x"]);
        assert_eq!(of_kind(src, K::Variable), ["$x", "$y"]);
        // not inside a statement, not behind white space, not before a digit
        assert_eq!(of_kind("$x\n=head1\n;", K::BlockComment), [""; 0]);
        assert_eq!(of_kind("1;\n =pod\n", K::BlockComment), [""; 0]);
        assert_eq!(of_kind("1;\n=1\n", K::BlockComment), [""; 0]);
        // `=cut` with letters behind it ends nothing; the text's end does, and that is no error
        let v = check_partition("1;\n=pod\na\n=cutlery\nb");
        assert_eq!(v.tokens.last().map(|t| t.kind), Some(K::BlockComment));
        assert!(!v.unterminated);
        // behind a block and behind a `;` a statement starts
        assert_eq!(of_kind("sub f ($) {\n}\n=item x\n=cut\n1;", K::BlockComment), ["=item x\n=cut"]);
        // behind a byte order mark the first line starts (PERL-3)
        let src = "\u{feff}=pod\nprint 0;\n=cut\nprint 1;\n";
        assert_eq!(of_kind(src, K::BlockComment), ["=pod\nprint 0;\n=cut"]);
        assert_eq!(texts(src)[1..], ["print", "1", ";"]);
    }

    #[test]
    fn the_text_ends_at_its_end_marker() {
        assert_eq!(
            code("1;\n__END__\n=pod\njunk 'x"),
            [(K::Number, "1"), (K::Punct, ";"), (K::Ident, "__END__"), (K::Dead, "\n=pod\njunk 'x"),]
        );
        assert_eq!(code("__DATA__ a\nb")[1], (K::Dead, " a\nb"));
        assert_eq!(code("__END__"), [(K::Ident, "__END__")]);
        // a name before `=>`, a string's text and a method are no marker
        assert_eq!(of_kind("(__END__ => 1); '__END__'; $o->__DATA__; 1", K::Dead), [""; 0]);
        // nor is one with its `=>` on the same line; on a later line perl has stopped reading (PERL-17)
        assert_eq!(of_kind("(__DATA__ \t=> 1); 1", K::Dead), [""; 0]);
        assert_eq!(code("my %h = (__END__\n=> 1); print 1;\n")[5], (K::Dead, "\n=> 1); print 1;\n"));
        assert_eq!(of_kind("(print # c\n => 1, __END__ # c\n => 1)", K::Dead), [" # c\n => 1)"]);
        // control-D and control-Z end the text where they stand as code
        assert_eq!(code("1;\u{4} 'x")[2], (K::Dead, "\u{4} 'x"));
        assert_eq!(code("1;\u{1a}2")[2], (K::Dead, "\u{1a}2"));
        assert_eq!(of_kind("'\u{4}'; 1", K::Dead), [""; 0]);
        let v = check_partition("1;\n__END__\n'x");
        assert!(!v.unterminated);
    }

    #[test]
    fn a_format_is_its_pictures_and_their_arguments() {
        // the arguments of a picture line are code (PERL-18)
        let src = "format STDOUT =\n@<<<< @>>>>\n$a, $b # x\n.\nprint 1;";
        assert_eq!(
            code(src),
            [
                (K::Ident, "format"),
                (K::Ident, "STDOUT"),
                (K::Punct, "="),
                (K::Heredoc, "@<<<< @>>>>\n"),
                (K::Variable, "$a"),
                (K::Punct, ","),
                (K::Variable, "$b"),
                (K::LineComment, "# x"),
                (K::Heredoc, "."),
                (K::Ident, "print"),
                (K::Number, "1"),
                (K::Punct, ";"),
            ]
        );
        let src = "format STDOUT =\n@<<<<<<<<<<<<<<<<\nsystem(\"echo x\")\n.\nwrite;\n";
        assert_eq!(texts(src)[3..], ["@<<<<<<<<<<<<<<<<\n", "system", "(", "\"echo x\"", ")", ".", "write", ";"]);
        // lines without a field are picture; arguments run on while a brace of theirs is open
        let src = "format =\ntext\n# @ no field\n^<< @*\n{ $a,\n  f(/x/) }\nmore\n.\n1;";
        assert_eq!(texts(src)[2..], ["text\n# @ no field\n^<< @*\n", "{", "$a", ",", "f", "(", "/x/", ")", "}", "more\n.", "1", ";"]);
        // no format starts among the arguments of one
        let nested = "format =\n@\n".repeat(3);
        assert_eq!(of_kind(&nested, K::Heredoc), ["@\n", "@\n", "@\n"]);
        assert_eq!(code("format =\n.\n1")[2], (K::Heredoc, "."));
        // a comment may stand behind the `=`
        assert_eq!(texts("format X = # c\na\n.\n")[3..], ["# c", "a\n."]);
        // one that never ends
        assert!(check_partition("format X =\na\n").unterminated);
        // elsewhere `format` is a name and `=` assigns
        assert_eq!(of_kind("$x = format; $h{format} = 1;", K::Heredoc), [""; 0]);
    }

    #[test]
    fn variables_and_the_sigils_that_dereference() {
        let src = "$x; @x; %h; &f; *g; $#a; $_; $1; $12; $::x; $Foo::Bar::x; @Foo::l; ${name}; ${ name }; ${^WARNING_BITS}; $^W";
        assert_eq!(of_kind(src, K::Variable).join("; "), src);
        // the punctuation variables, one character each
        let src = "$& $' $\" $; $, $. $/ $\\ $0 $$ $< $> $( $) $[ $] $: $! $@ $? $+ $- $*";
        assert_eq!(of_kind(src, K::Variable).join(" "), src);
        // a sigil before `$` or `{` dereferences what follows
        assert_eq!(
            code("@$r; %{$r}; $$r[0]; &$c; $#{$r}; $#$r; *{\"x\"}"),
            [
                (K::Punct, "@"),
                (K::Variable, "$r"),
                (K::Punct, ";"),
                (K::Punct, "%"),
                (K::Punct, "{"),
                (K::Variable, "$r"),
                (K::Punct, "}"),
                (K::Punct, ";"),
                (K::Punct, "$"),
                (K::Variable, "$r"),
                (K::Punct, "["),
                (K::Number, "0"),
                (K::Punct, "]"),
                (K::Punct, ";"),
                (K::Punct, "&"),
                (K::Variable, "$c"),
                (K::Punct, ";"),
                (K::Punct, "$#"),
                (K::Punct, "{"),
                (K::Variable, "$r"),
                (K::Punct, "}"),
                (K::Punct, ";"),
                (K::Punct, "$#"),
                (K::Variable, "$r"),
                (K::Punct, ";"),
                (K::Punct, "*"),
                (K::Punct, "{"),
                (K::DoubleQuoted, "\"x\""),
                (K::Punct, "}"),
            ]
        );
        // the process id, and the dereference it is not
        assert_eq!(texts("$$; $$x; $$$x"), ["$$", ";", "$", "$x", ";", "$", "$", "$x"]);
        // behind a value the same characters are operators
        assert_eq!(
            code("$a %$b; $a &$b; $a *$b; $a % 2; $a ** 2; $a %= 2; $a &&= 1"),
            [
                (K::Variable, "$a"),
                (K::Punct, "%"),
                (K::Variable, "$b"),
                (K::Punct, ";"),
                (K::Variable, "$a"),
                (K::Punct, "&"),
                (K::Variable, "$b"),
                (K::Punct, ";"),
                (K::Variable, "$a"),
                (K::Punct, "*"),
                (K::Variable, "$b"),
                (K::Punct, ";"),
                (K::Variable, "$a"),
                (K::Punct, "%"),
                (K::Number, "2"),
                (K::Punct, ";"),
                (K::Variable, "$a"),
                (K::Punct, "**"),
                (K::Number, "2"),
                (K::Punct, ";"),
                (K::Variable, "$a"),
                (K::Punct, "%="),
                (K::Number, "2"),
                (K::Punct, ";"),
                (K::Variable, "$a"),
                (K::Punct, "&&="),
                (K::Number, "1"),
            ]
        );
        // what `->` dereferences with
        assert_eq!(
            texts("$r->@*; $r->$*; $r->$#*; $r->%*; $r->&*; $r->**; $r->@[0]; $r->%{a}")
                .into_iter()
                .filter(|t| t.ends_with('*') || *t == "@" || *t == "%")
                .collect::<Vec<_>>(),
            ["@*", "$*", "$#*", "%*", "&*", "**", "@", "%"]
        );
        // braces around a name are part of it; a subscript behind them is not
        assert_eq!(
            texts("${name}[0]; ${name}{a}; ${ $x }{a}")[..9],
            ["${name}", "[", "0", "]", ";", "${name}", "{", "a", "}"]
        );
    }

    /// White space and comments between a sigil and its name: the name
    /// is the variable's, whatever it spells. (PERL-1)
    #[test]
    fn a_sigil_reaches_its_name_over_white_space() {
        assert_eq!(
            code("$ q = 1; print \"after\\n\"; $ q = 2;")[..6],
            [
                (K::Variable, "$"),
                (K::Variable, "q"),
                (K::Punct, "="),
                (K::Number, "1"),
                (K::Punct, ";"),
                (K::Ident, "print")
            ]
        );
        assert_eq!(of_kind("$ __END__ = 1; print 1;", K::Dead), [""; 0]);
        assert_eq!(of_kind("@ s = (1); print 1; my @t = (2); @ s = (3);", K::Regex), [""; 0]);
        // the punctuation variables too
        assert_eq!(of_kind("my $x = $ '; print 1; my $y = $ ';", K::SingleQuoted), [""; 0]);
        assert_eq!(of_kind("my @a = ($ \", 1); print 1; # \"", K::DoubleQuoted), [""; 0]);
        // a comment may stand there as well
        assert_eq!(
            code("$ # c\n q = 1; print 1; $ q = 2;")[..4],
            [(K::Variable, "$"), (K::LineComment, "# c"), (K::Variable, "q"), (K::Punct, "=")]
        );
        assert_eq!(texts("$# {$r}; ${ x }; % h = (); & f; $ $r; @ {$r}")[..3], ["$#", "{", "$r"]);
        let v = check_partition("$ q = 1; @ s; % y; & m; $ ");
        assert_eq!((v.unknown, v.unterminated, v.split), (0, false, false));
    }

    #[test]
    fn a_name_is_a_string_a_label_or_a_call() {
        // before `=>`, whatever it spells and with comments between
        assert_eq!(
            code("(if => 1, print => 2, x => 3, -bareword => 4)").iter().filter(|(k, _)| *k == K::Ident).count(),
            4
        );
        // a label where a statement starts, and behind the words that jump to one
        assert_eq!(texts("FOO: while (1) { next FOO if $x; redo FOO; last }")[..2], ["FOO", ":"]);
        assert_eq!(code("$x ? a : b")[3], (K::Punct, ":"));
        // packages, and the keyword behind `CORE::`
        assert_eq!(
            texts("Foo::Bar->new; Foo::->new; ::f(); CORE::print /x/"),
            ["Foo::Bar", "->", "new", ";", "Foo::", "->", "new", ";", "::f", "(", ")", ";", "CORE::print", "/x/"]
        );
        // a method's name is a name, whatever it spells
        assert_eq!(code("$o->print /2/ 1")[2..4], [(K::Ident, "print"), (K::Punct, "/")]);
        assert_eq!(
            texts("$o->SUPER::new(@_); $o->$m(1)"),
            ["$o", "->", "SUPER::new", "(", "@_", ")", ";", "$o", "->", "$m", "(", "1", ")"]
        );
        // a name perl has not seen is a string: an operator follows it
        assert_eq!(of_kind("foo /2/ 1", K::Regex), [""; 0]);
        // the file's own subs are known, with what their prototypes say
        assert_eq!(of_kind("sub k { } k /2/;", K::Regex), ["/2/"]);
        assert_eq!(of_kind("sub n() { 1 } n /2/ 3;", K::Regex), [""; 0]);
        assert_eq!(of_kind("my sub k { } k /2/;", K::Regex), ["/2/"]);
        assert_eq!(of_kind("sub b(&@) { } b { 1 } /x/, 1;", K::Regex), ["/x/"]);
        // a class behind a name is a method called the old way
        assert_eq!(
            texts("new Foo::Bar(1); new Foo /2/ 1"),
            ["new", "Foo::Bar", "(", "1", ")", ";", "new", "Foo", "/2/", "1"]
        );
        // file tests, and the letters that are none
        assert_eq!(texts("-e $f && -d _; -f($x); $x -e; -a; -bareword"), [
            "-e", "$f", "&&", "-d", "_", ";", "-f", "(", "$x", ")", ";", "$x", "-e", ";", "-", "a", ";", "-", "bareword"
        ]);
        assert_eq!(code("-s /x/")[1], (K::Regex, "/x/"));
        // the repetition operator
        assert_eq!(
            code("$x x 3; $x x= 3; (1) x3; x => 1; $y = x3")
                .into_iter()
                .filter(|(k, t)| *k == K::Ident || t.starts_with('3'))
                .collect::<Vec<_>>(),
            [
                (K::Ident, "x"),
                (K::Number, "3"),
                (K::Ident, "x"),
                (K::Number, "3"),
                (K::Ident, "x"),
                (K::Number, "3"),
                (K::Ident, "x"),
                (K::Ident, "x3"),
            ]
        );
    }

    #[test]
    fn a_handle_is_read_and_a_pattern_of_names_is_a_string() {
        assert_eq!(
            code("@a = <$fh>; @b = <STDIN>; @c = <*.c>; $d = <$x $y>; while (<>) { } <<>>;")
                .into_iter()
                .filter(|(_, t)| t.starts_with('<'))
                .collect::<Vec<_>>(),
            [
                (K::Punct, "<$fh>"),
                (K::Punct, "<STDIN>"),
                (K::DoubleQuoted, "<*.c>"),
                (K::DoubleQuoted, "<$x $y>"),
                (K::Punct, "<>"),
                (K::Punct, "<<>>"),
            ]
        );
        // behind a value `<` compares
        assert_eq!(texts("$a < $b and $c > $d; $a <=> $b; $a <= $b; $a <$b> $c"), [
            "$a", "<", "$b", "and", "$c", ">", "$d", ";", "$a", "<=>", "$b", ";", "$a", "<=", "$b", ";", "$a", "<", "$b", ">", "$c"
        ]);
        // no `>` on the line: the operator, though perl stops there
        assert_eq!(code("f(< 1)")[2], (K::Punct, "<"));
        // behind `print` a scalar may be the handle: perl guesses from the space around what follows
        assert_eq!(code("print $fh /x/;")[2], (K::Regex, "/x/"));
        assert_eq!(code("print $x / 2;")[2], (K::Punct, "/"));
        assert_eq!(code("print $fh <<EOF;\na\nEOF\n")[2], (K::Heredoc, "<<EOF"));
        assert_eq!(code("print $x << 2;")[2], (K::Punct, "<<"));
        assert_eq!(code("print $x -1; print $x - 1;")[2], (K::Punct, "-"));
        assert_eq!(code("print STDERR /x/;")[2], (K::Regex, "/x/"));
        assert_eq!(code("print {$fh} /x/;")[4], (K::Regex, "/x/"));
        assert_eq!(
            code("close FH; open(FH, '<f'); print FH;").iter().filter(|(k, t)| *k == K::Ident && *t == "FH").count(),
            3
        );
    }

    #[test]
    fn attributes_prototypes_and_signatures() {
        // a prototype is its characters, one token each
        assert_eq!(texts("sub f($$;\\@) { 1 }"), ["sub", "f", "(", "$", "$", ";", "\\", "@", ")", "{", "1", "}"]);
        assert_eq!(of_kind("sub f($$) { } sub g ($;$) { } sub h(\\[$@%]) { }", K::Variable), [""; 0]);
        // one that closes behind the body of a heredoc steps over it (PERL-5)
        let src = "print <<A; sub f(\n) ; '\nA\n) { 1 } print 1; # '\n";
        assert_eq!(
            code(src)[2..11],
            [
                (K::Punct, ";"),
                (K::Ident, "sub"),
                (K::Ident, "f"),
                (K::Punct, "("),
                (K::Heredoc, ") ; '\nA\n"),
                (K::Punct, ")"),
                (K::Punct, "{"),
                (K::Number, "1"),
                (K::Punct, "}"),
            ]
        );
        assert_eq!(of_kind(src, K::LineComment), ["# '"]);
        // with signatures on, a signature is code: names, defaults, and a pattern in a default
        assert_eq!(
            code("use v5.36; sub h($x, $y = /2/, @r) { 3 }")[6..13],
            [
                (K::Variable, "$x"),
                (K::Punct, ","),
                (K::Variable, "$y"),
                (K::Punct, "="),
                (K::Regex, "/2/"),
                (K::Punct, ","),
                (K::Variable, "@r"),
            ]
        );
        assert_eq!(
            texts("use feature 'signatures'; sub ($a, $, %o) { }")[4..],
            ["sub", "(", "$a", ",", "$", ",", "%o", ")", "{", "}"]
        );
        assert_eq!(texts("use feature 'class'; method m($y //= 1) { }")[7..10], ["$y", "//=", "1"]);
        // attributes, each with its parameter as one string
        assert_eq!(code("sub g :lvalue :Foo(a (b) 'c) { 2 } /x/"), [
            (K::Ident, "sub"),
            (K::Ident, "g"),
            (K::Punct, ":"),
            (K::Ident, "lvalue"),
            (K::Punct, ":"),
            (K::Ident, "Foo"),
            (K::SingleQuoted, "(a (b) 'c)"),
            (K::Punct, "{"),
            (K::Number, "2"),
            (K::Punct, "}"),
            (K::Regex, "/x/"),
        ]);
        assert_eq!(texts("my $c = sub : lvalue { 1 } /2/ 1;")[3..], ["sub", ":", "lvalue", "{", "1", "}", "/", "2", "/", "1", ";"]);
        assert_eq!(texts("my ($a, $b) : shared = 1; my $x :Foo(bar) = 1;"), [
            "my", "(", "$a", ",", "$b", ")", ":", "shared", "=", "1", ";", "my", "$x", ":", "Foo", "(bar)", "=", "1", ";"
        ]);
        assert_eq!(
            code("use feature 'class'; class Foo :isa(Bar) { field $x :param = 1; }")[8],
            (K::SingleQuoted, "(Bar)")
        );
        // elsewhere a `:` is the one of `?:`
        assert_eq!(code("$x ? $a : Foo(1)")[5], (K::Punct, "("));
        assert_eq!(code("my $x = $c ? $a :Foo(1)")[8], (K::Punct, "("));
        // the blocks that run by themselves are subs where a statement starts, and names elsewhere
        assert_eq!(of_kind("BEGIN { } /a/; END { } /b/; $x = END /2/ 1;", K::Regex), ["/a/", "/b/"]);
        // `use` and `package` read a name and a version
        assert_eq!(
            code("use Foo::Bar 1.2 qw(a); use 5.010; use v5.36; no if 1; package P 1.0 { } /x/"),
            [
                (K::Ident, "use"),
                (K::Ident, "Foo::Bar"),
                (K::Number, "1.2"),
                (K::SingleQuoted, "qw(a)"),
                (K::Punct, ";"),
                (K::Ident, "use"),
                (K::Number, "5.010"),
                (K::Punct, ";"),
                (K::Ident, "use"),
                (K::Number, "v5.36"),
                (K::Punct, ";"),
                (K::Ident, "no"),
                (K::Ident, "if"),
                (K::Number, "1"),
                (K::Punct, ";"),
                (K::Ident, "package"),
                (K::Ident, "P"),
                (K::Number, "1.0"),
                (K::Punct, "{"),
                (K::Punct, "}"),
                (K::Regex, "/x/"),
            ]
        );
    }

    #[test]
    fn numbers_end_where_their_grammar_does() {
        for n in [
            "1_000", "0x1f", "0b101", "0o17", "017", "1.5e3", "1e-5", "1.", "0x1.8p3", "1.2.3", "0", "0.5", "1E10",
            "0XFF",
        ] {
            assert_eq!(code(n), [(K::Number, n)], "{n}");
        }
        assert_eq!(
            code("v1.2.3; v65; $x = v5"),
            [
                (K::Number, "v1.2.3"),
                (K::Punct, ";"),
                (K::Number, "v65"),
                (K::Punct, ";"),
                (K::Variable, "$x"),
                (K::Punct, "="),
                (K::Number, "v5"),
            ]
        );
        // a `v` and digits is a name where a name is asked for
        assert_eq!(of_kind("v1 => 1; v2::f(); $h{v3}; sub v4 { } v4; $o->v5", K::Number), ["1"]);
        assert_eq!(texts("1..2; 1...2; .5; $x.5; 1e; 1.e; 0x; 08"), [
            "1", "..", "2", ";", "1", "...", "2", ";", ".5", ";", "$x", ".", "5", ";", "1", "e", ";", "1.", "e", ";", "0x", ";", "08"
        ]);
    }

    #[test]
    fn operators_are_the_longest_there_are() {
        let src = "$a **= $b; $a <=> $b; $a //= $b; $a ||= $b; $a &&= $b; $a <<= 1; $a >>= 1; $a .= $b; $a ... $b; $a ->[0]; $a => $b; $a =~ $b; $a !~ $b; $a != $b; $a == $b; $a ~~ $b; $a++; $a--";
        let ops: Vec<&str> = of_kind(src, K::Punct).into_iter().filter(|t| *t != ";").collect();
        assert_eq!(ops, [
            "**=", "<=>", "//=", "||=", "&&=", "<<=", ">>=", ".=", "...", "->", "[", "]", "=>", "=~", "!~", "!=", "==", "~~", "++", "--"
        ]);
        assert_eq!(texts("$a+++$b; $a---$b; -$a; +-$a; ...; $a ? $b : $c; \\$a; !$a; ~$a"), [
            "$a", "++", "+", "$b", ";", "$a", "--", "-", "$b", ";", "-", "$a", ";", "+", "-", "$a", ";", "...", ";", "$a", "?", "$b",
            ":", "$c", ";", "\\", "$a", ";", "!", "$a", ";", "~", "$a"
        ]);
        // where a term is expected, `~~` is two complements, as perl has it
        assert_eq!(texts("$n = ~~@l")[2..], ["~", "~", "@l"]);
        // word operators are names
        assert_eq!(
            of_kind("$a eq $b or $a lt $b and not $a cmp $b xor $a isa B", K::Ident),
            ["eq", "or", "lt", "and", "not", "cmp", "xor", "isa", "B"]
        );
    }

    #[test]
    fn the_old_package_separator_is_a_second_reading() {
        // one name to perl 5.38, a name and the start of a string without the feature
        for src in ["isn't", "$main'x = 1", "Foo'bar()", "sub Foo'f { }", "$o->Foo'm"] {
            let v = check_partition(src);
            assert!(v.split, "{src}");
            assert!(!v.unterminated, "{src}");
        }
        assert_eq!(code("isn't"), [(K::Ident, "isn't")]);
        assert_eq!(code("$main'x")[0], (K::Variable, "$main'x"));
        for src in ["$' . 'a'", "f('a')", "$x'", "print $h{a}'b'", "q'a'", "Foo::bar", "${'}"] {
            assert!(!check_partition(src).split, "{src}");
        }
    }

    #[test]
    fn what_does_not_close_runs_to_the_end() {
        for (src, last) in [
            ("$x = \"abc\n1;", K::DoubleQuoted),
            ("$x = 'abc", K::SingleQuoted),
            ("$x = `abc", K::Backtick),
            ("$x = q{ a { b }", K::SingleQuoted),
            ("f(); /abc", K::Regex),
            ("s/a/b", K::Regex),
            ("s{a}", K::Regex),
            ("tr/a/", K::Regex),
            ("print <<EOF;\nabc", K::Heredoc),
            ("print <<'EOF';\nabc", K::Nowdoc),
            ("sub f :Foo(a { }", K::SingleQuoted),
            ("@a = <a <b>;\n1", K::DoubleQuoted),
        ] {
            let v = check_partition(src);
            assert!(v.unterminated, "{src}");
            assert_eq!(v.tokens.last().map(|t| t.kind), Some(last), "{src}");
        }
        // a quoting word the text ends behind is a name
        assert_eq!(code("$x = q"), [(K::Variable, "$x"), (K::Punct, "="), (K::Ident, "q")]);
        // a byte nothing starts with
        let v = check_partition("$x = 1 \u{1} 2; \0");
        assert_eq!(v.unknown, 2);
        assert!(!v.unterminated);
    }

    #[test]
    fn what_is_past_ascii_is_a_name() {
        assert_eq!(
            code("my $\u{e9}t\u{e9} = \u{e9}t\u{e9}::f();"),
            [
                (K::Ident, "my"),
                (K::Variable, "$\u{e9}t\u{e9}"),
                (K::Punct, "="),
                (K::Ident, "\u{e9}t\u{e9}::f"),
                (K::Punct, "("),
                (K::Punct, ")"),
                (K::Punct, ";"),
            ]
        );
        // bytes that are no text lex all the same
        let raw = b"$x = '\xff\xfe'; \xff\xfe(); # \xff\n";
        let v = lex(raw);
        assert_eq!(v.tokens.iter().map(|t| t.len()).sum::<usize>(), raw.len());
        assert_eq!((v.unknown, v.unterminated), (0, false));
        // a byte order mark is no part of the code, and the form feed and the vertical tab are white space
        let v = check_partition("\u{feff}use strict;");
        assert_eq!(v.tokens[0], Token::new(K::Whitespace, 0, 3));
        assert_eq!(v.unknown, 0);
        assert_eq!(lex("1\u{c}\u{b}2").tokens[1].kind, K::Whitespace);
    }

    /// What follows a name perl would have to know is a guess, and the
    /// result says where one was made. (PERL-4)
    #[test]
    fn a_guess_behind_an_unknown_name_is_flagged() {
        let split = |src: &str| check_partition(src).split;
        // a name from elsewhere before a `/` or a `<`: perl's reading of a name it has not seen
        assert!(split("BEGIN { *ok = sub { 1 } }\nok /#/; print 1;\n"));
        assert!(split("use constant { A => 1, B => 2 };\nmy $x = A <<B;\nprint 1;\nB\n"));
        assert!(split("croak <<EOF;\nit's\nEOF\n") && split("ok < 1") && split("ok // 1"));
        // and behind the block of such a name
        assert!(split("lives_ok { 1 } /2/; print 1; #/"));
        assert!(!split("lives_ok { f(sub { 1 }) } 'name'; 1 / 2;"));
        // nothing is guessed where the name is the file's own, a keyword's, or reads one way
        for src in [
            "sub k { } k /2/;",
            "sub n() { 1 } n / 2;",
            "use constant PI => 3; my $x = PI / 2; my $y = PI <<1;",
            "use constant DEBUG => 0, 1; DEBUG / 1",
            "foo(1) / 2; Foo->bar / 2; $x / 2; foo => / 2 /;",
            "print STDERR <<EOF;\na\nEOF\n",
            "foo $x, 1; foo 1 / 2; bar; baz + 1 / 2",
            "try { 1 } catch { 2 }; 1 / 2;",
        ] {
            assert!(!split(src), "{src}");
        }
        // a sub is known in its package, and by its full name anywhere
        let src = "package A; sub f { 1 }\npackage B;\nmy $x = f /2; print 1; #/;\n";
        assert!(split(src));
        assert_eq!(of_kind(src, K::Regex), [""; 0]);
        assert_eq!(of_kind("package A; sub f { 1 } package B; A::f /2/; ::f /2/;", K::Regex), ["/2/"]);
        assert_eq!(of_kind("package A { sub f { 1 } f /1/; } f /2/; package A; f /3/;", K::Regex), ["/1/", "/3/"]);
        assert_eq!(of_kind("sub A::f { 1 } { package A; f /1/; } f /2/; sub ::g { } g /3/;", K::Regex), ["/1/", "/3/"]);
    }

    /// A word a feature turns on is a keyword where the file turns the
    /// feature on, and a name where it does not. (PERL-13)
    #[test]
    fn a_feature_word_is_a_name_without_its_feature() {
        for src in [
            "say / 2; print 1; #/;\n",
            "try / 2; print 1; #/;\n",
            "my $r = method / 2; print 1; #/;\n",
            "use v5.36; { no feature 'say'; say / 2; print 1; #/;\n }",
            "{ use feature 'say'; } say / 2; print 1; #/;\n",
            "use feature 'say'; s{a}{no feature; 1}e; no feature 'say'; say / 2; print 1; #/;\n",
        ] {
            let v = check_partition(src);
            assert_eq!(of_kind(src, K::Regex).iter().filter(|r| r.starts_with('/')).count(), 0, "{src}");
            assert_eq!(of_kind(src, K::LineComment), ["#/;"], "{src}");
            assert!(v.split, "{src}");
        }
        for src in [
            "use feature 'say'; say /x/;",
            "use v5.10; say /x/;",
            "use 5.010; { say /x/; }",
            "use feature qw(try); try { 1 } catch ($e) { 2 } /x/;",
            "use experimental 'class'; class A { method m { } /x/; }",
            "CORE::say /x/;",
        ] {
            let v = check_partition(src);
            assert_eq!(of_kind(src, K::Regex), ["/x/"], "{src}");
            assert!(!v.split, "{src}");
        }
        // where nothing hangs on the word, nothing is flagged
        let src = "say 'a'; say $x; say for 1; state $n = 0; try { 1 } catch { 2 }; my $y = fc($x) / 2;";
        assert!(!check_partition(src).split);
        // a heredoc behind `say` is read as one all the same
        assert_eq!(of_kind("say <<EOF;\nit's\nEOF\n", K::Heredoc), ["<<EOF", "it's\nEOF\n"]);
    }

    /// A delimiter past ASCII is a character under `use utf8` and a
    /// byte without, and that it is either is flagged. (PERL-14)
    #[test]
    fn a_delimiter_past_ascii_is_a_byte_or_a_character() {
        let quoted = |raw: &[u8]| {
            let v = lex(raw);
            assert_eq!(v.tokens.iter().map(|t| t.len()).sum::<usize>(), raw.len());
            (v.tokens.iter().find(|t| t.kind == K::SingleQuoted).map(|t| t.of(raw).to_vec()), v.split)
        };
        // the byte that closes stands alone: perl without `use utf8` ends the string there
        let raw = b"my $x = q \xc2\xab a \xc2; print 1; # \xc2\xab\n";
        assert_eq!(quoted(raw), (Some(b"q \xc2\xab a \xc2".to_vec()), true));
        // with it the character closes
        let raw = b"use utf8; my $x = q \xc2\xab a \xc2; print 1; # \xc2\xab\n";
        assert_eq!(quoted(raw).0, Some(raw[18..raw.len() - 1].to_vec()));
        let raw = b"{ use utf8; } my $x = q \xc2\xab a \xc2; print 1; # \xc2\xab\n";
        assert_eq!(quoted(raw).0, Some(b"q \xc2\xab a \xc2".to_vec()));
        // glued to the word, a letter's first byte quotes too where it can
        assert_eq!(quoted(b"q\xc3\xa9 a \xc3; 1"), (Some(b"q\xc3\xa9 a \xc3".to_vec()), true));
        assert_eq!(quoted(b"use utf8; q\xc3\xa9 a \xc3; 1").0, None);
        // in text that is UTF-8 the byte reading cannot run, and the character is the delimiter
        for src in ["q \u{ab}a\u{bb}b\u{ab} 1", "use utf8; q \u{ab}a\u{bb}b\u{ab} 1", "s\u{ab}a\u{ab}b\u{ab}g"] {
            let v = check_partition(src);
            assert!(v.split && !v.unterminated, "{src}");
            assert_eq!(v.tokens.iter().filter(|t| matches!(t.kind, K::SingleQuoted | K::Regex)).count(), 1, "{src}");
        }
        // a byte that is no character has one reading
        assert!(!lex(b"q\xff#\xff; 1").split);
        assert!(!check_partition("q\u{e9}a\u{e9}; q{a}; m/\u{ab}/").split);
    }

    /// A heredoc named inside an interpolation has its body behind the
    /// literal, where the lexer reads code: that is said. (PERL-10)
    #[test]
    fn a_heredoc_named_in_an_interpolation_is_flagged() {
        for src in [
            "print \"@{[ <<A ]}\";\n__END__\nA\nprint 1;\n",
            "my $s = \"a\" =~ m/@{[ <<A ]}/;\n=pod\nA\nprint 1;\n",
            "print \"${\\ <<\"A\"}\";\nx\nA\n",
            "print qq{@{[ <<~A ]}};\n x\n A\n",
            "my @l = `echo @{[ <<'A' ]}`;\nx\nA\n",
            "s/@{[ <<A ]}/f()/e;\nx\nA\n",
        ] {
            assert!(check_partition(src).unterminated, "{src}");
        }
        // the body is inside the literal, no heredoc is named, or nothing interpolates
        for src in [
            "print \"@{[ <<A ]}\nx\nA\n\";",
            "print \"@{[ 1 << 2 ]} $x <<A\"; print \"a <<A @{[ 1 ]}\";",
            "print '@{[ <<A ]}'; print q{@{[ <<A ]}}; m'@{[ <<A ]}'; tr/@{<<A//;",
            "print <<\"A\" . \"@{[ 1 ]}\";\nx\nA\n",
        ] {
            assert!(!check_partition(src).unterminated, "{src}");
        }
    }

    /// A heredoc named in the code of a substitution, with no line of
    /// the code left for it, has its body behind the substitution. (PERL-7)
    #[test]
    fn a_heredoc_in_evaluated_code_has_its_body_behind_the_line() {
        let src = "$_ = 'a'; s{a}{ <<A }e;\n=pod\nA\nprint 1;\n";
        let v = check_partition(src);
        assert!(!v.unterminated);
        assert_eq!(of_kind(src, K::Heredoc), ["<<A", "=pod\nA\n"]);
        assert_eq!(of_kind(src, K::BlockComment), [""; 0]);
        assert_eq!(texts(src)[6..], ["}e", ";", "=pod\nA\n", "print", "1", ";"]);
        // behind the bodies the line already has, and before the ones it names later
        let src = "print <<X; s/a/<<A . <<'B'/e; print <<Y;\nx\nX\na\nA\nb\nB\ny\nY\n1;";
        assert!(!check_partition(src).unterminated);
        assert_eq!(of_kind(src, K::Heredoc), ["<<X", "<<A", "<<Y", "x\nX\n", "a\nA\n", "y\nY\n"]);
        assert_eq!(of_kind(src, K::Nowdoc), ["<<'B'", "b\nB\n"]);
        // with a line of the code left, the body is in the code
        let src = "s{a}{ <<A\nx\nA\n}e;\nprint 1;";
        assert_eq!(of_kind(src, K::Heredoc), ["<<A", "x\nA\n"]);
        assert_eq!(texts(src)[3..], ["}e", ";", "print", "1", ";"]);
        // in code inside code
        let src = "s{a}{ s{b}{ <<A }e }e;\nx\nA\n1;";
        assert_eq!(of_kind(src, K::Heredoc), ["<<A", "x\nA\n"]);
        // no line that ends it, and bodies in two places at once
        assert!(check_partition("s{a}{ <<A }e;\nx\n").unterminated);
        assert!(check_partition("print <<X; s{a}{ <<A\nx\nA\n}e;\nx\nX\n").unterminated);
    }

    /// Without signatures the parentheses behind a sub's name are one
    /// string to perl, whatever they hold. (PERL-12)
    #[test]
    fn a_signature_is_code_where_the_file_turns_signatures_on() {
        let string = |src: &str| {
            let v = check_partition(src);
            (v.tokens.iter().filter(|t| t.kind == K::SingleQuoted).map(|t| t.text(src).to_owned()).collect::<Vec<_>>(), v.split)
        };
        assert_eq!(string("sub f (#) { 1 } print 1;\n"), (vec!["(#)".to_owned()], true));
        assert_eq!(of_kind("sub f (#) { 1 } print 1;\n", K::LineComment), [""; 0]);
        assert_eq!(string("sub f ( ' ) { 1 } print 1; sub g ( ' ) { 1 }").0, ["( ' )", "( ' )"]);
        assert_eq!(string("my $f = sub (#) { 1 }; print 1;\n").0, ["(#)"]);
        assert_eq!(string("sub f ($x, $y = 5) { }"), (vec!["($x, $y = 5)".to_owned()], true));
        // what the first character says of a call is kept
        assert_eq!(of_kind("sub b(&x) { } b { 1 } /x/, 1;", K::Regex), ["/x/"]);
        // one that never closes runs to the end, as perl has it
        assert!(check_partition("sub f (x { 1 }").unterminated);
        // a prototype is no second reading
        assert!(!check_partition("sub f ($$) { } sub g () { }").split);
        // every way a file turns signatures on
        for on in [
            "use feature 'signatures';",
            "use feature qw(say signatures);",
            "use feature ':5.36';",
            "use feature qw(:all);",
            "use experimental 'signatures';",
            "use experimental::signatures;",
            "use v5.36;",
            "use 5.036;",
            "use 5.36.0;",
            "use Mojo::Base -signatures;",
            "use Mojo::Base 'Mojolicious', -signatures;",
        ] {
            let src = format!("{on} sub f ($x = \")\") {{ 1 }} print 1; #\")\n");
            let v = check_partition(&src);
            // a module's word for it is believed, and said to be a module's
            assert_eq!(v.split, on.contains("Mojo"), "{on}");
            assert_eq!(of_kind(&src, K::DoubleQuoted), ["\")\""], "{on}");
        }
        // and the ways that do not: an older perl, another feature, a list that is computed
        for off in [
            "use v5.34;",
            "use 5.010;",
            "use feature 'say';",
            "use feature grep { 0 } 'signatures';",
            "use feature 'signatures' x 0;",
            "use feature 'signatures'; no feature 'signatures';",
            "use v5.36; no feature ':all';",
            "use v5.36; use v5.10;",
            "use v5.36; no feature grep { 1 } 'say';",
            "{ use feature 'signatures'; }",
            "use feature ();",
            "use feature ( ) ; use feature;",
            "sub g { use v5.36; [1] } ",
            "s/a/use feature 'signatures'; 1/e;",
        ] {
            let src = format!("{off} sub f (#) {{ 1 }} print 1;\n");
            assert!(check_partition(&src).split, "{off}");
            assert_eq!(of_kind(&src, K::LineComment), [""; 0], "{off}");
        }
        // inside its block the pragma holds
        assert!(!check_partition("{ use feature 'signatures'; sub f ($x) { } }").split);
        assert_eq!(version_minor(b"5.010_001"), Some(10));
        assert_eq!((version_minor(b"5.01"), version_minor(b"v5"), version_minor(b"6.0"), version_minor(b"v5.8.1")), (Some(10), Some(0), None, Some(8)));
    }

    /// perl decodes UTF-16 before it reads a line; the tokens are of
    /// the bytes, and the result says so. (PERL-11)
    #[test]
    fn utf16_is_flagged_and_not_read() {
        let utf16 = |text: &str, le: bool| -> Vec<u8> {
            text.encode_utf16().flat_map(|unit| if le { unit.to_le_bytes() } else { unit.to_be_bytes() }).collect()
        };
        // a first line that leaves no stray NUL: a comment to perl, `__END__` to the bytes
        let mut raw = b"\xff\xfe#\x00\x0a\x20\x5f\x5f\x45\x4e\x44\x5f\x5f\x20\x0a\x00".to_vec();
        raw.extend(utf16("print \"after\\n\";\n", true));
        let v = lex(&raw);
        assert!(v.transcoded);
        assert_eq!(v.tokens.iter().map(|t| t.len()).sum::<usize>(), raw.len());
        assert!(v.literal_spans().is_empty() && v.heredoc_spans().is_empty());
        // with a mark of either order, and without one
        for (mark, le) in [(&b"\xff\xfe"[..], true), (b"\xfe\xff", false), (b"", true), (b"", false)] {
            let mut raw = mark.to_vec();
            raw.extend(utf16("print 1;\n", le));
            assert!(lex(&raw).transcoded, "{raw:?}");
        }
        for raw in [&b"print 1;\n"[..], b"\xef\xbb\xbfprint 1;", b"p\0\n\0", b"\0p\0", b"\0\0\0p", b"\xef\0p\0", b""] {
            assert!(!lex(raw).transcoded, "{raw:?}");
        }
        assert!(lex(b"p\0r\0").transcoded);
    }

    #[test]
    fn the_code_view_is_the_code() {
        let src = "my $x = 1; # one\n=pod\n\nabout 'it\n\n=cut\nprint <<EOF;\n# kept\nEOF\n__END__\nrest\n";
        let v = check_partition(src);
        let view = v.code_view(src);
        assert!(!view.text.contains("# one") && !view.text.contains("about") && !view.text.contains("rest"));
        assert!(view.text.contains("my $x = 1;") && view.text.contains("# kept"));
        assert_eq!(v.comment_spans().len(), 3);
        assert_eq!(v.heredoc_spans().len(), 2);
    }

    /// No input takes more than a pass, and none grows the stack.
    #[test]
    fn hostile_input_is_linear() {
        for unit in [
            "{", "}", "(", "[", "<", "< ", "<<", "<<A ", "<<A\n", "<<\"", "${", "$#{", "@{", "s{a}{", "s{a}{}e ", "}e", "s/a/", "q{", "'",
            "\"", "`", "/", "/ ", "=pod\n", "\n=cut", "=", "sub f(", "sub(", ":a(", "my $x :", "->", "-e ", "$", "$$", "::", "'a",
            "a'", "print $x ", "{'a',", "{q ", "map {", "x=", "1.", "v1.", "#", "# \n", "format =\n", "__END__", "\u{4}", "\\", "?",
            "{\"", "s{a}{s{a}{", "print <<A . q{\n", "f <", "$x{", "$x[", "${ a", "y ", "q\u{ab}", "$ ",
        ] {
            let src = unit.repeat(400_000 / unit.len());
            let t0 = Instant::now();
            let v = check_partition(&src);
            assert!(t0.elapsed() < Duration::from_secs(2), "{unit:?} took {:?}", t0.elapsed());
            assert!(!v.tokens.is_empty());
        }
        // one long line of heredoc names, closed and not, at a size where a pass per name shows (PERL-6)
        for unit in ["<<\"a\" . ", "x <<\"A", "<<~'' . ", "<<\"a <<'b <<`c "] {
            let src = unit.repeat(800_000 / unit.len());
            let t0 = Instant::now();
            let v = check_partition(&src);
            assert!(t0.elapsed() < Duration::from_secs(2), "{unit:?} took {:?}", t0.elapsed());
            assert!(!v.tokens.is_empty());
        }
    }

    /// Pseudo-random inputs over the bytes and the words that matter:
    /// the partition holds, nothing panics, and the view maps back in
    /// order.
    #[test]
    fn random_inputs_partition_cleanly() {
        let alphabet: &[u8] = b"/\\'\"`${}()[]<>#=-+*%&@!~?:;,. \n\r\tasxqym1_e\x0b\0\x04";
        let words: &[&str] = &[
            "<<EOF", "<<\"A\"", "<<~B", "\nEOF\n", "\nA\n", "=pod\n", "\n=cut\n", "__END__", "s{", "}{", "}e", "/e", "qw(", "qq{",
            "tr/", "sub f", "sub (", "my $x", " :a(", "print $fh ", "print ", "map {", "->", "=>", "::", "$#{", "${", "format X =\n",
            "\n.\n", "\u{e9}", "\u{2028}", "isn't", "0x1f", "1.5e3", "v1.2", "-e ", "use ", "x=", "//", "<$fh>", "<*.c>",
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for round in 0..6000 {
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
            let v = check_partition(&text);
            let view = v.code_view(&text);
            let back: Vec<usize> = (0..=view.text.len()).map(|i| view.to_raw(i)).collect();
            assert!(back.windows(2).all(|w| w[0] < w[1]), "the way back is out of order for {text:?}");
            assert!(back.last().is_some_and(|&end| end <= text.len()));
            assert_eq!(v.code_view_bytes(text.as_bytes()).text, view.text.as_bytes());
            check_partition(&view.text);
        }
    }
}
