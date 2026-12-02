// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
JavaScript, as an engine reads it: [`lex`] gives every byte of a file to
exactly one token.

- **Comments.** `/* */`, `//` to the end of the line, and `#!` on the
  first line. A line ends at `\n`, `\r`, and at the line and paragraph
  separators (U+2028, U+2029), which no editor shows: code after one of
  them on a `//` line runs.
- **Two readings.** In a script `<!--` and a `-->` that starts a line
  are comments too; in a module they are operators.
  [`Lexed::split`](crate::Lexed::split) says a text has one, and
  [`lex_as`] with [`Goal::Module`] gives the other reading.
- **Strings.** `'...'` and `"..."` end with their line at the latest, as
  the language has it. A template literal is a
  [`Kind::Template`](crate::Kind::Template) token for each stretch of its
  text, with the code of every `${...}` lexed between them as the code it
  is, nested templates included.
- **Regular expressions.** A `/` opens one where an expression may
  start and divides after a value; see below for how far a lexer can
  tell. A `/` inside a class (`[...]`) closes nothing.
- **Names.** With the `e` escapes a name may be spelled with
  (`eval` is `eval`) and the `#` of a private one. White space is
  the language's own list, so the no-break space in `eval\u{a0}(x)` is
  not part of the name.
- **Recovery.** A text an engine would refuse is still lexed. A string
  cut by its line's end, a template or a comment that never closes: each
  sets [`Lexed::unterminated`](crate::Lexed::unterminated).

The whole text is code: [`Lexed::tagless`](crate::Lexed::tagless) is
set, and there is no markup. A script inside an HTML page is the page's
to cut out first.

## What a lexer cannot know

Whether a `/` divides is a question for a parser. This lexer answers it
from the token before: after a name, a number, a string, `]` or the `)`
of a call it divides; after an operator, an opening bracket or a word
like `return` it opens a regular expression. Two cases need more, and
get it: a `)` that closes the head of an `if`, `while`, `for` or `with`
is followed by a statement, and a `}` by one too when its `{` opened a
block and not an object.

What is left is a guess in rare places (a `{` after a label's `:`), and
the guess is made the safe way round. A division read as a regular
expression is one token of the wrong kind that ends on its line, kept in
the [`CodeView`](crate::CodeView) byte for byte. The other mistake would
let a quote or a comment's opener inside the expression start a string
or a comment that hides what follows.

JSX and TypeScript's type syntax are not known here: such a file is
lexed as the JavaScript it nearly is.
*/

mod lexer;

pub use lexer::{Goal, lex, lex_as};
