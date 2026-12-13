// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The code view: a text with its comments taken out, and the way back to
where each byte of it stands in the text. See [`CodeView`].
*/

use std::ops::Range;

use crate::token::{Kind, Lexed, Span};

/**
The comment-free text of a [`Lexed`], from [`Lexed::code_view`] for a
`&str` (the view is a `String`) or [`Lexed::code_view_bytes`] for the
bytes of a file that may not be UTF-8 (the view is a `Vec<u8>`).

A comment wedged between every two tokens defeats every pattern that
asks for one thing near another: `eval/**/(/**/$_POST` holds no
`eval(`. Asking whether a match starts inside a comment does not help,
since that match is never found. Reading the view as well as the text
does, and [`CodeView::to_raw`] places a hit in the view in the file.

A removed comment leaves one space only where its neighbours would
otherwise merge into a token that was never written (`foo/**/bar`), or
into the opening of a comment that was never written (a `/` before it
and a `*` behind it, as CSS can have and a JavaScript regular expression
before a multiplication); between punctuation
it is simply gone, so `$_POST/**/[` reads `$_POST[`.
Text that is never run ([`Kind::Dead`]) goes the way of a comment.
Everything else is kept byte for byte, markup and strings with their
`//` and `#` included.
*/
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeView<T = String> {
    pub text: T,
    /// What is run ([`Lexed::code_regions`]), in the view's offsets.
    pub code: Vec<Span>,
    /// The heredocs and nowdocs ([`Lexed::heredoc_spans`]), in the view's
    /// offsets; none where the lexer had to recover.
    pub heredoc: Vec<Span>,
    /// Every string literal ([`Lexed::literal_spans`]), in the view's
    /// offsets; none where the lexer had to recover.
    pub literal: Vec<Span>,
    /// Where the view stops running parallel to the text, in order.
    cuts: Vec<Cut>,
}

/// From `view` on, a byte of the view stands `raw - view` further on in
/// the text, until the next cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cut {
    view: u32,
    raw: u32,
}

/// What a view can be made of: text, or bytes.
trait Source {
    /// What the view of it is kept in.
    type View: Default;

    fn size(&self) -> usize;
    fn byte(&self, at: usize) -> Option<u8>;
    /// Whether `range` is a part of it.
    fn holds(&self, range: Range<usize>) -> bool;
    fn part(&self, range: Range<usize>) -> Option<&Self>;
    fn view(capacity: usize) -> Self::View;
    fn len(view: &Self::View) -> usize;
    fn push(view: &mut Self::View, part: &Self);
    fn push_space(view: &mut Self::View);
}

impl Source for str {
    type View = String;

    fn size(&self) -> usize {
        self.len()
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.as_bytes().get(at).copied()
    }

    fn holds(&self, range: Range<usize>) -> bool {
        range.start <= range.end && self.is_char_boundary(range.start) && self.is_char_boundary(range.end)
    }

    fn part(&self, range: Range<usize>) -> Option<&str> {
        self.get(range)
    }

    fn view(capacity: usize) -> String {
        String::with_capacity(capacity)
    }

    fn len(view: &String) -> usize {
        view.len()
    }

    fn push(view: &mut String, part: &str) {
        view.push_str(part);
    }

    fn push_space(view: &mut String) {
        view.push(' ');
    }
}

impl Source for [u8] {
    type View = Vec<u8>;

    fn size(&self) -> usize {
        self.len()
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.get(at).copied()
    }

    fn holds(&self, range: Range<usize>) -> bool {
        range.start <= range.end && range.end <= self.len()
    }

    fn part(&self, range: Range<usize>) -> Option<&[u8]> {
        self.get(range)
    }

    fn view(capacity: usize) -> Vec<u8> {
        Vec::with_capacity(capacity)
    }

    fn len(view: &Vec<u8>) -> usize {
        view.len()
    }

    fn push(view: &mut Vec<u8>, part: &[u8]) {
        view.extend_from_slice(part);
    }

    fn push_space(view: &mut Vec<u8>) {
        view.push(b' ');
    }
}

impl<T> CodeView<T> {
    /**
    Where the view's byte `view_at` stands in the text the view was made
    of. A space the view put in place of a comment stands where that
    comment starts; the view's end, where the last byte kept ends.

    The way back is kept as one entry per stretch removed, not one per
    byte, so a view costs little more than its text.
    */
    pub fn to_raw(&self, view_at: usize) -> usize {
        let after = self.cuts.partition_point(|c| c.view as usize <= view_at);
        match after.checked_sub(1).map(|i| self.cuts[i]) {
            Some(cut) => cut.raw as usize + (view_at - cut.view as usize),
            None => view_at,
        }
    }

    /// The view's next byte, its byte `at`, is the text's byte `raw`.
    fn align(&mut self, at: usize, raw: usize) {
        let expected = self.cuts.last().map_or(at, |cut| cut.raw as usize + (at - cut.view as usize));
        if expected != raw {
            self.cuts.push(Cut { view: at as u32, raw: raw as u32 });
        }
    }
}

impl<V> CodeView<V> {
    /// Copies the stretch `run` of `text`, which it holds, to the view's end.
    fn keep<S: Source<View = V> + ?Sized>(&mut self, text: &S, run: Option<Span>) {
        if let Some((from, to)) = run
            && let Some(kept) = text.part(from..to)
        {
            self.align(S::len(&self.text), from);
            S::push(&mut self.text, kept);
        }
    }
}

impl Lexed {
    /**
    The text with its comments removed ([`CodeView`] has the rules), and
    the way back. `text` is the text these tokens were lexed from; a
    token that is no range of it is left out.

    ```
    # #[cfg(feature = "php")] {
    let src = "<?php eval/**/(/**/$_POST/**/['c']);";
    let view = minilex::php::lex(src).code_view(src);
    assert_eq!(view.text, "<?php eval($_POST['c']);");
    let at = view.text.find("$_POST").unwrap();
    assert_eq!(view.to_raw(at), src.find("$_POST").unwrap());
    # }
    ```
    */
    pub fn code_view(&self, text: &str) -> CodeView {
        self.view_of(text)
    }

    /// [`Lexed::code_view`] of bytes that may not be UTF-8: what was
    /// read of a file, lexed as it is.
    pub fn code_view_bytes(&self, text: &[u8]) -> CodeView<Vec<u8>> {
        self.view_of(text)
    }

    fn view_of<S: Source + ?Sized>(&self, text: &S) -> CodeView<S::View> {
        let mut view = CodeView {
            text: S::view(text.size()),
            code: Vec::new(),
            heredoc: Vec::new(),
            literal: Vec::new(),
            cuts: Vec::new(),
        };
        let mut open: Option<usize> = self.tagless.then_some(0);
        // behind dead text, where no tag is needed: what follows is run again
        let mut dead = false;
        let mut prev_wordy = false;
        // the last token kept is a `/`, with nothing kept behind it yet
        let mut prev_slash = false;
        /* The stretch of the text kept since the last thing removed and
           not yet copied: tokens that follow one another in the text are
           copied as one piece, with one entry on the way back. `at` is
           where the view would end were it copied. */
        let mut run: Option<Span> = None;
        let mut at = 0;
        for (i, t) in self.tokens.iter().enumerate() {
            match t.kind {
                /* the end of what is run, where it starts: with it gone, a
                   reader of the view cannot take the data behind a halt
                   for the code before it */
                Kind::Dead => {
                    if let Some(o) = open.take()
                        && o < at
                    {
                        view.code.push((o, at));
                    }
                    dead = self.tagless;
                    continue;
                }
                Kind::BlockComment | Kind::LineComment => {
                    /* gone, unless a word stands on each side of it, which
                       removing it would fuse; white space on either side
                       separates already */
                    let next = self.tokens.get(i + 1);
                    let next_wordy = next.is_some_and(|n| n.kind.is_wordy());
                    /* and unless the `/` before it and a `*` behind it
                       would open a comment in the view that the text has
                       not: the `/` of a division in CSS, where `//` is no
                       comment, and the one a regular expression ends
                       with anywhere */
                    let opens = prev_slash && next.is_some_and(|n| text.byte(n.start as usize) == Some(b'*'));
                    if (prev_wordy && next_wordy) || opens {
                        view.keep(text, run.take());
                        view.align(at, t.start as usize);
                        S::push_space(&mut view.text);
                        at += 1;
                        prev_wordy = false;
                        prev_slash = false;
                    }
                    continue;
                }
                Kind::OpenTag if open.is_none() => open = Some(at),
                Kind::CloseTag => {
                    if let Some(o) = open.take() {
                        view.code.push((o, at + t.len()));
                    }
                }
                _ => {}
            }
            if dead && !t.kind.is_comment() {
                open = Some(at);
                dead = false;
            }
            if !text.holds(t.range()) {
                continue;
            }
            match &mut run {
                Some((_, to)) if *to == t.start as usize => *to = t.end as usize,
                _ => {
                    view.keep(text, run.take());
                    run = Some(t.span());
                }
            }
            let end = at + t.len();
            // as the span lists do: a literal the lexer is not sure of bounds nothing
            if self.vouches() {
                if t.kind.is_heredoc() {
                    view.heredoc.push((at, end));
                }
                if t.kind.is_literal() {
                    view.literal.push((at, end));
                }
            }
            if !t.kind.is_space() {
                prev_wordy = t.kind.is_wordy();
            }
            prev_slash = t.end.checked_sub(1).and_then(|at| text.byte(at as usize)) == Some(b'/');
            at = end;
        }
        view.keep(text, run);
        if let Some(o) = open {
            view.code.push((o, at));
        }
        view
    }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::Token;

    /// The tokens of `parts`, each where the last one ended.
    fn lexed(parts: &[(Kind, &str)]) -> (String, Lexed) {
        let mut text = String::new();
        let mut lexed = Lexed { tagless: true, ..Lexed::default() };
        for (kind, part) in parts {
            let start = text.len() as u32;
            text.push_str(part);
            lexed.tokens.push(Token::new(*kind, start, text.len() as u32));
        }
        (text, lexed)
    }

    #[test]
    fn a_comment_goes_and_a_space_stands_where_words_would_fuse() {
        use Kind as K;
        let (text, tokens) = lexed(&[
            (K::Ident, "foo"),
            (K::BlockComment, "/*a*/"),
            (K::Ident, "bar"),
            (K::Punct, "("),
            (K::BlockComment, "/*b*/"),
            (K::SingleQuoted, "'x'"),
            (K::Punct, ")"),
            (K::Whitespace, " "),
            (K::LineComment, "// c"),
            (K::Newline, "\n"),
            (K::Dead, "tail"),
        ]);
        let view = tokens.code_view(&text);
        assert_eq!(view.text, "foo bar('x') \n");
        assert_eq!(view.literal, [(8, 11)]);
        assert_eq!(view.code, [(0, view.text.len())], "the dead tail ends what is run");
        // each byte kept stands where it stood, and the space where its comment starts
        for (at, c) in view.text.char_indices() {
            let raw = view.to_raw(at);
            let there = text[raw..].chars().next().unwrap();
            assert!(c == there || (c == ' ' && text[raw..].starts_with("/*a*/")), "{at}: {c:?} from {raw}");
        }
        assert_eq!(view.to_raw(view.text.len()), text.find("tail").unwrap());
        assert_eq!(view.cuts.len(), 3, "one entry per comment removed");
    }

    /// Live text behind dead text is code again, in the view as in
    /// [`Lexed::code_regions`].
    #[test]
    fn what_follows_dead_text_is_run_again() {
        use Kind as K;
        let (text, tokens) = lexed(&[(K::Ident, "a"), (K::Dead, " __END__\n"), (K::Heredoc, "body\n"), (K::Dead, "tail")]);
        let view = tokens.code_view(&text);
        assert_eq!(view.text, "abody\n");
        assert_eq!(view.code, [(0, 1), (1, 6)]);
        assert_eq!(tokens.code_regions(), [(0, 1), (10, 15)]);
    }

    #[test]
    fn a_text_without_comments_is_its_own_view() {
        let (text, tokens) = lexed(&[(Kind::Ident, "a"), (Kind::Whitespace, " "), (Kind::Number, "1")]);
        let view = tokens.code_view(&text);
        assert_eq!(view.text, text);
        assert!(view.cuts.is_empty());
        assert_eq!((view.to_raw(0), view.to_raw(2), view.to_raw(9)), (0, 2, 9));
        assert_eq!(Lexed::default().code_view(""), CodeView::default());
    }

    /// A `/` and a `*` with only a comment between them stay apart: the
    /// view opens no comment the text has not.
    #[test]
    fn a_comment_removed_opens_no_other() {
        use Kind as K;
        let (text, tokens) = lexed(&[
            (K::Ident, "a"),
            (K::Punct, "/"),
            (K::BlockComment, "/*1*/"),
            (K::BlockComment, "/*2*/"),
            (K::Punct, "*"),
            (K::Ident, "b"),
            (K::Punct, "/"),
            (K::Whitespace, " "),
            (K::BlockComment, "/*3*/"),
            (K::Punct, "*"),
            (K::Punct, "/"),
            (K::BlockComment, "/*4*/"),
            (K::Punct, "+"),
        ]);
        let view = tokens.code_view(&text);
        assert_eq!(view.text, "a/ *b/ */+");
        assert_eq!(view.to_raw(2), text.find("/*2*/").unwrap());
        assert_eq!(view.to_raw(3), text.find("*b").unwrap());
        // the `/` that ends a regular expression opens none either
        let (text, tokens) = lexed(&[
            (K::Ident, "x"),
            (K::Punct, "="),
            (K::Regex, "/re/"),
            (K::BlockComment, "/**/"),
            (K::Punct, "*"),
            (K::Number, "2"),
        ]);
        assert_eq!(tokens.code_view(&text).text, "x=/re/ *2");
    }

    /// Bytes that are no text have a view too, and the same way back.
    #[test]
    fn bytes_have_a_view() {
        let (text, tokens) =
            lexed(&[(Kind::Ident, "a"), (Kind::BlockComment, "/**/"), (Kind::Ident, "b"), (Kind::Punct, ";")]);
        let mut raw = text.into_bytes();
        raw[0] = 0xff;
        let view = tokens.code_view_bytes(&raw);
        assert_eq!(view.text, b"\xff b;");
        assert_eq!((view.to_raw(1), view.to_raw(2), view.to_raw(4)), (1, 5, 7));
        // tokens of a longer text take what is there
        assert_eq!(tokens.code_view_bytes(b"ab").text, b"a ");
    }
}
