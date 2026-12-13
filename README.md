# minilex

Lossless lexers for source text that may have been written to be
misread. A lexer here gives every byte of its input to exactly one
token, in order, and never fails: a string or a comment that does not
close runs to the end of the text, a byte nothing starts with is a token
of its own, and both are counted in what comes back. A file its
interpreter would refuse is still a file somebody may have written to be
refused by the reader and run by the server.

The frame is one for every language, and each language is a feature:

- **Tokens.** `Token` is a kind and a byte range (two `u32`), `Kind` is
  one set for all languages, and `Lexed` is the tokens of a text with
  what the lexer had to recover from (`unknown`, `unterminated`), whether
  the text has a second reading (`split`) and whether its bytes are the
  text that is run at all (`transcoded`: UTF-16, a codec that moves
  ASCII, a NUL in the way). From it: where the code is
  (`code_regions`), where the comments are (`comment_spans`), where the
  strings are (`literal_spans`, and `heredoc_spans` for the ones nobody
  opens by accident).
- **The code view.** `Lexed::code_view` (or `code_view_bytes`, for a
  file that is not UTF-8) is the text with its comments removed, and the
  way back to the original offsets. A comment between
  every two tokens (`eval/**/(/**/$_POST`) hides them from any pattern
  that asks for one thing near another; the view is what such a pattern
  is also run over, and `CodeView::to_raw` places a hit in the file.
  `Lexed::has_inline_comment` says whether a text needs one at all:
  whether any comment stands between two pieces of code, on one line or
  over several.
- **The language of a file.** `Lang::of` by its name, `Lang::of_shebang`
  by the interpreter its first line asks for, `Lang::lex` to read it
  with the lexer built in for it.
- **PHP** (feature `php`): `php::lex`. Markup and code, with the script
  element PHP 5 took; the reading of each host for a file whose opening
  tags are doubtful (`Lexed::split`, `php::Tags`); comments ended by a
  line break of either kind or by `?>`; every string one token, with `{$...}` and
  `${...}` read as the code they are; heredoc and nowdoc with PHP 7.3's
  indented closing; a git conflict marker that is no heredoc; and the
  text after `__halt_compiler();`, which never runs.
- **PHP strings** (`php::strings`): what a string token holds, as the
  bytes PHP would have. `value` for any spelling, or `None` for one
  that interpolates; every escape of a double-quoted string, a
  heredoc's body less its closing indentation, and the one escape a
  heredoc reads differently. `parts` splits a string that interpolates
  plain variables into its texts and names.
- **PHP's other formats**: `php::words` says which names are keywords,
  constants or casts; `php::serialize` reads the `serialize()` format
  into values, or only checks that bytes are one value and nothing else
  (`is_serialized`), without a panic, a deep recursion or a large
  allocation in reach of the input; `php::path` is `dirname()` and a
  concatenated path tidied.

- **JavaScript** (feature `js`): `js::lex`. Comments ended by every
  line break the language has, the two invisible separators (U+2028,
  U+2029) included; the HTML-like comments a script has and a module
  has not (`Lexed::split`, `js::Goal`); strings that end with their
  line; template literals lexed through their `${...}`, so the code
  there is code; regular expressions told from division by the token
  before, with the parentheses of an `if` and the braces of a block
  followed; names with their `\u` escapes, and the language's own white
  space.
- **CSS** (feature `css`): `css::lex`, the tokenizer of CSS Syntax
  Level 3 on bytes. `/* */` is the only comment, so what follows a `//`
  is read; a string ends with its line; an unquoted `url(...)` is one
  `Kind::Url` token in which no comment and no string opens; a name
  holds its escapes, and `css::unescape` or `css::value` says what
  `@\69mport` and `\75 rl(` spell. The one address two engines end at
  different places sets `Lexed::split`.
