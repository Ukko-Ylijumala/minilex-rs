// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
CSS, as a browser reads it: [`lex`] gives every byte of a style sheet to
exactly one token, by the tokenizer of CSS Syntax Level 3.

- **Comments.** `/* */` and nothing else. `//` is two delimiters and
  what follows it on the line is read; `<!--` and `-->` are tokens of
  their own ([`Kind::Punct`](crate::Kind::Punct)) and hide nothing
  either.
- **Strings.** `'...'` and `"..."`. A line break ends one unclosed, and
  the style sheet goes on behind it; a backslash before the line break
  continues the string over it.
- **Addresses.** `url(` with an unquoted address is one
  [`Kind::Url`](crate::Kind::Url) token to its `)`: no comment opens in
  it and no string, whatever its bytes look like. With a quoted address
  it is a function like any other, a name and a `(` and a string.
- **Names.** A name is [`Kind::Ident`](crate::Kind::Ident) with the `@`
  of an at-rule or the `#` of an id or a colour in front of it, and
  with its escapes: `@\69mport`, `e\78pression` and `\75 rl(` are one
  name each, and [`unescape`] or [`value`] says what they spell.
- **Numbers.** With their sign, and with the unit or the `%` that makes
  them a dimension or a percentage: `-1.5em` is one
  [`Kind::Number`](crate::Kind::Number).
- **Everything else** is a delimiter of one byte, `{`, `:` and `;`
  included.
- **Recovery.** Nothing is refused. A string cut by its line's end, and
  a string, a comment or an address the text ends in, each set
  [`Lexed::unterminated`](crate::Lexed::unterminated).

The whole text is code: [`Lexed::tagless`](crate::Lexed::tagless) is
set. A style sheet inside an HTML page is the page's to cut out first.

## What is read differently from the syntax

Offsets are the file's, so nothing is preprocessed: `\r`, `\r\n` and the
form feed are line breaks where they stand, and a NUL is part of a name,
as the replacement character it would have become is. Bytes past ASCII
are a name's, all of them: the syntax leaves a few characters out
(the no-break space among them), and telling them apart takes text that
is known to be UTF-8.

A byte order mark at the start is a token of white space. The lexer
reads bytes, and every delimiter is ASCII, so an encoding in which a
byte of ASCII is always the character it looks like (UTF-8, the
single-byte ones, EUC-JP) lexes the same as the text the browser
decodes.

Others do not, and [`Lexed::transcoded`](crate::Lexed::transcoded) says
so where the sheet itself does: decode it, and lex that.

- UTF-16: a sheet that starts with its byte order mark, or without one
  with a character of which one byte is a NUL.
- GBK, GB18030, Big5, Shift_JIS and ISO-2022-JP, named by an
  `@charset "...";` at the very start of the sheet. The second byte of
  a character there may be a backslash, a brace or a backtick, so
  `"\x81\"` is a closed string of one character to the browser and an
  escaped quote here.

An encoding that only a header or the page that links the sheet names
is not in the bytes, and is the caller's to know.

## Where two engines differ

An unquoted address with white space inside it is refused by every
engine, but they do not all end it at the same `)`: with a backslash
right behind that white space (`url(a \) b)`), the syntax and Blink
read the backslash as an escape and go on to the second `)`, and
Servo's parser, which Firefox uses, ends the address at the first. The
lexer reads as the syntax does and sets
[`Lexed::split`](crate::Lexed::split): what stands between the two is
part of the address to one engine and style sheet to the other.

A comment taken out of the [`CodeView`](crate::CodeView) leaves a space
where two names would merge (`a/**/b`), as in every language here, and
nothing elsewhere: `a/**/(` reads `a(`, which is a function where the
style sheet had a name and a block. The view is for finding what a
comment was put in the middle of; it is not the style sheet the browser
read.
*/

mod lexer;
mod value;

pub use lexer::lex;
pub use value::{unescape, value};
