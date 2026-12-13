// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
What a text is written in: [`Lang`], by the name of its file or by the
interpreter its first line asks for.
*/

use std::path::Path;
use std::str::{self, FromStr};

use strum::{Display, EnumString};

use crate::token::Lexed;

/// What an interpreter line starts with.
static SHEBANG: &[u8] = b"#!";
/// The program that looks the interpreter up, and is not it.
static ENV: &[u8] = b"env";
/// How much of a first line is read for its interpreter: what the kernel
/// reads of one.
const SHEBANG_MAX: usize = 256;

/**
What a text is written in.

Every language a file's name can say is here, whether or not a lexer for
it is built in: [`Lang::lex`] answers `None` for one that has none, and a
program with a lexer of its own for it can still ask [`Lang::of`].

```
use minilex::Lang;

assert_eq!(Lang::of("wp-content/plugins/a/b.PHP"), Lang::Php);
assert_eq!(Lang::of("app.min.js"), Lang::Js);
assert_eq!(Lang::of("README"), Lang::Plain);
assert_eq!(Lang::of_shebang("#!/usr/bin/env python3\nimport os\n"), Lang::Py);
```
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Display)]
#[non_exhaustive]
pub enum Lang {
    #[strum(serialize = "PHP")]
    Php,
    #[strum(serialize = "JavaScript")]
    Js,
    #[strum(serialize = "CSS")]
    Css,
    #[strum(serialize = "Python")]
    Py,
    Perl,
    /// Nothing that is read here.
    #[default]
    #[strum(serialize = "plain")]
    Plain,
}

/// The extensions of the languages known.
#[derive(Debug, Clone, Copy, EnumString)]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
enum Ext {
    Php,
    Phtml,
    Inc,
    Php3,
    Php4,
    Php5,
    Php7,
    Php8,
    Phps,
    Phar,
    Pht,
    Js,
    Mjs,
    Cjs,
    Css,
    Py,
    Pyw,
    Pyi,
    Pl,
    Pm,
}

/// The interpreters known, by the letters their names start with:
/// `python3.12` is `python`, `php-cgi` is `php`.
#[derive(Debug, Clone, Copy, EnumString)]
#[strum(serialize_all = "lowercase")]
enum Interpreter {
    Php,
    Node,
    Nodejs,
    Deno,
    Bun,
    Python,
    Pypy,
    Perl,
}

impl Lang {
    /**
    The language of the file at `path`, by its extension in any case.
    A file without one that says what it is may still name its
    interpreter: [`Lang::of_shebang`].

    Only the last extension is read. A web server set up to hand
    `a.php.jpg` to PHP by an extension in the middle of the name is the
    caller's to know of.
    */
    pub fn of(path: impl AsRef<Path>) -> Self {
        let ext = path.as_ref().extension().and_then(|e| e.to_str());
        match ext.and_then(|e| Ext::from_str(e).ok()) {
            Some(Ext::Js | Ext::Mjs | Ext::Cjs) => Lang::Js,
            Some(Ext::Css) => Lang::Css,
            Some(Ext::Py | Ext::Pyw | Ext::Pyi) => Lang::Py,
            Some(Ext::Pl | Ext::Pm) => Lang::Perl,
            Some(_) => Lang::Php,
            None => Lang::Plain,
        }
    }

    /**
    The language of the interpreter that the first line of `text` asks
    for (`#!/usr/bin/python3`, `#!/usr/bin/env -S node --flag`), by the
    interpreter's name less its version; [`Lang::Plain`] where there is
    no such line or the interpreter is not one known. The start of the
    text is enough: only its first 256 bytes are read.
    */
    pub fn of_shebang(text: impl AsRef<[u8]>) -> Self {
        let text = text.as_ref();
        let Some(line) = text[..text.len().min(SHEBANG_MAX)].strip_prefix(SHEBANG) else { return Lang::Plain };
        let line = line.split(|&c| c == b'\n' || c == b'\r').next().unwrap_or_default();
        let mut words = line.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty());
        let mut program = words.next().map(base_name).unwrap_or_default();
        if program == ENV {
            // past its options and the variables it sets
            let run = words.find(|w| !w.starts_with(b"-") && !w.contains(&b'='));
            program = run.map(base_name).unwrap_or_default();
        }
        let letters = program.iter().take_while(|c| c.is_ascii_alphabetic()).count();
        let known = str::from_utf8(&program[..letters]).ok().and_then(|stem| Interpreter::from_str(stem).ok());
        match known {
            Some(Interpreter::Php) => Lang::Php,
            Some(Interpreter::Node | Interpreter::Nodejs | Interpreter::Deno | Interpreter::Bun) => Lang::Js,
            Some(Interpreter::Python | Interpreter::Pypy) => Lang::Py,
            Some(Interpreter::Perl) => Lang::Perl,
            None => Lang::Plain,
        }
    }

    /**
    The tokens of `text` read as this language; `None` where no lexer for
    it is built in, by the crate's features or at all.
    */
    pub fn lex(self, text: impl AsRef<[u8]>) -> Option<Lexed> {
        match self {
            #[cfg(feature = "php")]
            Lang::Php => Some(crate::php::lex(text)),
            #[cfg(feature = "js")]
            Lang::Js => Some(crate::js::lex(text)),
            #[cfg(feature = "css")]
            Lang::Css => Some(crate::css::lex(text)),
            #[cfg(feature = "py")]
            Lang::Py => Some(crate::py::lex(text)),
            #[cfg(feature = "perl")]
            Lang::Perl => Some(crate::perl::lex(text)),
            _ => {
                let _ = text;
                None
            }
        }
    }
}

