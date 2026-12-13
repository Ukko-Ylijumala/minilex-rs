// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
minilex: lossless lexers for source text that may have been written to
be misread.

A lexer here gives every byte of its input to exactly one [`Token`], in
order, and never fails: a string or a comment that does not close runs
to the end of the text, a byte nothing starts with is a token of its own,
and both are counted in the [`Lexed`] that comes back. A file that its
interpreter would refuse is still a file somebody may have written to be
refused by the reader.

The frame is one for every language:

- [`Kind`] is what a token is, [`Token`] where it is, [`Lexed`] the
  tokens of a text with its comments, strings and code as lists of
  spans.
- [`CodeView`] is the text with its comments removed and the way back to
  the original offsets: what a pattern must also be run over when a
  comment between two tokens would hide them from it.
- [`Lang`] is what a file is written in, by its name or by the
  interpreter its first line asks for.

Each language is a module behind a feature of its name, and none is on
by default:

- `php`: PHP inside its markup, with its two readings of the doubtful
  opening tags, heredocs, interpolation read as code, and the text after
  `__halt_compiler();`. With it, what PHP's string literals hold.
- `js`: JavaScript, with template literals lexed through their
  interpolations, regular expressions told from division as far as a
  lexer can, and the comments a script has and a module has not.
- `css`: CSS by the tokenizer of its syntax, with the unquoted address
  of a `url(...)` as the one token it is, and names read through their
  escapes.
- `py`: Python, with f-strings lexed through their replacement fields
  and format specifications, and the encoding a source file declares.
- `perl`: Perl by the states of perl's own lexer, which tell a pattern
  from a division and a block from a hash: POD, heredocs, formats and
  the text after `__END__`, quoting with any delimiter, and the code of
  a substitution that evaluates read as code.

Input is bytes: a `&str`, or what was read of a file that may not be
UTF-8. In UTF-8 text a token starts and ends between characters: every
delimiter is ASCII, but for the ones Perl lets a quoting word take from
anywhere, and a token ends between characters there as well.
*/

// with no language built in, nothing calls what the lexers share
#![cfg_attr(
    not(any(feature = "php", feature = "js", feature = "css", feature = "py", feature = "perl")),
    allow(dead_code)
)]

mod lang;
// each language uses some of what they share, and not every build has them all
#[cfg_attr(
    not(all(feature = "php", feature = "js", feature = "css", feature = "py", feature = "perl")),
    allow(dead_code)
)]
mod scan;
mod token;
mod view;

#[cfg(feature = "css")]
pub mod css;
#[cfg(feature = "js")]
pub mod js;
#[cfg(feature = "perl")]
pub mod perl;
#[cfg(feature = "php")]
pub mod php;
#[cfg(feature = "py")]
pub mod py;

pub use lang::Lang;
pub use token::{Kind, Lexed, Span, Token};
pub use view::CodeView;