- **Python** (feature `py`): `py::lex`, following CPython's tokenizer.
  Strings of one quote and of three with every prefix; f-strings (and
  3.14's t-strings) lexed through their replacement fields as 3.12 reads
  them, nested quotes, format specifications and nested f-strings
  included, so the code there is code; numbers by their grammar
  (`1if x else 2`). `py::coding` is the encoding a file declares and
  `py::keeps_ascii` whether its bytes can be read through it; a file
  whose bytes are not its text (such a codec, a NUL) sets
  `Lexed::transcoded`.
- **Perl** (feature `perl`): `perl::lex`, following perl's own lexer
  (`toke.c` of 5.38) through what it expects next, which is what tells
  a pattern from a division, a block from a hash and a handle read from
  a comparison. POD as a comment; quoting words with any delimiter, and
  the places where `q`, `s` and `y` quote nothing; heredocs as a name
  and a body, with the code between them read; formats, their
  arguments as code; the text after `__END__`; the replacement of an
  `s///e` lexed as the code it is; the subs a file declares and their
  prototypes remembered, and the features it turns on (`use v5.36`,
  `use feature`), which say what `say` and `try` are and whether a
  sub's parentheses are a signature. Where the text has a second
  reading the lexer cannot rule out, `Lexed::split` is set.
  `perl::words` is perl's keywords, for telling `print` from a name.

Input is bytes: a `&str`, or what was read of a file that may not be
UTF-8. In UTF-8 text a token starts and ends between characters: every
delimiter is ASCII, but for the ones Perl lets a quoting word take from
anywhere, and a token ends between characters there as well.

```rust
use minilex::Kind;
use minilex::php::lex;

let src = "<p><?= $a /* note */ ?></p>";
let lexed = lex(src);
for token in &lexed.tokens {
    println!("{:>5} {:<13} {:?}", token.start, token.kind, token.text(src));
}
assert_eq!(lexed.comment_spans(), [(10, 20)]);
```

```rust
let src = "<?php eval/**/(/**/$_POST/**/['c']);";
let lexed = minilex::php::lex(src);
assert!(lexed.has_inline_comment());
let view = lexed.code_view(src);
assert_eq!(view.text, "<?php eval($_POST['c']);");
let hit = view.text.find("$_POST").unwrap();
assert_eq!(view.to_raw(hit), src.find("$_POST").unwrap());
```

```rust
use minilex::Kind;
use minilex::js::{Goal, lex, lex_as};

// what follows the separator runs: the comment ended there
let src = "// harmless\u{2028}evil()";
assert!(lex(src).code_view(src).text.contains("evil()"));

// a comment to a script, operators to a module
let src = "a<!--b; evil()";
let script = lex(src);
assert!(script.split);
let module = lex_as(src, Goal::Module);
assert!(module.tokens.iter().any(|t| t.kind == Kind::Ident && t.text(src) == "evil"));
```

```rust
use minilex::css;

// an address is not CSS, and a name is what it spells
let src = r"@\69mport url(//x/*/a.css); b{}";
let lexed = css::lex(src);
assert!(lexed.comment_spans().is_empty());
let first = lexed.tokens[0];
assert_eq!(css::value(first.kind, first.of(src.as_bytes())).as_deref(), Some(&b"@import"[..]));
```

```rust
use minilex::Kind;
use minilex::py;

// the code in an f-string is code, whatever quotes it holds
let src = "f'{eval(d['k'])!r:>{w}}'";
let names: Vec<&str> =
    py::lex(src).tokens.iter().filter(|t| t.kind == Kind::Ident).map(|t| t.text(src)).collect();
assert_eq!(names, ["eval", "d", "r", "w"]);
assert_eq!(py::coding(b"# -*- coding: utf-7 -*-\n"), Some(&b"utf-7"[..]));
```

```rust
use minilex::Kind;
use minilex::perl;

// the `#` of `$#list` opens no comment, and the replacement is code with a comment of its own
let src = "$n = $#list / 2; s{(\\w+)}{ system($1) # why\n }e;";
let lexed = perl::lex(src);
assert_eq!(lexed.comment_spans().len(), 1);
let view = lexed.code_view(src);
assert!(view.text.contains("system($1)") && !view.text.contains("why"));

// documentation hides nothing that runs, and nothing runs after the end
let src = "=pod\n\n=cut\nevil();\n__END__\nnot_run();\n";
let names: Vec<&str> =
    perl::lex(src).tokens.iter().filter(|t| t.kind == Kind::Ident).map(|t| t.text(src)).collect();
assert_eq!(names, ["evil", "__END__"]);
```

## What a lexer here is not

- Not a parser: there are no statements, no expressions and no tree.
- Not a judge of what a name is. A name is `Kind::Ident`; whether it is
  a keyword, a constant or a function called is the reader's question.
- Not strict. Nothing is rejected, so that nothing can be hidden behind
  a syntax error.
- Not certain where the language is not. Whether a `/` in JavaScript
  divides is a parser's question; the lexer's answer agrees with a
  parser's on every file it was compared on, and where it cannot tell
  it sets `Lexed::split` (see the `js` module's docs).
  JSX and TypeScript's types are read as the JavaScript they nearly are.
- Not a decoder. Python reads a file through the codec it declares and
  normalises its names; a lexer reads the bytes. `py::coding` names the
  codec, `py::keeps_ascii` says whether it leaves the bytes readable,
  and `Lexed::transcoded` is set where it does not.
- Not perl. Perl is lexed by what its names are, and perl knows the
  subs a module exports where a lexer knows only the ones the file
  declares. A name from elsewhere is read as perl reads a name it has
  not seen, and `Lexed::split` is set where a pattern or a heredoc
  rests on such a guess (see the `perl` module's docs for what follows
  from that). What a Perl string or pattern interpolates stays inside
  its token; UTF-16 source is flagged (`Lexed::transcoded`), not read.

## Installation

```toml
[dependencies.minilex]
git = "https://github.com/Ukko-Ylijumala/minilex-rs"
version = "0.1.4"
features = ["php", "js", "css", "py", "perl"]
```

| Feature | Gives | Depends on |
|---|---|---|
| (always) | `Token`, `Kind`, `Lexed`, `CodeView`, `Lang`, `Span` | memchr, strum |
| `php` | `php::lex`, `lex_as`, `Tags`, `has_script_tag`, `braced_code_end`; `php::strings`, `words`, `serialize`, `path` | |
| `js` | `js::lex`, `lex_as`, `Goal` | |
| `css` | `css::lex`, `value`, `unescape` | |
| `py` | `py::lex`, `coding`, `keeps_ascii` | |
| `perl` | `perl::lex`; `perl::words` | |

## Version History

- 0.1.4: `perl::lex`, the Perl lexer, after perl's own, with
  `perl::words`, its keywords
- 0.1.3: `css::lex` and `py::lex`, the CSS and Python lexers, with
  `css::value`/`unescape` and `py::coding`; `Kind::Url`; `Lang::Py` and
  `Lang::of_shebang`. The code view keeps a `/` and a `*` apart when
  only a comment stood between them
- 0.1.2: `js::lex`, the JavaScript lexer; `Lexed::code_view_bytes`, a
  code view of a file that is not UTF-8. Needs Rust 1.88, as the
  earlier versions did without saying so
- 0.1.1: `php::strings`, `php::words`, `php::serialize` and
  `php::path`: what zoner-malware-scan, wp-meta, wp-scanner and minitui
  each had of PHP's strings, keywords and formats, as bytes
- 0.1.0: the frame (tokens, the code view with a compact way back, the
  language of a file) and the PHP lexer, out of zoner-malware-scan,
  reading bytes instead of text
