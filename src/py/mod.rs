// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
Python, as CPython's tokenizer reads it: [`lex`] gives every byte of a
source file to exactly one token.

- **Comments.** `#` to the end of the line, which is `\n` or `\r` and
  nothing else. There is no block comment: a string that stands alone
  is a string.
- **Strings.** One quote or three, with the prefixes Python reads
  (`r`, `b`, `u`, `f`, `t` and their pairs) inside the token. A string
  of one quote ends with its line at the latest; one of three runs to
  its three quotes. A backslash takes the byte after it in a raw string
  as well, so `r'\'` is not closed.
- **f-strings.** The code of a replacement field is code, as Python 3.12
  made it: strings with the f-string's own quote, comments, line breaks
  and further f-strings may all stand in it. The rest of the f-string is
  [`Kind::Template`](crate::Kind::Template) pieces, each from the
  prefix, a field's `}` or the `:` of a format specification to the next
  field's `{` or the closing quote. A format specification is text with
  fields of its own. Template strings (`t'...'`, Python 3.14) are read
  the same way.
- **Numbers.** By their grammar, `_` between digits included, so that
  `1if x else 2` is a number and a keyword as Python has it.
- **Lines.** Indentation is white space here, and a logical line is the
  reader's to put together: a `\` before a line break is a
  [`Kind::Punct`](crate::Kind::Punct) of its own.
- **Recovery.** A file Python would refuse is still lexed. A string cut
  by its line's end, a string or a replacement field the text ends in:
  each sets [`Lexed::unterminated`](crate::Lexed::unterminated). `$`,
  `?` and a `\` that joins no line are
  [`Kind::Unknown`](crate::Kind::Unknown).

The whole text is code: [`Lexed::tagless`](crate::Lexed::tagless) is
set.

## One reading, but for one place

An f-string older Pythons read differently is one they refuse: before
3.12 its own quote ended it wherever it stood, and what was left failed
to compile. What 3.11 runs, 3.12 reads the same way, so the newer
reading is the one made here.

The exception is `{{` in a format specification behind a nested field
that has closed (`f"{x:{w}{{y}}}"`). Python up to 3.12.3 opens another
field there, and `y` is code; 3.12.9 and 3.13 read an escaped brace,
and `y` is text. The lexer reads the field and sets
[`Lexed::split`](crate::Lexed::split). Neither reading shows all that
either interpreter runs: a quote inside that field opens a string to
the one and closes the f-string to the other, with code behind it. So
[`Lexed::unterminated`](crate::Lexed::unterminated) is set there as
well, and no literal of such a text is vouched for.

Python 2 source is lexed as the Python 3 it nearly is: `ur'...'` is a
name and a string, `10L` a number and a name, and the backticks of a
`repr` and `<>` are operators. Where its strings and comments are does
not change, but for one thing: behind a declared codec other than UTF-8
and Latin-1, Python 2 ends no line at a `\r` alone, and what follows
one on a comment's line is still comment there. A file with both sets
[`Lexed::split`](crate::Lexed::split); the reading made is Python 3's.

## What a lexer cannot know

- **A NUL.** No CPython reads one as text: 3.11 and later refuse the
  file, and for a script the older ones end the line at it and drop
  what is left of that line with its line break, so that
  `s = '\0'` and a next line of `#'; run()` are one line that runs. A
  text with a NUL anywhere sets
  [`Lexed::transcoded`](crate::Lexed::transcoded), and no literal of it
  is vouched for.
- **The encoding.** Python decodes a file before it reads it, by the
  declaration [`coding`] finds. With a codec that keeps ASCII in place
  the tokens are where they are here; with one that does not, the bytes
  are not the program: in Shift_JIS, GBK and Big5 a character's second
  byte may be the backslash before a quote, and UTF-7 and the escape
  codecs spell a line break inside a comment. [`keeps_ascii`] says
  which a codec is, by Python's own names for it, and a file that
  declares one that does not, or one that is not known, sets
  [`Lexed::transcoded`](crate::Lexed::transcoded). Decoding is the
  caller's: the lexer reads what it is given.
- **What a name is.** Python normalises names (NFKC): a name written in
  full-width letters is the ASCII name it looks like to the
  interpreter, and a different run of bytes here. Every byte past ASCII
  is part of a name, as it is to CPython's tokenizer, which leaves the
  refusing to the parser.
*/

mod coding;
mod lexer;

pub use coding::{coding, keeps_ascii};
pub use lexer::lex;
