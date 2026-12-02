// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
What a text is written in: [`Lang`], by the name of its file.
*/

use std::path::Path;
use std::str::FromStr;

use strum::{Display, EnumString};

use crate::token::Lexed;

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

impl Lang {
    /**
    The language of the file at `path`, by its extension in any case.
    What a file is by its content (a shebang, an opening tag under
    another name) is the program's to say.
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
            _ => {
                let _ = text;
                None
            }
        }
    }
}
