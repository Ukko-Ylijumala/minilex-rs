// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
Perl, as perl's own lexer reads it: [`lex`] gives every byte of a source
file to exactly one token.

Perl is lexed by what came before. A `/` divides or opens a pattern, a
`{` opens a block or a hash, a `<` compares or reads a handle, and
`=head1` is documentation only where a statement could start: each is
answered by whether a value has just ended, and by what the brackets
that are open were opened as. The lexer here is perl's (`toke.c` of perl
5.38) followed through those questions state for state, so that a
comment is where perl has one and a string ends where perl ends it.

- **Comments.** `#` to the end of its line, where a token could start:
  not in `$#array`, not as the delimiter of a quoting word it is glued
  to (`q#...#`), not inside a pattern. The `#!` line is one. A line
  ends at its line feed; behind the name of a heredoc perl takes a
  carriage return for a line's end as well, and so does the lexer
  there.
- **Documentation.** POD is one
  [`Kind::BlockComment`](crate::Kind::BlockComment): from a line that
  starts with `=` and a letter, where a statement could start, through
  the line that starts with `=cut`. The end of the text ends it as
  well, and that is no error to perl either.
- **Strings.** `'...'`, `"..."`, and the quoting words with whatever
  delimiter they are given, brackets nesting: `q` and `qw` are
  [`Kind::SingleQuoted`](crate::Kind::SingleQuoted), `qq` is
  [`Kind::DoubleQuoted`](crate::Kind::DoubleQuoted), `qx` and backticks
  are [`Kind::Backtick`](crate::Kind::Backtick). White space and
  comments may stand between the word and its delimiter, and a string
  runs over as many lines as it likes. Before `=>`, behind `->` and
  alone in a subscript (`$h{q}`) a quoting word quotes nothing.
- **Patterns.** `m`, `qr`, `s`, `tr`, `y`, and a bare `/.../` where a
  term may start: one [`Kind::Regex`](crate::Kind::Regex) with both of
  its parts and its flags. No `#` and no quote opens anything in it.
- **Code in a substitution.** With the `e` flag the replacement of a
  substitution is code, and is lexed as code: `s{a}{ f($1) # why }e` is
  the piece `s{a}{`, the tokens of the code, a comment among them, and
  the piece `}e`, both pieces [`Kind::Regex`](crate::Kind::Regex). Such
  code may hold substitutions of its own.
- **Heredocs.** Two tokens of one kind: what names it (`<<EOF`,
  `<<"EOF"`, `<<~EOF`) and its body, from the start of the next line
  through the line that ends it. The rest of the naming line is code
  between the two, and several heredocs named on one line have their
  bodies one after another.
  [`Kind::Heredoc`](crate::Kind::Heredoc) interpolates,
  [`Kind::Nowdoc`](crate::Kind::Nowdoc) (`<<'EOF'`) does not, and
  ``<<`EOF` `` is a command, [`Kind::Backtick`](crate::Kind::Backtick).
  Behind a value `<<` shifts.
- **Formats.** The picture lines of a `format NAME =`, through the
  line that is a lone `.`, are [`Kind::Heredoc`](crate::Kind::Heredoc)
  tokens. The line behind a picture line with a field in it (`@<<<`,
  `^*`) holds that line's arguments, which perl runs at every `write`:
  they are lexed as the code they are, between two picture tokens.
- **The end of the program.** What follows `__END__` or `__DATA__` is
  [`Kind::Dead`](crate::Kind::Dead), and so is everything from a
  control-D or a control-Z that stands where code could.
- **Variables.** [`Kind::Variable`](crate::Kind::Variable) is a sigil
  and its name: `$x`, `@x`, `%x`, `&x`, `*x`, `$#x`, `$Foo::x`,
  `${name}`, `${^NAME}`, and the punctuation variables (`$_`, `$&`,
  `$'`, `$$`). A sigil that dereferences (`@$x`, `%{ ... }`,
  `$#{ ... }`) is a [`Kind::Punct`](crate::Kind::Punct) before what it
  is applied to. Behind a value `%`, `&` and `*` are operators. Where
  white space or comments part a sigil from its name (`$ q`, which is
  `$q`), the sigil and the name are a
  [`Kind::Variable`](crate::Kind::Variable) each.
