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

#[cfg(test)]
use strum::EnumIter;
use strum::{Display, EnumString, IntoStaticStr};

/// Perl's keywords, spelled as Perl spells them: in lower case but for
/// the blocks that run by themselves and the names between underscores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumString, IntoStaticStr)]
#[cfg_attr(test, derive(EnumIter))]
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
        of_bytes(name.as_ref())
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

/**
The keyword `w` spells: the spellings `FromStr` takes, matched on the
bytes by their length and then byte by byte, where `from_str` would
check the text for UTF-8 and compare it against every spelling in turn.
Every spelling is ASCII, so bytes that are no text match none. Kept to
the enum by `of_bytes_is_from_str` below.
*/
fn of_bytes(w: &[u8]) -> Option<Keyword> {
    use Keyword as K;
    Some(match *w {
        [b'm'] => K::M,
        [b'q'] => K::Q,
        [b's'] => K::S,
        [b'x'] => K::X,
        [b'y'] => K::Y,
        [b'd', b'o'] => K::Do,
        [b'e', b'q'] => K::Eq,
        [b'f', b'c'] => K::Fc,
        [b'g', b'e'] => K::Ge,
        [b'g', b't'] => K::Gt,
        [b'i', b'f'] => K::If,
        [b'l', b'c'] => K::Lc,
        [b'l', b'e'] => K::Le,
        [b'l', b't'] => K::Lt,
        [b'm', b'y'] => K::My,
        [b'n', b'e'] => K::Ne,
        [b'n', b'o'] => K::No,
        [b'o', b'r'] => K::Or,
        [b'q', b'q'] => K::Qq,
        [b'q', b'r'] => K::Qr,
        [b'q', b'w'] => K::Qw,
        [b'q', b'x'] => K::Qx,
        [b't', b'r'] => K::Tr,
        [b'u', b'c'] => K::Uc,
        [b'E', b'N', b'D'] => K::End,
        [b'a', b'b', b's'] => K::Abs,
        [b'a', b'n', b'd'] => K::And,
        [b'c', b'h', b'r'] => K::Chr,
        [b'c', b'm', b'p'] => K::Cmp,
        [b'c', b'o', b's'] => K::Cos,
        [b'd', b'i', b'e'] => K::Die,
        [b'e', b'o', b'f'] => K::Eof,
        [b'e', b'x', b'p'] => K::Exp,
        [b'f', b'o', b'r'] => K::For,
        [b'h', b'e', b'x'] => K::Hex,
        [b'i', b'n', b't'] => K::Int,
        [b'i', b's', b'a'] => K::Isa,
        [b'l', b'o', b'g'] => K::Log,
        [b'm', b'a', b'p'] => K::Map,
        [b'n', b'o', b't'] => K::Not,
        [b'o', b'c', b't'] => K::Oct,
        [b'o', b'r', b'd'] => K::Ord,
        [b'o', b'u', b'r'] => K::Our,
        [b'p', b'o', b'p'] => K::Pop,
        [b'p', b'o', b's'] => K::Pos,
        [b'r', b'e', b'f'] => K::Ref,
        [b's', b'a', b'y'] => K::Say,
        [b's', b'i', b'n'] => K::Sin,
        [b's', b'u', b'b'] => K::Sub,
        [b't', b'i', b'e'] => K::Tie,
        [b't', b'r', b'y'] => K::Try,
        [b'u', b's', b'e'] => K::Use,
        [b'v', b'e', b'c'] => K::Vec,
        [b'x', b'o', b'r'] => K::Xor,
        [b'I', b'N', b'I', b'T'] => K::Init,
        [b'b', b'i', b'n', b'd'] => K::Bind,
        [b'c', b'h', b'o', b'p'] => K::Chop,
        [b'd', b'u', b'm', b'p'] => K::Dump,
        [b'e', b'a', b'c', b'h'] => K::Each,
        [b'e', b'l', b's', b'e'] => K::Else,
        [b'e', b'v', b'a', b'l'] => K::Eval,
        [b'e', b'x', b'e', b'c'] => K::Exec,
        [b'e', b'x', b'i', b't'] => K::Exit,
        [b'f', b'o', b'r', b'k'] => K::Fork,
        [b'g', b'e', b't', b'c'] => K::Getc,
        [b'g', b'l', b'o', b'b'] => K::Glob,
        [b'g', b'o', b't', b'o'] => K::Goto,
        [b'g', b'r', b'e', b'p'] => K::Grep,
        [b'j', b'o', b'i', b'n'] => K::Join,
        [b'k', b'e', b'y', b's'] => K::Keys,
        [b'k', b'i', b'l', b'l'] => K::Kill,
        [b'l', b'a', b's', b't'] => K::Last,
        [b'l', b'i', b'n', b'k'] => K::Link,
        [b'l', b'o', b'c', b'k'] => K::Lock,
        [b'n', b'e', b'x', b't'] => K::Next,
        [b'o', b'p', b'e', b'n'] => K::Open,
        [b'p', b'a', b'c', b'k'] => K::Pack,
        [b'p', b'i', b'p', b'e'] => K::Pipe,
        [b'p', b'u', b's', b'h'] => K::Push,
        [b'r', b'a', b'n', b'd'] => K::Rand,
        [b'r', b'e', b'a', b'd'] => K::Read,
        [b'r', b'e', b'c', b'v'] => K::Recv,
        [b'r', b'e', b'd', b'o'] => K::Redo,
        [b's', b'e', b'e', b'k'] => K::Seek,
        [b's', b'e', b'n', b'd'] => K::Send,
        [b's', b'o', b'r', b't'] => K::Sort,
        [b's', b'q', b'r', b't'] => K::Sqrt,
        [b's', b't', b'a', b't'] => K::Stat,
        [b't', b'e', b'l', b'l'] => K::Tell,
        [b't', b'i', b'e', b'd'] => K::Tied,
        [b't', b'i', b'm', b'e'] => K::Time,
        [b'w', b'a', b'i', b't'] => K::Wait,
        [b'w', b'a', b'r', b'n'] => K::Warn,
        [b'w', b'h', b'e', b'n'] => K::When,
        [b'B', b'E', b'G', b'I', b'N'] => K::Begin,
        [b'C', b'H', b'E', b'C', b'K'] => K::Check,
        [b'a', b'l', b'a', b'r', b'm'] => K::Alarm,
        [b'a', b't', b'a', b'n', b'2'] => K::Atan2,
        [b'b', b'l', b'e', b's', b's'] => K::Bless,
        [b'b', b'r', b'e', b'a', b'k'] => K::Break,
        [b'c', b'a', b't', b'c', b'h'] => K::Catch,
        [b'c', b'h', b'd', b'i', b'r'] => K::Chdir,
        [b'c', b'h', b'm', b'o', b'd'] => K::Chmod,
        [b'c', b'h', b'o', b'm', b'p'] => K::Chomp,
        [b'c', b'h', b'o', b'w', b'n'] => K::Chown,
        [b'c', b'l', b'a', b's', b's'] => K::Class,
        [b'c', b'l', b'o', b's', b'e'] => K::Close,
        [b'c', b'r', b'y', b'p', b't'] => K::Crypt,
        [b'd', b'e', b'f', b'e', b'r'] => K::Defer,
        [b'e', b'l', b's', b'i', b'f'] => K::Elsif,
        [b'f', b'c', b'n', b't', b'l'] => K::Fcntl,
        [b'f', b'i', b'e', b'l', b'd'] => K::Field,
        [b'f', b'l', b'o', b'c', b'k'] => K::Flock,
        [b'g', b'i', b'v', b'e', b'n'] => K::Given,
        [b'i', b'n', b'd', b'e', b'x'] => K::Index,
        [b'i', b'o', b'c', b't', b'l'] => K::Ioctl,
        [b'l', b'o', b'c', b'a', b'l'] => K::Local,
        [b'l', b's', b't', b'a', b't'] => K::Lstat,
        [b'm', b'k', b'd', b'i', b'r'] => K::Mkdir,
        [b'p', b'r', b'i', b'n', b't'] => K::Print,
        [b'r', b'e', b's', b'e', b't'] => K::Reset,
        [b'r', b'm', b'd', b'i', b'r'] => K::Rmdir,
        [b's', b'e', b'm', b'o', b'p'] => K::Semop,
        [b's', b'h', b'i', b'f', b't'] => K::Shift,
        [b's', b'l', b'e', b'e', b'p'] => K::Sleep,
        [b's', b'p', b'l', b'i', b't'] => K::Split,
        [b's', b'r', b'a', b'n', b'd'] => K::Srand,
        [b's', b't', b'a', b't', b'e'] => K::State,
        [b's', b't', b'u', b'd', b'y'] => K::Study,
        [b't', b'i', b'm', b'e', b's'] => K::Times,
        [b'u', b'm', b'a', b's', b'k'] => K::Umask,
        [b'u', b'n', b'd', b'e', b'f'] => K::Undef,
        [b'u', b'n', b't', b'i', b'e'] => K::Untie,
        [b'u', b'n', b't', b'i', b'l'] => K::Until,
        [b'u', b't', b'i', b'm', b'e'] => K::Utime,
        [b'w', b'h', b'i', b'l', b'e'] => K::While,
        [b'w', b'r', b'i', b't', b'e'] => K::Write,
        [b'A', b'D', b'J', b'U', b'S', b'T'] => K::Adjust,
        [b'a', b'c', b'c', b'e', b'p', b't'] => K::Accept,
        [b'c', b'a', b'l', b'l', b'e', b'r'] => K::Caller,
        [b'c', b'h', b'r', b'o', b'o', b't'] => K::Chroot,
        [b'd', b'e', b'l', b'e', b't', b'e'] => K::Delete,
        [b'e', b'x', b'i', b's', b't', b's'] => K::Exists,
        [b'f', b'i', b'l', b'e', b'n', b'o'] => K::Fileno,
        [b'f', b'o', b'r', b'm', b'a', b't'] => K::Format,
        [b'g', b'm', b't', b'i', b'm', b'e'] => K::Gmtime,
        [b'l', b'e', b'n', b'g', b't', b'h'] => K::Length,
        [b'l', b'i', b's', b't', b'e', b'n'] => K::Listen,
        [b'm', b'e', b't', b'h', b'o', b'd'] => K::Method,
        [b'm', b's', b'g', b'c', b't', b'l'] => K::Msgctl,
        [b'm', b's', b'g', b'g', b'e', b't'] => K::Msgget,
        [b'm', b's', b'g', b'r', b'c', b'v'] => K::Msgrcv,
        [b'm', b's', b'g', b's', b'n', b'd'] => K::Msgsnd,
        [b'p', b'r', b'i', b'n', b't', b'f'] => K::Printf,
        [b'r', b'e', b'n', b'a', b'm', b'e'] => K::Rename,
        [b'r', b'e', b't', b'u', b'r', b'n'] => K::Return,
        [b'r', b'i', b'n', b'd', b'e', b'x'] => K::Rindex,
        [b's', b'c', b'a', b'l', b'a', b'r'] => K::Scalar,
        [b's', b'e', b'l', b'e', b'c', b't'] => K::Select,
        [b's', b'e', b'm', b'c', b't', b'l'] => K::Semctl,
        [b's', b'e', b'm', b'g', b'e', b't'] => K::Semget,
        [b's', b'h', b'm', b'c', b't', b'l'] => K::Shmctl,
        [b's', b'h', b'm', b'g', b'e', b't'] => K::Shmget,
        [b's', b'o', b'c', b'k', b'e', b't'] => K::Socket,
        [b's', b'p', b'l', b'i', b'c', b'e'] => K::Splice,
        [b's', b'u', b'b', b's', b't', b'r'] => K::Substr,
        [b's', b'y', b's', b't', b'e', b'm'] => K::System,
        [b'u', b'n', b'l', b'e', b's', b's'] => K::Unless,
        [b'u', b'n', b'l', b'i', b'n', b'k'] => K::Unlink,
        [b'u', b'n', b'p', b'a', b'c', b'k'] => K::Unpack,
        [b'v', b'a', b'l', b'u', b'e', b's'] => K::Values,
        [b'D', b'E', b'S', b'T', b'R', b'O', b'Y'] => K::Destroy,
        [b'_', b'_', b'E', b'N', b'D', b'_', b'_'] => K::EndMarker,
        [b'_', b'_', b'S', b'U', b'B', b'_', b'_'] => K::MagicSub,
        [b'b', b'i', b'n', b'm', b'o', b'd', b'e'] => K::Binmode,
        [b'c', b'o', b'n', b'n', b'e', b'c', b't'] => K::Connect,
        [b'd', b'b', b'm', b'o', b'p', b'e', b'n'] => K::Dbmopen,
        [b'd', b'e', b'f', b'a', b'u', b'l', b't'] => K::Default,
        [b'd', b'e', b'f', b'i', b'n', b'e', b'd'] => K::Defined,
        [b'f', b'i', b'n', b'a', b'l', b'l', b'y'] => K::Finally,
        [b'f', b'o', b'r', b'e', b'a', b'c', b'h'] => K::Foreach,
        [b'g', b'e', b't', b'p', b'g', b'r', b'p'] => K::Getpgrp,
        [b'g', b'e', b't', b'p', b'p', b'i', b'd'] => K::Getppid,
        [b'l', b'c', b'f', b'i', b'r', b's', b't'] => K::Lcfirst,
        [b'o', b'p', b'e', b'n', b'd', b'i', b'r'] => K::Opendir,
        [b'p', b'a', b'c', b'k', b'a', b'g', b'e'] => K::Package,
        [b'r', b'e', b'a', b'd', b'd', b'i', b'r'] => K::Readdir,
        [b'r', b'e', b'q', b'u', b'i', b'r', b'e'] => K::Require,
        [b'r', b'e', b'v', b'e', b'r', b's', b'e'] => K::Reverse,
        [b's', b'e', b'e', b'k', b'd', b'i', b'r'] => K::Seekdir,
        [b's', b'e', b't', b'p', b'g', b'r', b'p'] => K::Setpgrp,
        [b's', b'h', b'm', b'r', b'e', b'a', b'd'] => K::Shmread,
        [b's', b'p', b'r', b'i', b'n', b't', b'f'] => K::Sprintf,
        [b's', b'y', b'm', b'l', b'i', b'n', b'k'] => K::Symlink,
        [b's', b'y', b's', b'c', b'a', b'l', b'l'] => K::Syscall,
        [b's', b'y', b's', b'o', b'p', b'e', b'n'] => K::Sysopen,
        [b's', b'y', b's', b'r', b'e', b'a', b'd'] => K::Sysread,
        [b's', b'y', b's', b's', b'e', b'e', b'k'] => K::Sysseek,
        [b't', b'e', b'l', b'l', b'd', b'i', b'r'] => K::Telldir,
        [b'u', b'c', b'f', b'i', b'r', b's', b't'] => K::Ucfirst,
        [b'u', b'n', b's', b'h', b'i', b'f', b't'] => K::Unshift,
        [b'w', b'a', b'i', b't', b'p', b'i', b'd'] => K::Waitpid,
        [b'A', b'U', b'T', b'O', b'L', b'O', b'A', b'D'] => K::Autoload,
        [b'_', b'_', b'D', b'A', b'T', b'A', b'_', b'_'] => K::DataMarker,
        [b'_', b'_', b'F', b'I', b'L', b'E', b'_', b'_'] => K::MagicFile,
        [b'_', b'_', b'L', b'I', b'N', b'E', b'_', b'_'] => K::MagicLine,
        [b'c', b'l', b'o', b's', b'e', b'd', b'i', b'r'] => K::Closedir,
        [b'c', b'o', b'n', b't', b'i', b'n', b'u', b'e'] => K::Continue,
        [b'd', b'b', b'm', b'c', b'l', b'o', b's', b'e'] => K::Dbmclose,
        [b'e', b'n', b'd', b'g', b'r', b'e', b'n', b't'] => K::Endgrent,
        [b'e', b'n', b'd', b'p', b'w', b'e', b'n', b't'] => K::Endpwent,
        [b'f', b'o', b'r', b'm', b'l', b'i', b'n', b'e'] => K::Formline,
        [b'g', b'e', b't', b'g', b'r', b'e', b'n', b't'] => K::Getgrent,
        [b'g', b'e', b't', b'g', b'r', b'g', b'i', b'd'] => K::Getgrgid,
        [b'g', b'e', b't', b'g', b'r', b'n', b'a', b'm'] => K::Getgrnam,
        [b'g', b'e', b't', b'l', b'o', b'g', b'i', b'n'] => K::Getlogin,
        [b'g', b'e', b't', b'p', b'w', b'e', b'n', b't'] => K::Getpwent,
        [b'g', b'e', b't', b'p', b'w', b'n', b'a', b'm'] => K::Getpwnam,
        [b'g', b'e', b't', b'p', b'w', b'u', b'i', b'd'] => K::Getpwuid,
        [b'r', b'e', b'a', b'd', b'l', b'i', b'n', b'e'] => K::Readline,
        [b'r', b'e', b'a', b'd', b'l', b'i', b'n', b'k'] => K::Readlink,
        [b'r', b'e', b'a', b'd', b'p', b'i', b'p', b'e'] => K::Readpipe,
        [b's', b'e', b't', b'g', b'r', b'e', b'n', b't'] => K::Setgrent,
        [b's', b'e', b't', b'p', b'w', b'e', b'n', b't'] => K::Setpwent,
        [b's', b'h', b'm', b'w', b'r', b'i', b't', b'e'] => K::Shmwrite,
        [b's', b'h', b'u', b't', b'd', b'o', b'w', b'n'] => K::Shutdown,
        [b's', b'y', b's', b'w', b'r', b'i', b't', b'e'] => K::Syswrite,
        [b't', b'r', b'u', b'n', b'c', b'a', b't', b'e'] => K::Truncate,
        [b'U', b'N', b'I', b'T', b'C', b'H', b'E', b'C', b'K'] => K::Unitcheck,
        [b'e', b'n', b'd', b'n', b'e', b't', b'e', b'n', b't'] => K::Endnetent,
        [b'e', b'v', b'a', b'l', b'b', b'y', b't', b'e', b's'] => K::Evalbytes,
        [b'g', b'e', b't', b'n', b'e', b't', b'e', b'n', b't'] => K::Getnetent,
        [b'l', b'o', b'c', b'a', b'l', b't', b'i', b'm', b'e'] => K::Localtime,
        [b'p', b'r', b'o', b't', b'o', b't', b'y', b'p', b'e'] => K::Prototype,
        [b'q', b'u', b'o', b't', b'e', b'm', b'e', b't', b'a'] => K::Quotemeta,
        [b'r', b'e', b'w', b'i', b'n', b'd', b'd', b'i', b'r'] => K::Rewinddir,
        [b's', b'e', b't', b'n', b'e', b't', b'e', b'n', b't'] => K::Setnetent,
        [b'w', b'a', b'n', b't', b'a', b'r', b'r', b'a', b'y'] => K::Wantarray,
        [b'e', b'n', b'd', b'h', b'o', b's', b't', b'e', b'n', b't'] => K::Endhostent,
        [b'e', b'n', b'd', b's', b'e', b'r', b'v', b'e', b'n', b't'] => K::Endservent,
        [b'g', b'e', b't', b'h', b'o', b's', b't', b'e', b'n', b't'] => K::Gethostent,
        [b'g', b'e', b't', b's', b'e', b'r', b'v', b'e', b'n', b't'] => K::Getservent,
        [b'g', b'e', b't', b's', b'o', b'c', b'k', b'o', b'p', b't'] => K::Getsockopt,
        [b's', b'e', b't', b'h', b'o', b's', b't', b'e', b'n', b't'] => K::Sethostent,
        [b's', b'e', b't', b's', b'e', b'r', b'v', b'e', b'n', b't'] => K::Setservent,
        [b's', b'e', b't', b's', b'o', b'c', b'k', b'o', b'p', b't'] => K::Setsockopt,
        [b's', b'o', b'c', b'k', b'e', b't', b'p', b'a', b'i', b'r'] => K::Socketpair,
        [b'_', b'_', b'P', b'A', b'C', b'K', b'A', b'G', b'E', b'_', b'_'] => K::MagicPackage,
        [b'e', b'n', b'd', b'p', b'r', b'o', b't', b'o', b'e', b'n', b't'] => K::Endprotoent,
        [b'g', b'e', b't', b'p', b'e', b'e', b'r', b'n', b'a', b'm', b'e'] => K::Getpeername,
        [b'g', b'e', b't', b'p', b'r', b'i', b'o', b'r', b'i', b't', b'y'] => K::Getpriority,
        [b'g', b'e', b't', b'p', b'r', b'o', b't', b'o', b'e', b'n', b't'] => K::Getprotoent,
        [b'g', b'e', b't', b's', b'o', b'c', b'k', b'n', b'a', b'm', b'e'] => K::Getsockname,
        [b's', b'e', b't', b'p', b'r', b'i', b'o', b'r', b'i', b't', b'y'] => K::Setpriority,
        [b's', b'e', b't', b'p', b'r', b'o', b't', b'o', b'e', b'n', b't'] => K::Setprotoent,
        [b'g', b'e', b't', b'n', b'e', b't', b'b', b'y', b'a', b'd', b'd', b'r'] => K::Getnetbyaddr,
        [b'g', b'e', b't', b'n', b'e', b't', b'b', b'y', b'n', b'a', b'm', b'e'] => K::Getnetbyname,
        [b'g', b'e', b't', b'h', b'o', b's', b't', b'b', b'y', b'a', b'd', b'd', b'r'] => K::Gethostbyaddr,
        [b'g', b'e', b't', b'h', b'o', b's', b't', b'b', b'y', b'n', b'a', b'm', b'e'] => K::Gethostbyname,
        [b'g', b'e', b't', b's', b'e', b'r', b'v', b'b', b'y', b'n', b'a', b'm', b'e'] => K::Getservbyname,
        [b'g', b'e', b't', b's', b'e', b'r', b'v', b'b', b'y', b'p', b'o', b'r', b't'] => K::Getservbyport,
        [b'g', b'e', b't', b'p', b'r', b'o', b't', b'o', b'b', b'y', b'n', b'a', b'm', b'e'] => K::Getprotobyname,
        [b'g', b'e', b't', b'p', b'r', b'o', b't', b'o', b'b', b'y', b'n', b'u', b'm', b'b', b'e', b'r'] => K::Getprotobynumber,
        _ => return None,
    })
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use std::str::{self, FromStr};

    use strum::IntoEnumIterator;

    use super::*;

    /// The keyword `w` is as `FromStr` reads it, bytes that are no text none.
    fn by_str(w: &[u8]) -> Option<Keyword> {
        Keyword::from_str(str::from_utf8(w).ok()?).ok()
    }

    /**
    Every spelling, and every word a byte away from one: each byte
    changed, a byte put in at each place, each byte left out, the word
    in upper and in lower case, and bytes that are no text around it.
    */
    #[test]
    fn of_bytes_is_from_str() {
        let near: Vec<u8> =
            (b'0'..=b'9').chain(b'A'..=b'Z').chain(b'a'..=b'z').chain([b'_', b':', b' ', 0x80, 0xe9, 0xff]).collect();
        let check = |w: &[u8]| assert_eq!(of_bytes(w), by_str(w), "{:?}", String::from_utf8_lossy(w));
        for keyword in Keyword::iter() {
            let spelling: &str = keyword.into();
            assert_eq!(Keyword::from_str(spelling), Ok(keyword));
            assert_eq!(Keyword::of(spelling), Some(keyword));
            let w = spelling.as_bytes();
            for at in 0..=w.len() {
                for &b in &near {
                    if at < w.len() {
                        let mut changed = w.to_vec();
                        changed[at] = b;
                        check(&changed);
                    }
                    let mut added = w.to_vec();
                    added.insert(at, b);
                    check(&added);
                }
                if at < w.len() {
                    let mut dropped = w.to_vec();
                    dropped.remove(at);
                    check(&dropped);
                }
            }
            check(spelling.to_uppercase().as_bytes());
            check(spelling.to_lowercase().as_bytes());
            check(&[w, b"\xff"].concat());
            check(&[b"\xc3", w].concat());
        }
        check(b"");
    }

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
