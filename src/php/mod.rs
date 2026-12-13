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
- **More than one reading.** The script element and the bare `<?` each
  open nothing on some hosts. Where that hides code a host runs,
  [`Lexed::split`](crate::Lexed::split) says so and [`lex_as`] gives
  the reading of each host ([`Tags`]).
- **Comments.** `/* */`, and `//` or `#` to the end of the line (`\n` or
  `\r`) or to a `?>`. `#[` is an attribute, not a comment, as PHP 8
  has it; to PHP 7 it opens a comment, and where that changes what
  follows its line the text is `split` (no reading is given for it).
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
