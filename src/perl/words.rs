// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
What a Perl name is by itself: one of the language's keywords, or a name
like any other. The lexer gives every one of them as
[`Kind::Ident`](crate::Kind::Ident); [`Keyword`] is the table for
whoever wants to tell them apart, a viewer for its colours first of all.

The list is perl 5.38's own (`regen/keywords.pl`), the words a feature
switches on among them (`say`, `try`, `class`): which features a file
has on is not something its words say. The lexer follows the pragmas
that turn them on, and reads such a word as a name where none has.

Where a name stands decides too, and that is the reader's to see: after
`->` any name is a method, before `=>` and alone between the braces of a
subscript it is a string, and after `sub` it is the name being declared.
*/

use std::str::{self, FromStr};

use strum::{Display, EnumString, IntoStaticStr};

/// Perl's keywords, spelled as Perl spells them: in lower case but for
/// the blocks that run by themselves and the names between underscores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumString, IntoStaticStr)]
#[strum(serialize_all = "lowercase")]
pub enum Keyword {
    Abs,
    Accept,
    #[strum(serialize = "ADJUST")]
    Adjust,
    Alarm,
    And,
    Atan2,
    #[strum(serialize = "AUTOLOAD")]
    Autoload,
    #[strum(serialize = "BEGIN")]
    Begin,
    Bind,
    Binmode,
    Bless,
    Break,
    Caller,
    Catch,
    Chdir,
    #[strum(serialize = "CHECK")]
    Check,
    Chmod,
    Chomp,
    Chop,
    Chown,
    Chr,
    Chroot,
    Class,
    Close,
    Closedir,
    Cmp,
    Connect,
    Continue,
    Cos,
    Crypt,
    #[strum(serialize = "__DATA__")]
    DataMarker,
    Dbmclose,
    Dbmopen,
    Default,
    Defer,
    Defined,
    Delete,
    #[strum(serialize = "DESTROY")]
    Destroy,
    Die,
    Do,
    Dump,
    Each,
    Else,
    Elsif,
    #[strum(serialize = "END")]
    End,
    #[strum(serialize = "__END__")]
    EndMarker,
    Endgrent,
    Endhostent,
    Endnetent,
    Endprotoent,
    Endpwent,
    Endservent,
    Eof,
    Eq,
    Eval,
    Evalbytes,
    Exec,
    Exists,
    Exit,
    Exp,
    Fc,
    Fcntl,
    Field,
    #[strum(serialize = "__FILE__")]
    MagicFile,
    Fileno,
    Finally,
    Flock,
    For,
    Foreach,
    Fork,
    Format,
    Formline,
    Ge,
    Getc,
    Getgrent,
    Getgrgid,
    Getgrnam,
    Gethostbyaddr,
    Gethostbyname,
    Gethostent,
    Getlogin,
    Getnetbyaddr,
    Getnetbyname,
    Getnetent,
    Getpeername,
    Getpgrp,
    Getppid,
    Getpriority,
    Getprotobyname,
    Getprotobynumber,
    Getprotoent,
    Getpwent,
    Getpwnam,
    Getpwuid,
    Getservbyname,
    Getservbyport,
    Getservent,
    Getsockname,
    Getsockopt,
    Given,
    Glob,
    Gmtime,
    Goto,
    Grep,
    Gt,
    Hex,
    If,
    Index,
    #[strum(serialize = "INIT")]
    Init,
    Int,
    Ioctl,
    Isa,
    Join,
    Keys,
    Kill,
    Last,
    Lc,
    Lcfirst,
    Le,
    Length,
    #[strum(serialize = "__LINE__")]
    MagicLine,
    Link,
    Listen,
    Local,
    Localtime,
    Lock,
    Log,
    Lstat,
    Lt,
    M,
    Map,
    Method,
    Mkdir,
    Msgctl,
    Msgget,
    Msgrcv,
    Msgsnd,
    My,
    Ne,
    Next,
    No,
    Not,
    Oct,
    Open,
    Opendir,
    Or,
    Ord,
    Our,
    Pack,
    #[strum(serialize = "__PACKAGE__")]
    MagicPackage,
    Package,
    Pipe,
    Pop,
    Pos,
    Print,
    Printf,
    Prototype,
    Push,
    Q,
    Qq,
    Qr,
    Quotemeta,
    Qw,
    Qx,
    Rand,
    Read,
    Readdir,
    Readline,
    Readlink,
    Readpipe,
    Recv,
    Redo,
    Ref,
    Rename,
    Require,
    Reset,
    Return,
    Reverse,
    Rewinddir,
    Rindex,
    Rmdir,
    S,
    Say,
    Scalar,
    Seek,
    Seekdir,
    Select,
    Semctl,
    Semget,
    Semop,
    Send,
    Setgrent,
    Sethostent,
    Setnetent,
    Setpgrp,
    Setpriority,
    Setprotoent,
    Setpwent,
    Setservent,
    Setsockopt,
    Shift,
    Shmctl,
    Shmget,
    Shmread,
    Shmwrite,
    Shutdown,
    Sin,
    Sleep,
    Socket,
    Socketpair,
    Sort,
    Splice,
    Split,
    Sprintf,
    Sqrt,
    Srand,
    Stat,
    State,
    Study,
    #[strum(serialize = "__SUB__")]
    MagicSub,
    Sub,
    Substr,
    Symlink,
    Syscall,
    Sysopen,
    Sysread,
    Sysseek,
    System,
    Syswrite,
    Tell,
    Telldir,
    Tie,
    Tied,
    Time,
    Times,
    Tr,
    Truncate,
    Try,
    Uc,
    Ucfirst,
    Umask,
    Undef,
    #[strum(serialize = "UNITCHECK")]
    Unitcheck,
    Unless,
    Unlink,
    Unpack,
    Unshift,
    Untie,
    Until,
    Use,
    Utime,
    Values,
    Vec,
    Wait,
    Waitpid,
    Wantarray,
    Warn,
    When,
    While,
    Write,
    X,
    Xor,
    Y,
}

