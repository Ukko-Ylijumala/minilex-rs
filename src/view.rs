// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The code view: a text with its comments taken out, and the way back to
where each byte of it stands in the text. See [`CodeView`].
*/

use crate::token::{Kind, Lexed, Span};

/**
The comment-free text of a [`Lexed`], from [`Lexed::code_view`].

A comment wedged between every two tokens defeats every pattern that
asks for one thing near another: `eval/**/(/**/$_POST` holds no
`eval(`. Asking whether a match starts inside a comment does not help,
since that match is never found. Reading the view as well as the text
does, and [`CodeView::to_raw`] places a hit in the view in the file.

A removed comment leaves one space only where its neighbours would
otherwise merge into a token that was never written (`foo/**/bar`);
between punctuation it is simply gone, so `$_POST/**/[` reads `$_POST[`.
Text that is never run ([`Kind::Dead`]) goes the way of a comment.
Everything else is kept byte for byte, markup and strings with their
`//` and `#` included.
*/
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeView {
    pub text: String,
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

impl CodeView {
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

    /// The text's offset the view would give its next byte, as the cuts
    /// so far have it.
    fn expected(&self) -> usize {
        let at = self.text.len();
        self.cuts.last().map_or(at, |cut| cut.raw as usize + (at - cut.view as usize))
    }

    /// The view's next byte is the text's byte `raw`.
    fn align(&mut self, raw: usize) {
        if self.expected() != raw {
            self.cuts.push(Cut { view: self.text.len() as u32, raw: raw as u32 });
        }
    }
}

impl Lexed {
    /**
    The text with its comments removed ([`CodeView`] has the rules), and
    the way back. `text` is the text these tokens were lexed
    from; a token that is no range of it is left out.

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
        let mut view = CodeView { text: String::with_capacity(text.len()), ..CodeView::default() };
        let mut open: Option<usize> = self.tagless.then_some(0);
        let mut prev_wordy = false;
        for (i, t) in self.tokens.iter().enumerate() {
            match t.kind {
                /* the end of what is run, where it starts: with it gone, a
                   reader of the view cannot take the data behind a halt
                   for the code before it */
                Kind::Dead => {
                    if let Some(o) = open.take() {
                        view.code.push((o, view.text.len()));
                    }
                    continue;
                }
                Kind::BlockComment | Kind::LineComment => {
                    /* gone, unless a word stands on each side of it, which
                       removing it would fuse; white space on either side
                       separates already */
                    let next_wordy = self.tokens.get(i + 1).is_some_and(|n| n.kind.is_wordy());
                    if prev_wordy && next_wordy {
                        view.align(t.start as usize);
                        view.text.push(' ');
                        prev_wordy = false;
                    }
                    continue;
                }
                Kind::OpenTag if open.is_none() => open = Some(view.text.len()),
                Kind::CloseTag => {
                    if let Some(o) = open.take() {
                        view.code.push((o, view.text.len() + t.len()));
                    }
                }
                _ => {}
            }
            let Some(kept) = text.get(t.range()) else { continue };
            let at = view.text.len();
            view.align(t.start as usize);
            view.text.push_str(kept);
            // as the span lists do: a literal the lexer is not sure of bounds nothing
            if !self.unterminated {
                if t.kind.is_heredoc() {
                    view.heredoc.push((at, view.text.len()));
                }
                if t.kind.is_literal() {
                    view.literal.push((at, view.text.len()));
                }
            }
            if !t.kind.is_space() {
                prev_wordy = t.kind.is_wordy();
            }
        }
        if let Some(o) = open {
            view.code.push((o, view.text.len()));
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

    #[test]
    fn a_text_without_comments_is_its_own_view() {
        let (text, tokens) = lexed(&[(Kind::Ident, "a"), (Kind::Whitespace, " "), (Kind::Number, "1")]);
        let view = tokens.code_view(&text);
        assert_eq!(view.text, text);
        assert!(view.cuts.is_empty());
        assert_eq!((view.to_raw(0), view.to_raw(2), view.to_raw(9)), (0, 2, 9));
        assert_eq!(Lexed::default().code_view(""), CodeView::default());
    }
}
