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
  cut by its line's end, a template or a comment that never closes, a
  `/` where a regular expression starts with none to close it on its
  line: each sets [`Lexed::unterminated`](crate::Lexed::unterminated).

The whole text is code: [`Lexed::tagless`](crate::Lexed::tagless) is
set, and there is no markup. A script inside an HTML page is the page's
to cut out first.

## What a lexer cannot know

Whether a `/` divides is a question for a parser. This lexer answers it
from the token before: after a name, a number, a string, `]` or the `)`
of a call it divides; after an operator, an opening bracket or a word
like `return` it opens a regular expression. Where that needs more, the
lexer keeps it: a `)` that closes the head of an `if`, `while`, `for` or
`with` is followed by a statement; a `}` ends a value when its `{`
opened an object, or the body of a function or a class that stands in
an expression, and a statement when it opened a block or a
declaration; a `:` is a conditional's or a property's, with a value
behind it, or a label's; `of` is a word in the head of a `for` and a
name anywhere else. Behind a line break a statement that cannot go on
has ended, as the engine ends it: after `break`, `continue` and their
label, `debugger`, a `return` or `yield`, a name that `var`, `let` or
`const` binds without a value, and the string that names the module of
an `import` or `export`; and a `++` or `--` there stands before its
value.

Neither mistake is a safe one. A regular expression read as a division
lets a quote or a comment's opener inside it start a string or a
comment over the code that follows, and a division read as a regular
expression runs to the next `/` on its line and does the same from
there. So where the lexer cannot tell, it says so:
[`Lexed::split`](crate::Lexed::split) is set at a `/` behind `yield` or
`await`, which are words in a generator or an async function and names
outside one. The word's reading is the one made.

The lexer reads bytes and takes them for UTF-8, as an engine does with
a module and with a script that says nothing else. A classic script is
decoded by its byte order mark first: one that starts with the mark of
UTF-16 is lexed as the bytes it is, and
[`Lexed::transcoded`](crate::Lexed::transcoded) says that the browser
reads another text: decode it, and lex that.

A script without a mark is decoded by the `charset` of its `<script>`
or its header, else by its page's encoding, and none of that is in the
bytes. Under an encoding other than UTF-8 the browser's text can part
from the lexer's in two ways, and the caller who knows the encoding has
to decode first:

- In GBK, Big5 and Shift_JIS the second byte of a character may be a
  backslash: `'\x81\'` is a closed string of one character there, and
  an escaped quote here.
- The bytes of U+2028 and U+2029 end a line here. In a single-byte
  encoding they are three characters, and a `//` comment goes on past
  them.

JSX and TypeScript's type syntax are not known here: such a file is
lexed as the JavaScript it nearly is, and the `/` of a closing tag is
then a regular expression that may not close.
*/

mod lexer;

pub use lexer::{Goal, lex, lex_as};