- **Names.** With their packages (`Foo::Bar`, `SUPER::new`). A name
  before `=>`, a method's name behind `->` and a word alone in a
  subscript are names whatever they spell. A file test (`-e`) is one
  [`Kind::Punct`](crate::Kind::Punct); the operators that are words
  (`eq`, `x`, `and`) are names, and [`words`] says which.
- **Handles.** `<FH>`, `<$fh>`, `<>` and `<<>>` read a line and are one
  [`Kind::Punct`](crate::Kind::Punct) each; anything else between the
  angles is a pattern of file names (`<*.c>`), a string that
  interpolates.
- **Subs.** A prototype is its characters, a
  [`Kind::Punct`](crate::Kind::Punct) each, so that `($$)` holds no
  variable; a signature is code, defaults included, where the file
  turns signatures on (see below); an attribute's parameter
  (`:Foo(...)`) is one string.
- **Recovery.** A file perl would refuse is still lexed. A string, a
  pattern, a heredoc or a format the text ends in: each sets
  [`Lexed::unterminated`](crate::Lexed::unterminated). A byte no token
  starts with, which is a control character that is no white space, is
  [`Kind::Unknown`](crate::Kind::Unknown).

The whole text is code: [`Lexed::tagless`](crate::Lexed::tagless) is
set.

## What stays inside a token

A string, a pattern and a heredoc's body are one token each, and what
they interpolate is not followed: the code of `"@{[ f() ]}"` and of
`(?{ ... })` in a pattern is inside its token. The one place code is
read out of a quoting construct is the replacement of `s///e`, which is
nothing but code.

It stays in the token there too where the code is deeper than eight
substitutions inside each other, which sets
[`Lexed::split`](crate::Lexed::split), and where the replacement is
empty.

Where a delimiter stands escaped in the replacement (`s/a/"\/"/e`),
perl takes the backslash out before it reads the code, and the bytes
of the file are then not quite the program. The code is lexed all the
same: such a backslash between two tokens is a
[`Kind::Punct`](crate::Kind::Punct) of its own that changes nothing
behind it, one inside a string or a comment stays in that token, and
[`Lexed::split`](crate::Lexed::split) is set, for the two texts can
differ in where a token ends.

A heredoc named in the code a literal interpolates (`"@{[ <<A ]}"`)
takes its body from the lines of that literal, or, when the literal has
no line left behind the name, from the lines behind the literal's
last. Those lines are then no code to perl, and the lexer, which does
not read what a literal interpolates, reads them as code: where a
literal holds a `<<` and a name behind a `@{` or a `${` on its last
line, [`Lexed::unterminated`](crate::Lexed::unterminated) is set, and
what the tokens behind that literal say is a guess.

A heredoc named in the code of a substitution is followed as perl
follows it: its body is the next lines of that code, and when the code
has no line left behind the name, the lines behind the one the
substitution ends on, after the bodies that line already has. The one
shape not followed is code that has lines of its own left while the
line the substitution stands in has bodies waiting;
[`Lexed::unterminated`](crate::Lexed::unterminated) is set there.

## Where a text has two readings

The reading is perl 5.38's, with the features on that the file itself
turns on. Where the text reads differently to another perl, or to this
one with a feature the lexer cannot see turned on, one reading is made
and [`Lexed::split`](crate::Lexed::split) is set:

- **`'` between two names.** The package separator of perl 4, so that
  `isn't` is one name and `$main'x` one variable. From 5.42 on a file
  can turn that off (`use v5.42`), and then `isn` is a name and `'t`
  opens a string. The lexer reads the one name, which hides nothing.
