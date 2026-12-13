// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
What every lexer here answers in: [`Token`]s, each a byte range of the
text and its [`Kind`], and [`Lexed`], the tokens of one text with what the
lexer had to recover from on the way.

The kinds are one set for all the languages, so that what is built on
them (the code view, a rule's "not in a comment", a viewer's colours) is
written once. A kind only one language has (PHP's tags, JavaScript's
template literals) is simply never given by the others.
*/

use std::ops::Range;

use strum::Display;

/// A stretch of a text in bytes: where it starts, and where it ends
/// (exclusive).
pub type Span = (usize, usize);

/**
What a token is, as far as lexing alone can tell. A name is a name here:
whether it is a keyword, a constant or a function called is the reader's
question, and each language's module has the tables to answer it with.
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display)]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum Kind {
    /// Text outside the code: the HTML around PHP.
    Markup,
    /// What enters the code from markup: `<?php`, `<?=`, `<?`.
    OpenTag,
    /// What leaves it: `?>`.
    CloseTag,
    /// White space that stays on its line.
    Whitespace,
    /// White space holding at least one line break.
    Newline,
    /// `/* ... */`, a docblock too; Perl's documentation (POD), from its
    /// `=word` line through its `=cut` line.
    BlockComment,
    /// `// ...` or `# ...`, without the line break that ends it.
    LineComment,
    /// `$name`; in Perl a name behind any of its sigils (`@list`,
    /// `%hash`, `&code`, `*glob`, `$#list`).
    Variable,
    /// A name, with its namespace separators where the language has
    /// them, and with the `@` or `#` CSS writes in front of some.
    Ident,
    Number,
    /// `'...'`, quotes included, and Python's prefix (`r'...'`) and
    /// tripled quotes with them. Perl's `q` and `qw` with their
    /// delimiters.
    SingleQuoted,
    /// `"..."`, likewise, and Perl's `qq`.
    DoubleQuoted,
    /// PHP's and Perl's `` `...` ``: a shell command spelled as syntax,
    /// and so no string to anything that asks what a text runs. Perl's
    /// `qx` and a heredoc named in backticks are the same thing.
    Backtick,
    /// A piece of a JavaScript template literal: from its backtick or the
    /// `}` that ends an interpolation, to the `${` that opens the next
    /// one or the closing backtick. Of a Python f-string likewise, from
    /// its prefix or a `}` to a `{` or the closing quote, a format
    /// specification included.
    Template,
    /// `<<<ID` to its closing `ID`: a string that interpolates. In
    /// Perl two tokens, `<<ID` and the body that starts on the next
    /// line, with the rest of the first line between them; the picture
    /// of a Perl `format` as well.
    Heredoc,
    /// `<<<'ID'` to its closing `ID`: a string that does not. Perl's
    /// `<<'ID'` and its body, likewise two tokens.
    Nowdoc,
    /// A regular expression literal with its flags. In Perl a match,
    /// a substitution or a transliteration with both of its parts; of
    /// a substitution whose replacement is code (`s///e`), the pieces
    /// before and behind that code.
    Regex,
    /// CSS's `url(...)` with its address unquoted, from the name to the
    /// `)`: no comment and no string opens inside it.
    Url,
    /// An operator or a bracket, the longest the language has at that
    /// place. Perl's file tests (`-e`) and its reading of a handle
    /// (`<FH>`) are one each.
    Punct,
    /// A byte no token starts with.
    Unknown,
    /// Text the interpreter never reads as code: what follows PHP's
    /// `__halt_compiler();`, or Perl's `__END__` and `__DATA__`.
    Dead,
}