/// What stands behind a keyword, for the lexer: what the next token may
/// be depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// A function without arguments, or a name that is a value
    /// (`time`, `__FILE__`): an operator follows.
    Value,
    /// A list operator; `block` where a `{` behind it opens a block or
    /// names a handle (`print`, `map`).
    List { block: bool, operand: Operand },
    /// A named unary operator; `dor` where a `//` behind it is the
    /// defined-or and no empty pattern (`shift // 0`).
    Unary { dor: bool, operand: Operand },
    /// A word that is an operator or opens a condition: a term follows.
    Operator,
    /// A word a block follows (`else`).
    PreBlock,
    /// `last`, `next`, `redo`, `goto`, `dump`: a label may follow.
    Loop,
    /// The lexer knows it by name.
    Other,
}

/// What a named operator takes first, where the lexer must know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operand {
    Any,
    /// A filehandle, which may be a bare name.
    Handle,
    /// A file or a handle, `_` among them (`stat`, and `-e` and its kin).
    Stat,
    Print,
    Say,
    Sort,
    Map,
    Grep,
    /// A method called on what follows (`new Foo`).
    Method,
    /// A subroutine of the file's own, called without parentheses.
    Call,
}

impl Keyword {
    /**
    The keyword `name` is, as it stands in the source: a `&str`, or a
    token's bytes.

    ```
    use minilex::perl::words::Keyword;

    assert_eq!(Keyword::of("foreach"), Some(Keyword::Foreach));
    assert_eq!(Keyword::of("__END__"), Some(Keyword::EndMarker));
    assert_eq!(Keyword::of(b"BEGIN"), Some(Keyword::Begin));
    assert_eq!(Keyword::of("Print"), None);
    ```
    */
    pub fn of(name: impl AsRef<[u8]>) -> Option<Self> {
        Keyword::from_str(str::from_utf8(name.as_ref()).ok()?).ok()
    }

    /// One of the operators that quote: `q`, `qq`, `qw`, `qx`, `qr`,
    /// `m`, `s`, `tr`, `y`. Any character may delimit what they quote.
    pub const fn is_quote(self) -> bool {
        use Keyword as K;
        matches!(self, K::Q | K::Qq | K::Qw | K::Qx | K::Qr | K::M | K::S | K::Tr | K::Y)
    }

