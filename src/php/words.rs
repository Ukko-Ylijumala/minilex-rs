// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
What a PHP name is by itself: a keyword, a constant the language has, or
a name like any other. The lexer gives every one of them as
[`Kind::Ident`](crate::Kind::Ident); these are the tables for whoever
wants to tell them apart, a viewer for its colours first of all.

Where a name stands decides too, and that is the reader's to see: after
`->` or `::` any name is a member, whatever it spells, and a name before
`(` is called.
*/

use std::str::{self, FromStr};

use strum::{Display, EnumString, IntoStaticStr};

/// What a magic constant starts and ends with: `__FILE__`.
static MAGIC_EDGE: &[u8] = b"__";

/// PHP's keywords, in any case as PHP reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumString, IntoStaticStr)]
#[strum(serialize_all = "snake_case", ascii_case_insensitive)]
pub enum Keyword {
    Abstract,
    And,
    Array,
    As,
    Break,
    Callable,
    Case,
    Catch,
    Class,
    Clone,
    Const,
    Continue,
    Declare,
    Default,
    Die,
    Do,
    Echo,
    Else,
    Elseif,
    Empty,
    Enddeclare,
    Endfor,
    Endforeach,
    Endif,
    Endswitch,
    Endwhile,
    Enum,
    Eval,
    Exit,
    Extends,
    Final,
    Finally,
    Fn,
    For,
    Foreach,
    Function,
    Global,
    Goto,
    If,
    Implements,
    Include,
    IncludeOnce,
    Instanceof,
    Insteadof,
    Interface,
    Isset,
    List,
    Match,
    Namespace,
    New,
    Or,
    Parent,
    Print,
    Private,
    Protected,
    Public,
    Readonly,
    Require,
    RequireOnce,
    Return,
    #[strum(serialize = "self")]
    SelfName,
    Static,
    Switch,
    Throw,
    Trait,
    Try,
    Unset,
    Use,
    Var,
    While,
    Xor,
    Yield,
}

/// PHP's literal constants, in any case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumString, IntoStaticStr)]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum Literal {
    True,
    False,
    Null,
}

/// The types a PHP cast names, in any case: `(int)`, `( STRING )`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumString, IntoStaticStr)]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum Cast {
    Int,
    Integer,
    Bool,
    Boolean,
    Float,
    Double,
    Real,
    String,
    Array,
    Object,
    Unset,
    Binary,
}

/// What a name is by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Word {
    Keyword(Keyword),
    /// `true`, `false`, `null`, or a magic constant (`__FILE__`,
    /// `__DIR__`, ...).
    Constant,
    /// A name that is none of the others.
    Name,
}

impl Word {
    /**
    What `name` is, as it stands in the source: a `&str`, or a token's
    bytes.

    ```
    use minilex::php::words::{Keyword, Word};

    assert_eq!(Word::of("ForEach"), Word::Keyword(Keyword::Foreach));
    assert_eq!(Word::of("NULL"), Word::Constant);
    assert_eq!(Word::of("__DIR__"), Word::Constant);
    assert_eq!(Word::of("wp_head"), Word::Name);
    ```
    */
    pub fn of(name: impl AsRef<[u8]>) -> Self {
        let name = name.as_ref();
        let Ok(text) = str::from_utf8(name) else { return Word::Name };
        if let Ok(keyword) = Keyword::from_str(text) {
            Word::Keyword(keyword)
        } else if Literal::from_str(text).is_ok() || is_magic(name) {
            Word::Constant
        } else {
            Word::Name
        }
    }
}

impl Cast {
    /// The cast `name` names, `name` being what stands between the
    /// parentheses, white space aside: `int` of `( int )`.
    pub fn of(name: impl AsRef<[u8]>) -> Option<Self> {
        Cast::from_str(str::from_utf8(name.as_ref()).ok()?.trim()).ok()
    }
}

/// Whether `name` is spelled as a magic constant is: upper case between
/// double underscores, `__FILE__`, `__DIR__` and the rest.
pub fn is_magic(name: impl AsRef<[u8]>) -> bool {
    let name = name.as_ref();
    let edge = MAGIC_EDGE.len();
    name.len() > 2 * edge
        && name.starts_with(MAGIC_EDGE)
        && name.ends_with(MAGIC_EDGE)
        && name[edge..name.len() - edge].iter().all(|c| c.is_ascii_uppercase())
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_by_itself() {
        for keyword in ["if", "ELSE", "Function", "include_once", "self", "SELF", "yield", "match", "fn"] {
            assert!(matches!(Word::of(keyword), Word::Keyword(_)), "{keyword}");
        }
        assert_eq!(Word::of("self"), Word::Keyword(Keyword::SelfName));
        assert_eq!(Keyword::IncludeOnce.to_string(), "include_once");
        assert_eq!(<&str>::from(Keyword::SelfName), "self");
        for constant in ["true", "False", "NULL", "__FILE__", "__CLASS__", "__NAMESPACE__"] {
            assert_eq!(Word::of(constant), Word::Constant, "{constant}");
        }
        for name in ["wp_head", "strlen", "__", "____", "__construct", "__File__", "__HALT_OFFSET__", "selfish", "", "nul"] {
            assert_eq!(Word::of(name), Word::Name, "{name}");
        }
        // a token's bytes, text or not
        assert_eq!(Word::of(b"echo"), Word::Keyword(Keyword::Echo));
        assert_eq!(Word::of(b"\xe9cho"), Word::Name);
    }

    #[test]
    fn casts() {
        assert_eq!(Cast::of("int"), Some(Cast::Int));
        assert_eq!(Cast::of(" STRING\t"), Some(Cast::String));
        assert_eq!(Cast::of(b"boolean"), Some(Cast::Boolean));
        assert_eq!(Cast::of("integer").map(|c| c.to_string()).as_deref(), Some("integer"));
        assert_eq!(Cast::of("mixed"), None);
        assert_eq!(Cast::of(""), None);
    }
}