/**
One token: its kind and its bytes in the text. Offsets are `u32`, which
halves what a token takes; a text they cannot address is not lexed at all
(see [`Lexed`]).
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Token {
    pub kind: Kind,
    pub start: u32,
    pub end: u32,
}

/**
The tokens of one text, and what the lexer had to recover from.

The tokens partition the text: they are in order, each starts where the
one before it ended, and together they cover every byte. No input fails
to lex: an unclosed string or comment runs to the end of the text
(`unterminated`), a byte nothing starts with is a [`Kind::Unknown`] token
(`unknown`), and the lexer goes on.

The one text that is not partitioned is one longer than `u32::MAX` bytes:
it gets a single [`Kind::Unknown`] token and no structure, and counts as
`unterminated`, so that its having no code region is not read as its
having no code.
*/
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lexed {
    pub tokens: Vec<Token>,
    /// How many [`Kind::Unknown`] tokens there are.
    pub unknown: u32,
    /// A string, comment or heredoc ran to the end of the text, or an
    /// interpolation's end could not be found: where the literals end is
    /// then a guess, and the span lists below vouch for none of them.
    pub unterminated: bool,
    /// The whole text is code, from its first byte: a language that needs
    /// no opening tag, or PHP's with no tag anywhere (as `eval` reads its
    /// argument).
    pub tagless: bool,
    /// The text has a second reading that differs from this one, and
    /// which of them is run is not the text's to say: a host's setting
    /// (PHP's doubtful openers, `php::Tags`), how the text is loaded
    /// (JavaScript as a script or a module, `js::Goal`), the version or
    /// the engine that reads it, or what a lexer cannot know (the subs
    /// and features a Perl file gets from elsewhere, whether `yield` is
    /// a word). Each module's docs list its shapes and say which reading
    /// was made; where no second lexing is offered, the flag is all
    /// there is.
    pub split: bool,
    /// The bytes are not the text the interpreter reads: it decodes them
    /// first (UTF-16, a declared codec that moves ASCII) or drops some
    /// (a NUL in the way). The tokens are of the bytes as they stand, and
    /// the span lists below vouch for no literal.
    pub transcoded: bool,
}

impl Kind {
    /// What a reader of the code skips: a comment, or text that is never
    /// run.
    pub const fn is_comment(self) -> bool {
        matches!(self, Kind::BlockComment | Kind::LineComment | Kind::Dead)
    }

    /**
    A string that cannot be opened by accident. A quoted string is left
    out on purpose: where every quote of a file is backslash-escaped, a
    lexer reads most of the file as one long string, so "inside quotes"
    is something one backslash can arrange. A heredoc needs a label of its
    own and a line that holds nothing else.
    */
    pub const fn is_heredoc(self) -> bool {
        matches!(self, Kind::Heredoc | Kind::Nowdoc)
    }

    /// A string literal of any spelling, an unquoted address in CSS
    /// among them. [`Kind::Backtick`] is not one: its body is the most
    /// executed text in the file.
    pub const fn is_literal(self) -> bool {
        matches!(
            self,
            Kind::SingleQuoted
                | Kind::DoubleQuoted
                | Kind::Template
                | Kind::Heredoc
                | Kind::Nowdoc
                | Kind::Url
        )
    }

    pub const fn is_space(self) -> bool {
        matches!(self, Kind::Whitespace | Kind::Newline)
    }

    /// Something the interpreter reads as code: not space, not a comment,
    /// not markup or the tags around the code.
    pub const fn is_code(self) -> bool {
        !(self.is_space()
            || self.is_comment()
            || matches!(self, Kind::Markup | Kind::OpenTag | Kind::CloseTag))
    }

    /// A token that would merge with a neighbour of the same sort if
    /// nothing stood between them: `foo` and `bar`, `$a` and `1`, and in
    /// CSS a name and the `url(` behind it.
    pub const fn is_wordy(self) -> bool {
        matches!(self, Kind::Variable | Kind::Ident | Kind::Number | Kind::Url)
    }
}

impl Token {
    pub const fn new(kind: Kind, start: u32, end: u32) -> Self {
        Self { kind, start, end }
    }