    /// A function the language has built in (`print`, `shift`, `time`),
    /// and no word of its syntax (`if`, `sub`, `my`, `eq`).
    pub const fn is_function(self) -> bool {
        matches!(self.class(), Class::Value | Class::List { .. } | Class::Unary { .. })
            && !matches!(self, Keyword::MagicFile | Keyword::MagicLine | Keyword::MagicPackage | Keyword::MagicSub)
    }

    /// What perl's lexer does behind this keyword (`toke.c`,
    /// `yyl_word_or_keyword`).
    pub(crate) const fn class(self) -> Class {
        use Keyword as K;
        match self {
            K::MagicFile | K::MagicLine | K::MagicPackage | K::MagicSub | K::Break | K::Endgrent
            | K::Endhostent | K::Endnetent | K::Endprotoent | K::Endpwent | K::Endservent | K::Fork
            | K::Getgrent | K::Gethostent | K::Getlogin | K::Getnetent | K::Getppid
            | K::Getprotoent | K::Getpwent | K::Getservent | K::Setgrent | K::Setpwent | K::Time
            | K::Times | K::Wait | K::Wantarray => Class::Value,
            K::Dump | K::Goto | K::Last | K::Next | K::Redo => Class::Loop,
            K::Exec | K::System => Class::List { block: true, operand: Operand::Any },
            K::Printf => Class::List { block: true, operand: Operand::Handle },
            K::Print => Class::List { block: true, operand: Operand::Print },
            K::Say => Class::List { block: true, operand: Operand::Say },
            K::Map => Class::List { block: true, operand: Operand::Map },
            K::Grep => Class::List { block: true, operand: Operand::Grep },
            K::Atan2 | K::Bless | K::Chmod | K::Chown | K::Crypt | K::Dbmopen | K::Die
            | K::Formline | K::Gethostbyaddr | K::Getnetbyaddr | K::Getpriority
            | K::Getprotobynumber | K::Getservbyname | K::Getservbyport | K::Glob | K::Index
            | K::Join | K::Kill | K::Link | K::Mkdir | K::Msgctl | K::Msgget | K::Msgrcv
            | K::Msgsnd | K::Pack | K::Push | K::Rename | K::Reverse | K::Rindex | K::Seekdir
            | K::Semctl | K::Semget | K::Semop | K::Setpgrp | K::Setpriority | K::Shmctl
            | K::Shmget | K::Shmread | K::Shmwrite | K::Splice | K::Split | K::Sprintf | K::Substr
            | K::Symlink | K::Syscall | K::Tie | K::Truncate | K::Unlink | K::Unpack | K::Unshift
            | K::Utime | K::Vec | K::Waitpid | K::Warn => Class::List { block: false, operand: Operand::Any },
            K::Accept | K::Bind | K::Binmode | K::Connect | K::Fcntl | K::Flock | K::Getsockopt
            | K::Ioctl | K::Listen | K::Open | K::Opendir | K::Pipe | K::Read | K::Recv | K::Seek
            | K::Select | K::Send | K::Setsockopt | K::Shutdown | K::Socket | K::Socketpair
            | K::Sysopen | K::Sysread | K::Sysseek | K::Syswrite => Class::List { block: false, operand: Operand::Handle },
            K::Abs | K::Alarm | K::Caller | K::Chdir | K::Chomp | K::Chop | K::Chr | K::Chroot
            | K::Closedir | K::Cos | K::Dbmclose | K::Defined | K::Delete | K::Each | K::Exists
            | K::Exit | K::Exp | K::Fc | K::Getgrgid | K::Getgrnam | K::Gethostbyname
            | K::Getnetbyname | K::Getpgrp | K::Getprotobyname | K::Getpwnam | K::Getpwuid
            | K::Gmtime | K::Hex | K::Int | K::Keys | K::Lc | K::Lcfirst | K::Length | K::Localtime
            | K::Lock | K::Log | K::Oct | K::Ord | K::Prototype | K::Quotemeta | K::Rand
            | K::Readdir | K::Ref | K::Reset | K::Rewinddir | K::Rmdir | K::Scalar | K::Sethostent
            | K::Setnetent | K::Setprotoent | K::Setservent | K::Sin | K::Sleep | K::Sqrt
            | K::Srand | K::Study | K::Telldir | K::Tied | K::Uc | K::Ucfirst | K::Untie
            | K::Values => Class::Unary { dor: false, operand: Operand::Any },
            K::Close | K::Eof | K::Fileno | K::Getpeername | K::Getsockname | K::Tell | K::Write => {
                Class::Unary { dor: false, operand: Operand::Handle }
            }
            K::Lstat | K::Stat => Class::Unary { dor: false, operand: Operand::Stat },
            K::Pop | K::Pos | K::Readlink | K::Readpipe | K::Shift | K::Umask | K::Undef => {
                Class::Unary { dor: true, operand: Operand::Any }
            }
            K::Getc | K::Readline => Class::Unary { dor: true, operand: Operand::Handle },
            K::And | K::Cmp | K::Elsif | K::Eq | K::For | K::Foreach | K::Ge | K::Given | K::Gt
            | K::If | K::Isa | K::Le | K::Local | K::Lt | K::Ne | K::Or | K::Return | K::Unless
            | K::Until | K::When | K::While | K::Xor => Class::Operator,
            K::Adjust | K::Catch | K::Default | K::Defer | K::Else | K::Finally | K::Try => Class::PreBlock,
            K::DataMarker | K::EndMarker | K::Autoload | K::Begin | K::Check | K::Class
            | K::Continue | K::Destroy | K::Do | K::End | K::Eval | K::Evalbytes | K::Field
            | K::Format | K::Init | K::M | K::Method | K::My | K::No | K::Not | K::Our | K::Package
            | K::Q | K::Qq | K::Qr | K::Qw | K::Qx | K::Require | K::S | K::Sort | K::State
            | K::Sub | K::Tr | K::Unitcheck | K::Use | K::X | K::Y => Class::Other,
        }
    }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_by_itself() {
        for keyword in ["if", "elsif", "foreach", "sub", "my", "print", "qw", "y", "__PACKAGE__", "DESTROY", "x"] {
            assert!(Keyword::of(keyword).is_some(), "{keyword}");
        }
        for name in ["If", "elseif", "new", "import", "self", "__FOO__", "begin", "", "prin", "printf2"] {
            assert_eq!(Keyword::of(name), None, "{name}");
        }
        assert_eq!(Keyword::MagicFile.to_string(), "__FILE__");
        assert_eq!(<&str>::from(Keyword::Unitcheck), "UNITCHECK");
        assert_eq!(Keyword::Getprotobynumber.to_string(), "getprotobynumber");
        // a token's bytes, text or not
        assert_eq!(Keyword::of(b"tr"), Some(Keyword::Tr));
        assert_eq!(Keyword::of(b"\xe9q"), None);
    }

    #[test]
    fn what_a_keyword_is() {
        assert!(Keyword::Qw.is_quote() && Keyword::S.is_quote() && !Keyword::Sub.is_quote() && !Keyword::X.is_quote());
        assert!(Keyword::Print.is_function() && Keyword::Shift.is_function() && Keyword::Time.is_function());
        assert!(!Keyword::If.is_function() && !Keyword::Eq.is_function() && !Keyword::MagicFile.is_function());
        assert!(!Keyword::Sort.is_function() && !Keyword::My.is_function());
        assert_eq!(Keyword::Print.class(), Class::List { block: true, operand: Operand::Print });
        assert_eq!(Keyword::Close.class(), Class::Unary { dor: false, operand: Operand::Handle });
        assert_eq!(Keyword::Shift.class(), Class::Unary { dor: true, operand: Operand::Any });
        assert_eq!(Keyword::Stat.class(), Class::Unary { dor: false, operand: Operand::Stat });
        assert_eq!(Keyword::Else.class(), Class::PreBlock);
        assert_eq!(Keyword::Sub.class(), Class::Other);
    }
}
