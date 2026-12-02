// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
PHP, as PHP reads it: [`lex`] gives every byte of a file to exactly one
token.

- **Markup and code.** Outside `<?php`, `<?=`, `<?` and `?>` the text is
  HTML ([`Kind::Markup`](crate::Kind::Markup)). `<script language="php">`
  opens the code too: PHP 5 took that spelling and 7.0 dropped it, and
  files written for it are still about. A text with no opener anywhere
  is code from its first byte ([`Lexed::tagless`](crate::Lexed::tagless)),
  which is how PHP reads the argument of `eval`.
- **Two readings.** The script element and the bare `<?` open nothing
  on some hosts. Where that changes what a file is,
  [`Lexed::split`](crate::Lexed::split) says so and [`lex_as`] with
  [`Tags::Real`] gives the other reading.
- **Comments.** `/* */`, and `//` or `#` to the end of the line (`\n` or
  `\r`) or to a `?>`. `#[` is an attribute, not a comment.
- **Strings.** Single and double quoted, backticks, heredoc and nowdoc,
  each one token. The `{$...}` and `${...}` of an interpolating string
  are code, quotes and comments and line ends included, so
  `"{$row["name"]}"` is one string; [`braced_code_end`] is that reading.
  The binary-string prefix (`b'...'`) is a token of white space in front
  of its literal.
- **The halt.** What follows `__halt_compiler();` is never read by PHP:
  one [`Kind::Dead`](crate::Kind::Dead) token to the end of the text. A
  phar is laid out that way, a stub and then the archive.
- **Recovery.** A text PHP would refuse is still lexed, because a file
  may be written to be refused by the reader and run by the server. A
  git conflict marker (`<<<<<<< HEAD`) is not a heredoc.

A name is [`Kind::Ident`](crate::Kind::Ident) whatever it names.

Beside the lexer:

- [`strings`]: what a string token holds, escapes read, and the pieces
  of one that interpolates.
- [`words`]: which names are keywords, constants or casts.
- [`serialize`]: the `serialize()` format, read or only checked.
- [`path`]: `dirname()` and a concatenated path, as PHP has them.
*/

mod lexer;
pub mod path;
pub mod serialize;
pub mod strings;
pub mod words;

pub use lexer::{Tags, braced_code_end, has_script_tag, lex, lex_as};