    pub const fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }

    pub const fn span(&self) -> Span {
        (self.start as usize, self.end as usize)
    }

    pub const fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.end == self.start
    }

    /// The token's bytes in `text`, the text it was lexed from; nothing
    /// for any other.
    pub fn of<'a>(&self, text: &'a [u8]) -> &'a [u8] {
        text.get(self.range()).unwrap_or_default()
    }

    /// The token's text in `text`, the text it was lexed from; nothing for
    /// any other.
    pub fn text<'a>(&self, text: &'a str) -> &'a str {
        text.get(self.range()).unwrap_or_default()
    }
}

impl Lexed {
    /// The one token of a text too long to address.
    pub(crate) fn unaddressable() -> Self {
        Self {
            tokens: vec![Token::new(Kind::Unknown, 0, u32::MAX)],
            unknown: 1,
            unterminated: true,
            ..Self::default()
        }
    }

    /// Whether `len` bytes are more than a token's offsets reach.
    pub(crate) const fn too_long(len: usize) -> bool {
        len > u32::MAX as usize
    }

    /**
    Room for the tokens a text is expected to have, asked for before it is
    read. A text of few tokens (one string of half a gigabyte) needs none
    of it, so where the room is not to be had the vector grows as it
    must instead of the process ending here.
    */
    pub(crate) fn reserve(&mut self, tokens: usize) {
        let _ = self.tokens.try_reserve(tokens);
    }

    pub(crate) fn push(&mut self, kind: Kind, start: usize, end: usize) {
        debug_assert!(end > start, "empty token");
        self.tokens.push(Token::new(kind, start as u32, end as u32));
    }

    /**
    The byte ranges that are run: from each opening tag to its closing
    tag, to the text that is never read ([`Kind::Dead`]), or to the end.
    The whole text, less what is dead, where it needs no tag: there a
    region opens again behind dead text that live text follows, as the
    body of a Perl heredoc named on the line of its `__END__` does.
    */
    pub fn code_regions(&self) -> Vec<Span> {
        let mut out: Vec<Span> = Vec::new();
        let mut open: Option<usize> = self.tagless.then_some(0);
        // behind dead text, where no tag is needed: what follows is run again
        let mut dead = false;
        for t in &self.tokens {
            match t.kind {
                Kind::OpenTag if open.is_none() => open = Some(t.start as usize),
                Kind::CloseTag => {
                    if let Some(o) = open.take() {
                        out.push((o, t.end as usize));
                    }
                }
                /* a halt spelled with a `;` leaves no closing tag behind
                   it: without this the region would run on over the data
                   that follows */
                Kind::Dead => {
                    if let Some(o) = open.take()
                        && o < t.start as usize
                    {
                        out.push((o, t.start as usize));
                    }
                    dead = self.tagless;
                }
                _ if dead => {
                    open = Some(t.start as usize);
                    dead = false;
                }
                _ => {}
            }
        }
        if let (Some(o), Some(last)) = (open, self.tokens.last()) {
            out.push((o, last.end as usize));
        }
        out
    }

    /// Where the comments are, and the text that is never run.
    pub fn comment_spans(&self) -> Vec<Span> {
        self.tokens.iter().filter(|t| t.kind.is_comment()).map(Token::span).collect()
    }

    /**
    Where the heredocs and nowdocs are ([`Kind::is_heredoc`]): the
    literals a "not inside a string" may trust.

    Empty when the lexer had to recover (`unterminated`) or read bytes
    that are not the interpreter's text (`transcoded`). A heredoc whose
    label never comes swallows the rest of the text, and a span the lexer
    is not sure of must not be what silences a reader.
    */
    pub fn heredoc_spans(&self) -> Vec<Span> {
        self.spans_of(Kind::is_heredoc)
    }