/// What stands behind the last `/` of `path`.
fn base_name(path: &[u8]) -> &[u8] {
    path.rsplit(|&c| c == b'/').next().unwrap_or_default()
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_what_its_name_says() {
        for (path, lang) in [
            ("a.php", Lang::Php),
            ("a.PHTML", Lang::Php),
            ("lib/a.inc", Lang::Php),
            ("a.phar", Lang::Php),
            ("a.pht", Lang::Php),
            ("a.php.jpg", Lang::Plain),
            ("a.min.js", Lang::Js),
            ("a.mjs", Lang::Js),
            ("style.CSS", Lang::Css),
            ("setup.py", Lang::Py),
            ("gui.pyw", Lang::Py),
            ("stubs/os.pyi", Lang::Py),
            ("lib/Mod.pm", Lang::Perl),
            ("a.txt", Lang::Plain),
            ("php", Lang::Plain),
            (".js", Lang::Plain),
        ] {
            assert_eq!(Lang::of(path), lang, "{path}");
        }
        assert_eq!(Lang::default(), Lang::Plain);
        assert_eq!(
            [Lang::Php, Lang::Js, Lang::Css, Lang::Py, Lang::Perl, Lang::Plain].map(|l| l.to_string()),
            ["PHP", "JavaScript", "CSS", "Python", "Perl", "plain"]
        );
    }

    #[test]
    fn a_script_is_what_its_interpreter_reads() {
        for (text, lang) in [
            ("#!/usr/bin/python3\nimport os", Lang::Py),
            ("#!/usr/bin/python", Lang::Py),
            ("#! /usr/local/bin/python3.12 -u\r\nimport os", Lang::Py),
            ("#!/usr/bin/env python\n", Lang::Py),
            ("#!/usr/bin/env -S python3 -u\n", Lang::Py),
            ("#!/usr/bin/env -i PATH=/bin pypy3\n", Lang::Py),
            ("#!/usr/bin/perl -w\n", Lang::Perl),
            ("#!/usr/bin/perl5.38.2\n", Lang::Perl),
            ("#!/usr/bin/php-cgi\n<?php", Lang::Php),
            ("#!/usr/bin/php8.2\n", Lang::Php),
            ("#!/usr/bin/env node\n", Lang::Js),
            ("#!nodejs\n", Lang::Js),
            ("#!/bin/sh\nexec python3 \"$0\"\n", Lang::Plain),
            ("#!/usr/bin/env\n", Lang::Plain),
            ("#!/usr/bin/env -S\n", Lang::Plain),
            ("#!\n", Lang::Plain),
            ("#!", Lang::Plain),
            ("# !/usr/bin/python3\n", Lang::Plain),
            ("\n#!/usr/bin/python3\n", Lang::Plain),
            ("#!/usr/bin/pythonista\n", Lang::Plain),
            ("#!/opt/python/bin/ruby\n", Lang::Plain),
            ("", Lang::Plain),
        ] {
            assert_eq!(Lang::of_shebang(text), lang, "{text:?}");
        }
        assert_eq!(Lang::of_shebang(b"#!/usr/bin/\xff\xfe\n"), Lang::Plain);
        // the line's end is not looked for past what a kernel reads
        let long = format!("#!{}/python3\n", "/a".repeat(200));
        assert_eq!(Lang::of_shebang(&long), Lang::Plain);
    }

    #[test]
    fn a_language_without_a_lexer_lexes_nothing() {
        assert_eq!(Lang::Plain.lex("x"), None);
        #[cfg(not(feature = "perl"))]
        assert_eq!(Lang::Perl.lex("x"), None);
        #[cfg(feature = "perl")]
        assert_eq!(Lang::Perl.lex("x").map(|l| l.tokens.len()), Some(1));
        #[cfg(feature = "php")]
        assert_eq!(Lang::Php.lex("<?php x;").map(|l| l.tagless), Some(false));
        #[cfg(feature = "js")]
        assert_eq!(Lang::Js.lex("x").map(|l| l.tokens.len()), Some(1));
        #[cfg(feature = "css")]
        assert_eq!(Lang::Css.lex("x").map(|l| l.tokens.len()), Some(1));
        #[cfg(feature = "py")]
        assert_eq!(Lang::Py.lex("x").map(|l| l.tokens.len()), Some(1));
    }
}