- **The parentheses behind a sub's name.** With signatures on they are
  code; without, perl reads them as one string to the closing
  parenthesis, whatever stands in it, so that the `#` of `sub f (#)`
  opens no comment. Signatures are on behind `use feature
  'signatures'`, `use v5.36` or later, `use experimental
  'signatures'`, to the end of the block the pragma stands in, and
  always for a `method`. Anywhere else parentheses that hold more than
  a prototype are one [`Kind::SingleQuoted`](crate::Kind::SingleQuoted),
  and the flag says that a perl with signatures on by other means (a
  module that imports them, the command line) reads code there. A
  module asked for them with `-signatures` (`use Mojo::Base
  -signatures`) is taken at its word and the signature read as code,
  with the flag set all the same: what a module of that name does is
  not in the text.

- **What follows a name the text does not explain.** See "What a name
  is" below: a `/` or a `<` right behind a name that is neither a
  keyword nor a sub the file declares, or right behind the block of
  such a name (`lives_ok { ... } /x/`), is read as perl reads it for a
  name it has not seen, and the flag says that a perl to which the
  name is a sub reads it the other way.

A pragma is believed where its list is plain words (`'say'`,
`qw(say state)`, `':5.10'`). A list that is computed may name a
feature and turn nothing on, so it turns nothing on for the lexer, and
a `no feature` with such a list turns every feature off.

The words a feature turns on (`say`, `state`, `try`, `class`, `field`,
`given`, `isa` and the rest) are keywords where the file turns the
feature on, by `use feature`, `use experimental` or the `use v5.N` that
has it in its bundle, and behind `CORE::`. Anywhere else they are names
like any other, as they are to perl, and what follows one is read as
it is behind any name the text does not explain: a `/` behind such a
`say` divides, and the flag is set.

## What a lexer cannot know

- **What a name is.** perl has compiled every `use` before it reads the
  next line, and knows which names are subroutines and what their
  prototypes take. A lexer knows the ones the file itself declares, in
  the package it declares them in, and those are followed: after
  `sub ok { }`, `ok /x/` holds a pattern, and after `sub pi() { }` or
  `use constant pi => 3`, `pi / 2` a division. A name from elsewhere is
  read the way perl reads a name it has not seen: as a string, with an
  operator behind it. A pattern behind such a name (`ok /^a/`, with
  `ok` imported) is therefore read as a division and its text as code.
  The one guess made against perl's reading is a heredoc behind such a
  name (`croak <<EOF`), which is no shift by a string. Either way a
  guess was made, and [`Lexed::split`](crate::Lexed::split) is set
  wherever a `/` or a `<` stands right behind such a name or behind
  the block that follows one: with the flag clear, no comment, string
  or dead text of the result rests on what an unknown name is. In the
  5,079 Perl files of a Linux installation that is 12 files. What a
  file does to its own names behind perl's back (a glob assigned in a
  `BEGIN`, a sub installed by a string) is not seen at all.
- **What a module does to the text.** A source filter rewrites the
  file before perl reads it, and a keyword plugin reads a stretch of it
  by rules of its own. Neither can be seen from the text.
- **UTF-16.** perl decodes a file that starts with a UTF-16 byte order
  mark, or with two ASCII characters of two bytes each, before it reads
  a line of it. The lexer reads bytes and does not: such a text is
  lexed as it stands and [`Lexed::transcoded`](crate::Lexed::transcoded)
  is set, for its tokens are not what perl runs.
- **The encoding.** Every byte past ASCII is part of a name, with
  `use utf8` or without, so a character that is no letter is one too.
  As a quote's delimiter such a character is taken whole (`q «...«`),
  glued to the quoting word too unless it is a letter or a digit
  (`q«...«` quotes, `qé` is a name). That is the reading of a perl
  under `use utf8`. Without it perl quotes with the character's first
  byte and ends the string at the next such byte; the lexer reads that
  where the file has no `use utf8` in force and the reading can run,
  which is where the closing byte stands alone and the text is
  therefore no UTF-8. A delimiter that is a character past ASCII sets
  [`Lexed::split`](crate::Lexed::split) in every case: beside the two
  readings above, a perl with `extra_paired_delimiters` on closes
  `«` with `»`.
*/

mod lexer;
pub mod words;

pub use lexer::lex;