    /// Where every string literal is ([`Kind::is_literal`]). Empty when
    /// the lexer had to recover, as [`Lexed::heredoc_spans`] is.
    pub fn literal_spans(&self) -> Vec<Span> {
        self.spans_of(Kind::is_literal)
    }

    /// Whether the literals are where the tokens say: not where the lexer
    /// had to recover, nor where the bytes are not the text that is run.
    pub(crate) const fn vouches(&self) -> bool {
        !(self.unterminated || self.transcoded)
    }

    fn spans_of(&self, want: fn(Kind) -> bool) -> Vec<Span> {
        if !self.vouches() {
            return Vec::new();
        }
        self.tokens.iter().filter(|t| want(t.kind)).map(Token::span).collect()
    }

    /**
    Whether a comment sits between two code tokens with nothing but
    space, line breaks and further comments around it: `eval/**/(`,
    `eval /* x */ (`, and with the line broken `eval // x` before a `(`
    on the next line.

    That is the placement a pattern over the text cannot see past (no
    `\s*` crosses a comment's own text, on one line or over several), so
    it is the question to ask before paying for a
    [`CodeView`](crate::CodeView). A file whose comments all stand before
    its first code token, behind its last, or next to markup and tags
    needs no view.
    */
    pub fn has_inline_comment(&self) -> bool {
        /* One pass: a code token, then a run of spaces, line breaks and
           comments holding at least one comment, then a code token.
           Anything else (markup, a tag, dead text) ends the run. Walking
           out from each comment in both directions instead reads a run
           of them once per comment in it. */
        let mut code_before = false;
        let mut comment = false;
        for t in &self.tokens {
            match t.kind {
                Kind::BlockComment | Kind::LineComment => comment |= code_before,
                Kind::Whitespace | Kind::Newline => {}
                k if k.is_code() => {
                    if comment {
                        return true;
                    }
                    code_before = true;
                }
                _ => {
                    code_before = false;
                    comment = false;
                }
            }
        }
        false
    }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_what_a_reader_asks() {
        assert!(Kind::Dead.is_comment() && Kind::LineComment.is_comment() && !Kind::Markup.is_comment());
        assert!(Kind::Nowdoc.is_heredoc() && Kind::Nowdoc.is_literal());
        assert!(Kind::Template.is_literal() && !Kind::Template.is_heredoc());
        assert!(!Kind::Backtick.is_literal() && Kind::Backtick.is_code());
        assert!(!Kind::OpenTag.is_code() && !Kind::Newline.is_code() && Kind::Regex.is_code());
        assert!(Kind::Number.is_wordy() && !Kind::Punct.is_wordy());
        assert_eq!(Kind::BlockComment.to_string(), "block_comment");
    }

    #[test]
    fn a_token_reads_its_own_text_only() {
        let t = Token::new(Kind::Ident, 2, 5);
        assert_eq!((t.len(), t.is_empty(), t.range(), t.span()), (3, false, 2..5, (2, 5)));
        assert_eq!(t.text("a bcd e"), "bcd");
        assert_eq!(t.of(b"a bcd e"), b"bcd");
        // another text: out of range, or inside a character
        assert_eq!(t.text("ab"), "");
        assert_eq!(t.text("aéé"), "");
        assert_eq!(t.of(b"ab"), b"");
    }

    #[test]
    fn a_comment_between_code_is_inline_on_any_line() {
        use Kind as K;
        let of = |kinds: &[Kind]| {
            let tokens = kinds.iter().zip(0..).map(|(&kind, at)| Token::new(kind, at, at + 1)).collect();
            Lexed { tokens, ..Lexed::default() }.has_inline_comment()
        };
        assert!(of(&[K::Ident, K::BlockComment, K::Punct]));
        assert!(of(&[K::Ident, K::Whitespace, K::BlockComment, K::BlockComment, K::Whitespace, K::Punct]));
        // a line break on either side hides the two from a pattern as well
        assert!(of(&[K::Ident, K::BlockComment, K::Newline, K::Punct]));
        assert!(of(&[K::Ident, K::Newline, K::BlockComment, K::Punct]));
        assert!(of(&[K::Ident, K::Whitespace, K::LineComment, K::Newline, K::Punct]));
        assert!(of(&[K::Ident, K::Newline, K::LineComment, K::Newline, K::Punct]));
        // before the first code, behind the last, and across a tag: nothing to hide
        assert!(!of(&[K::LineComment, K::Newline, K::BlockComment, K::Ident, K::Punct]));
        assert!(!of(&[K::Ident, K::Punct, K::Whitespace, K::LineComment, K::Newline]));
        assert!(!of(&[K::Ident, K::BlockComment, K::CloseTag, K::Markup, K::OpenTag, K::Punct]));
        assert!(!of(&[K::Ident, K::LineComment, K::Dead]));
        assert!(!of(&[]));
    }

    #[test]
    fn regions_and_spans() {
        let token = |kind, start, end| Token::new(kind, start, end);
        let lexed = Lexed {
            tokens: vec![
                token(Kind::Markup, 0, 3),
                token(Kind::OpenTag, 3, 8),
                token(Kind::BlockComment, 8, 12),
                token(Kind::SingleQuoted, 12, 15),
                token(Kind::CloseTag, 15, 17),
                token(Kind::Markup, 17, 20),
                token(Kind::OpenTag, 20, 22),
                token(Kind::Nowdoc, 22, 30),
                token(Kind::Dead, 30, 40),
            ],
            ..Lexed::default()
        };
        assert_eq!(lexed.code_regions(), [(3, 17), (20, 30)]);
        assert_eq!(lexed.comment_spans(), [(8, 12), (30, 40)]);
        assert_eq!(lexed.literal_spans(), [(12, 15), (22, 30)]);
        assert_eq!(lexed.heredoc_spans(), [(22, 30)]);
        assert!(!lexed.has_inline_comment());
        // a lexer that had to recover vouches for no literal
        let unsure = Lexed { unterminated: true, ..lexed.clone() };
        assert!(unsure.literal_spans().is_empty() && unsure.heredoc_spans().is_empty());
        assert_eq!(unsure.comment_spans().len(), 2);
        // nor does one that read bytes the interpreter decodes first
        let recoded = Lexed { transcoded: true, ..lexed.clone() };
        assert!(recoded.literal_spans().is_empty() && recoded.heredoc_spans().is_empty());
        // without a tag the whole text is code
        let tagless = Lexed { tokens: vec![token(Kind::Ident, 0, 4)], tagless: true, ..Lexed::default() };
        assert_eq!(tagless.code_regions(), [(0, 4)]);
        // and what follows dead text there is run again
        let reopened = Lexed {
            tokens: vec![token(Kind::Ident, 0, 4), token(Kind::Dead, 4, 6), token(Kind::Heredoc, 6, 9), token(Kind::Dead, 9, 12)],
            tagless: true,
            ..Lexed::default()
        };
        assert_eq!(reopened.code_regions(), [(0, 4), (6, 9)]);
        let dead = Lexed { tokens: vec![token(Kind::Dead, 0, 4)], tagless: true, ..Lexed::default() };
        assert!(dead.code_regions().is_empty());
        // a closing tag there ends what is run for good: markup follows it
        let closed = Lexed {
            tokens: vec![token(Kind::Ident, 0, 4), token(Kind::CloseTag, 4, 6), token(Kind::Markup, 6, 9)],
            tagless: true,
            ..Lexed::default()
        };
        assert_eq!(closed.code_regions(), [(0, 6)]);
        let huge = Lexed::unaddressable();
        assert!(huge.unknown == 1 && huge.unterminated && huge.code_regions().is_empty());
        assert!(Lexed::too_long(u32::MAX as usize + 1) && !Lexed::too_long(u32::MAX as usize));
    }
}
