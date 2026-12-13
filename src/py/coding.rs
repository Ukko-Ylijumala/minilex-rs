// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
The encoding a Python source file declares: [`coding`], and whether it
is one a lexer of bytes can read through: [`keeps_ascii`].

A lexer reads bytes, and Python reads text: a comment on the first or
second line (`# -*- coding: latin-1 -*-`) names the codec the file is
decoded with before one token of it is made. For UTF-8 and every codec
that keeps ASCII in place the two agree on where the tokens are. For one
that does not, the file's bytes are not the program, and whoever reads
them should know. Those are not only the odd ones (UTF-7, the escape
codecs, and in Python 2 codecs that are no character sets at all): in
Shift_JIS, GBK and Big5 the second byte of a character may be the
backslash before a closing quote.
*/

use std::str::FromStr;

use memchr::memmem;
use strum::EnumString;

use crate::scan::{BOM, line_break};

/// What the declaration is recognised by.
static CODING: &[u8] = b"coding";
/// The names CPython's tokenizer knows before any codec is looked up, as
/// [`normalised`] spells them: these, and these before a `_` and
/// anything (`utf-8-unix`, as Emacs writes it).
static BUILT_IN: [&str; 4] = ["utf_8", "latin_1", "iso_8859_1", "iso_latin_1"];
/// No codec has a longer name than this.
const NAME_MAX: usize = 40;

/**
The codecs of CPython 2.7 to 3.13 that decode every ASCII byte to its
own character wherever it stands, alone or behind any other byte, by
their names and aliases as [`normalised`] spells them. Found by
decoding with each one; the aliases are every release's.

A codec that is not here moves ASCII, or is not known: the double-byte
ones whose second byte runs through ASCII (Shift_JIS, GBK, Big5, Johab,
cp949), the ones with states (ISO-2022, HZ, UTF-7), the escape codecs,
UTF-16 and UTF-32, EBCDIC, `idna` and `punycode`.
*/
#[derive(Debug, Clone, Copy, EnumString)]
enum Transparent {
    #[strum(
        serialize = "ascii", serialize = "646", serialize = "ansi_x3.4_1968",
        serialize = "ansi_x3.4_1986", serialize = "ansi_x3_4_1968", serialize = "cp367",
        serialize = "csascii", serialize = "ibm367", serialize = "iso646_us",
        serialize = "iso_646.irv_1991", serialize = "iso_ir_6", serialize = "us",
        serialize = "us_ascii"
    )]
    Ascii,
    #[strum(serialize = "charmap")]
    Charmap,
    #[strum(serialize = "cp1006")]
    Cp1006,
    #[strum(
        serialize = "cp1125", serialize = "1125", serialize = "cp866u", serialize = "ibm1125",
        serialize = "ruscii"
    )]
    Cp1125,
    #[strum(serialize = "cp1250", serialize = "1250", serialize = "windows_1250")]
    Cp1250,
    #[strum(serialize = "cp1251", serialize = "1251", serialize = "windows_1251")]
    Cp1251,
    #[strum(serialize = "cp1252", serialize = "1252", serialize = "windows_1252")]
    Cp1252,
    #[strum(serialize = "cp1253", serialize = "1253", serialize = "windows_1253")]
    Cp1253,
    #[strum(serialize = "cp1254", serialize = "1254", serialize = "windows_1254")]
    Cp1254,
    #[strum(serialize = "cp1255", serialize = "1255", serialize = "windows_1255")]
    Cp1255,
    #[strum(serialize = "cp1256", serialize = "1256", serialize = "windows_1256")]
    Cp1256,
    #[strum(serialize = "cp1257", serialize = "1257", serialize = "windows_1257")]
    Cp1257,
    #[strum(serialize = "cp1258", serialize = "1258", serialize = "windows_1258")]
    Cp1258,
    #[strum(
        serialize = "cp437", serialize = "437", serialize = "cspc8codepage437", serialize = "ibm437"
    )]
    Cp437,
    #[strum(serialize = "cp720")]
    Cp720,
    #[strum(serialize = "cp737")]
    Cp737,
    #[strum(serialize = "cp775", serialize = "775", serialize = "cspc775baltic", serialize = "ibm775")]
    Cp775,
    #[strum(
        serialize = "cp850", serialize = "850", serialize = "cspc850multilingual", serialize = "ibm850"
    )]
    Cp850,
    #[strum(serialize = "cp852", serialize = "852", serialize = "cspcp852", serialize = "ibm852")]
    Cp852,
    #[strum(serialize = "cp855", serialize = "855", serialize = "csibm855", serialize = "ibm855")]
    Cp855,
    #[strum(serialize = "cp856")]
    Cp856,
    #[strum(serialize = "cp857", serialize = "857", serialize = "csibm857", serialize = "ibm857")]
    Cp857,
    #[strum(serialize = "cp858", serialize = "858", serialize = "csibm858", serialize = "ibm858")]
    Cp858,
    #[strum(serialize = "cp860", serialize = "860", serialize = "csibm860", serialize = "ibm860")]
    Cp860,
    #[strum(
        serialize = "cp861", serialize = "861", serialize = "cp_is", serialize = "csibm861",
        serialize = "ibm861"
    )]
    Cp861,
    #[strum(
        serialize = "cp862", serialize = "862", serialize = "cspc862latinhebrew", serialize = "ibm862"
    )]
    Cp862,
    #[strum(serialize = "cp863", serialize = "863", serialize = "csibm863", serialize = "ibm863")]
    Cp863,
    #[strum(serialize = "cp865", serialize = "865", serialize = "csibm865", serialize = "ibm865")]
    Cp865,
    #[strum(serialize = "cp866", serialize = "866", serialize = "csibm866", serialize = "ibm866")]
    Cp866,
    #[strum(
        serialize = "cp869", serialize = "869", serialize = "cp_gr", serialize = "csibm869",
        serialize = "ibm869"
    )]
    Cp869,
    #[strum(serialize = "cp874")]
    Cp874,
    #[strum(
        serialize = "euc_jis_2004", serialize = "euc_jis2004", serialize = "eucjis2004",
        serialize = "jisx0213"
    )]
    EucJis2004,
    #[strum(serialize = "euc_jisx0213", serialize = "eucjisx0213")]
    EucJisx0213,
    #[strum(serialize = "euc_jp", serialize = "eucjp", serialize = "u_jis", serialize = "ujis")]
    EucJp,
    #[strum(
        serialize = "euc_kr", serialize = "euckr", serialize = "korean", serialize = "ks_c_5601",
        serialize = "ks_c_5601_1987", serialize = "ks_x_1001", serialize = "ksc5601",
        serialize = "ksx1001", serialize = "x_mac_korean"
    )]
    EucKr,
    #[strum(
        serialize = "gb2312", serialize = "chinese", serialize = "csiso58gb231280",
        serialize = "euc_cn", serialize = "euccn", serialize = "eucgb2312_cn",
        serialize = "gb2312_1980", serialize = "gb2312_80", serialize = "iso_ir_58",
        serialize = "x_mac_simp_chinese"
    )]
    Gb2312,
    #[strum(
        serialize = "hp_roman8", serialize = "cp1051", serialize = "csHPRoman8", serialize = "ibm1051",
        serialize = "r8", serialize = "roman8"
    )]
    HpRoman8,
    #[strum(serialize = "iso8859_1")]
    Iso8859_1,
    #[strum(
        serialize = "iso8859_10", serialize = "csisolatin6", serialize = "iso_8859_10",
        serialize = "iso_8859_10_1992", serialize = "iso_ir_157", serialize = "l6",
        serialize = "latin6"
    )]
    Iso8859_10,
    #[strum(
        serialize = "iso8859_11", serialize = "iso_8859_11", serialize = "iso_8859_11_2001",
        serialize = "thai"
    )]
    Iso8859_11,
    #[strum(
        serialize = "iso8859_13", serialize = "iso_8859_13", serialize = "l7", serialize = "latin7"
    )]
    Iso8859_13,
    #[strum(
        serialize = "iso8859_14", serialize = "iso_8859_14", serialize = "iso_8859_14_1998",
        serialize = "iso_celtic", serialize = "iso_ir_199", serialize = "l8", serialize = "latin8"
    )]
    Iso8859_14,
    #[strum(
        serialize = "iso8859_15", serialize = "iso_8859_15", serialize = "l9", serialize = "latin9"
    )]
    Iso8859_15,
    #[strum(
        serialize = "iso8859_16", serialize = "iso_8859_16", serialize = "iso_8859_16_2001",
        serialize = "iso_ir_226", serialize = "l10", serialize = "latin10"
    )]
    Iso8859_16,
    #[strum(
        serialize = "iso8859_2", serialize = "csisolatin2", serialize = "iso_8859_2",
        serialize = "iso_8859_2_1987", serialize = "iso_ir_101", serialize = "l2", serialize = "latin2"
    )]
    Iso8859_2,
    #[strum(
        serialize = "iso8859_3", serialize = "csisolatin3", serialize = "iso_8859_3",
        serialize = "iso_8859_3_1988", serialize = "iso_ir_109", serialize = "l3", serialize = "latin3"
    )]
    Iso8859_3,
    #[strum(
        serialize = "iso8859_4", serialize = "csisolatin4", serialize = "iso_8859_4",
        serialize = "iso_8859_4_1988", serialize = "iso_ir_110", serialize = "l4", serialize = "latin4"
    )]
    Iso8859_4,
    #[strum(
        serialize = "iso8859_5", serialize = "csisolatincyrillic", serialize = "cyrillic",
        serialize = "iso_8859_5", serialize = "iso_8859_5_1988", serialize = "iso_ir_144"
    )]
    Iso8859_5,
    #[strum(
        serialize = "iso8859_6", serialize = "arabic", serialize = "asmo_708",
        serialize = "csisolatinarabic", serialize = "ecma_114", serialize = "iso_8859_6",
        serialize = "iso_8859_6_1987", serialize = "iso_ir_127"
    )]
    Iso8859_6,
    #[strum(
        serialize = "iso8859_7", serialize = "csisolatingreek", serialize = "ecma_118",
        serialize = "elot_928", serialize = "greek", serialize = "greek8", serialize = "iso_8859_7",
        serialize = "iso_8859_7_1987", serialize = "iso_ir_126"
    )]
    Iso8859_7,
    #[strum(
        serialize = "iso8859_8", serialize = "csisolatinhebrew", serialize = "hebrew",
        serialize = "iso_8859_8", serialize = "iso_8859_8_1988", serialize = "iso_ir_138"
    )]
    Iso8859_8,
    #[strum(
        serialize = "iso8859_9", serialize = "csisolatin5", serialize = "iso_8859_9",
        serialize = "iso_8859_9_1989", serialize = "iso_ir_148", serialize = "l5", serialize = "latin5"
    )]
    Iso8859_9,
    #[strum(serialize = "koi8_r", serialize = "cskoi8r")]
    Koi8R,
    #[strum(serialize = "koi8_t")]
    Koi8T,
    #[strum(serialize = "koi8_u")]
    Koi8U,
    #[strum(
        serialize = "kz1048", serialize = "kz_1048", serialize = "rk1048", serialize = "strk1048_2002"
    )]
    Kz1048,
    #[strum(
        serialize = "latin_1", serialize = "8859", serialize = "cp819", serialize = "csisolatin1",
        serialize = "ibm819", serialize = "iso8859", serialize = "iso_8859_1",
        serialize = "iso_8859_1_1987", serialize = "iso_ir_100", serialize = "l1", serialize = "latin",
        serialize = "latin1"
    )]
    Latin1,
    #[strum(serialize = "mac_arabic")]
    MacArabic,
    #[strum(serialize = "mac_croatian")]
    MacCroatian,
    #[strum(serialize = "mac_cyrillic", serialize = "maccyrillic")]
    MacCyrillic,
    #[strum(serialize = "mac_farsi")]
    MacFarsi,
    #[strum(serialize = "mac_greek", serialize = "macgreek")]
    MacGreek,
    #[strum(serialize = "mac_iceland", serialize = "maciceland")]
    MacIceland,
    #[strum(
        serialize = "mac_latin2", serialize = "mac_centeuro", serialize = "maccentraleurope",
        serialize = "maclatin2"
    )]
    MacLatin2,
    #[strum(serialize = "mac_roman", serialize = "macintosh", serialize = "macroman")]
    MacRoman,
    #[strum(serialize = "mac_romanian")]
    MacRomanian,
    #[strum(serialize = "mac_turkish", serialize = "macturkish")]
    MacTurkish,
    #[strum(serialize = "palmos")]
    Palmos,
    #[strum(
        serialize = "ptcp154", serialize = "cp154", serialize = "csptcp154",
        serialize = "cyrillic_asian", serialize = "pt154"
    )]
    Ptcp154,
    #[strum(
        serialize = "tis_620", serialize = "iso_ir_166", serialize = "tis620", serialize = "tis_620_0",
        serialize = "tis_620_2529_0", serialize = "tis_620_2529_1"
    )]
    Tis620,
    #[strum(
        serialize = "utf_8", serialize = "cp65001", serialize = "u8", serialize = "utf",
        serialize = "utf8", serialize = "utf8_ucs2", serialize = "utf8_ucs4"
    )]
    Utf8,
    #[strum(serialize = "utf_8_sig")]
    Utf8Sig,
}

/**
The name of the encoding `text` declares, as it is written there, or
`None` where it declares none and is UTF-8 by default.

This is PEP 263 as CPython reads it: the declaration is a comment on the
first line, or on the second when the first holds nothing but a comment
or white space, and it is `coding`, then `:` or `=`, then the name. The
name is not looked up, and not normalised: `utf8`, `UTF-8` and `utf_8`
are one codec to Python.

A text with a NUL in it has no lines that every CPython agrees on (up to
3.10 the rest of the NUL's line is dropped, and a later line moves up
into reach), and this reads the lines as they stand: [`lex`](crate::py::lex)
says of such a text that its bytes are not the program
([`Lexed::transcoded`](crate::Lexed::transcoded)).

```
use minilex::py::coding;

assert_eq!(coding(b"#!/usr/bin/python\n# -*- coding: utf-7 -*-\nimport os\n"), Some(&b"utf-7"[..]));
assert_eq!(coding(b"# vim: set fileencoding=latin-1 :\n"), Some(&b"latin-1"[..]));
assert_eq!(coding(b"import os\n# coding: utf-7\n"), None);
```
*/
pub fn coding(text: &[u8]) -> Option<&[u8]> {
    let text = text.strip_prefix(BOM).unwrap_or(text);
    let end = line_break(text, 0);
    let first = &text[..end];
    if let Some(name) = declared(first) {
        return Some(name);
    }
    // a second line counts only behind a first that is no code
    if !matches!(blank_end(first), None | Some(b'#')) {
        return None;
    }
    let from = match text.get(end..) {
        Some([b'\r', b'\n', ..]) => end + 2,
        Some([_, ..]) => end + 1,
        _ => return None,
    };
    declared(&text[from..line_break(text, from)])
}

/**
Whether Python decodes a source file through the codec `name` without
moving a byte of ASCII: the tokens of its bytes are then the tokens of
the program. `name` is what [`coding`] found, and is looked up as Python
looks it up, so `Latin-1`, `latin_1` and `L1` are one codec, and
`utf-8-unix` is UTF-8.

`false` for a codec that moves ASCII and for a name that is not known:
Python refuses a file that declares a codec it does not have, unless
the program that runs it brought one.

```
use minilex::py::keeps_ascii;

assert!(keeps_ascii(b"utf-8") && keeps_ascii(b"ISO-8859-15") && keeps_ascii(b"cp1252"));
assert!(!keeps_ascii(b"shift_jis") && !keeps_ascii(b"sjis") && !keeps_ascii(b"UTF-7"));
assert!(!keeps_ascii(b"unicode-escape") && !keeps_ascii(b"no-such-codec"));
```
*/
pub fn keeps_ascii(name: &[u8]) -> bool {
    let Some(name) = normalised(name) else { return false };
    // an alias with a `.` in it is looked up with a `_` there as well
    is_built_in(&name) || Transparent::from_str(&name).is_ok() || Transparent::from_str(&name.replace('.', "_")).is_ok()
}

/// Whether the tokenizer reads a file that declares `name` without a
/// codec: UTF-8 and Latin-1 by the spellings it knows itself.
pub(crate) fn built_in(name: &[u8]) -> bool {
    normalised(name).is_some_and(|name| is_built_in(&name))
}

fn is_built_in(normalised: &str) -> bool {
    BUILT_IN.iter().any(|known| {
        normalised.strip_prefix(known).is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
    })
}

/// `name` as Python's codec registry spells it before looking it up:
/// in lower case, with each run of anything but letters, digits and `.`
/// a single `_`, and none at either end. `None` for a name too long to
/// be one.
fn normalised(name: &[u8]) -> Option<String> {
    if name.len() > NAME_MAX {
        return None;
    }
    let mut out = String::with_capacity(name.len());
    let mut gap = false;
    for &c in name {
        if c.is_ascii_alphanumeric() || c == b'.' {
            if gap && !out.is_empty() {
                out.push('_');
            }
            out.push(char::from(c.to_ascii_lowercase()));
            gap = false;
        } else {
            gap = true;
        }
    }
    Some(out)
}

/// The first byte of `line` that is no white space, if it has one.
fn blank_end(line: &[u8]) -> Option<u8> {
    line.iter().copied().find(|c| !matches!(c, b' ' | b'\t' | 0x0c))
}

/// The encoding the one line `line` declares: it has to be a comment,
/// and to hold `coding:` or `coding=` with a name behind it.
fn declared(line: &[u8]) -> Option<&[u8]> {
    if blank_end(line) != Some(b'#') {
        return None;
    }
    memmem::find_iter(line, CODING).find_map(|at| {
        let rest = &line[at + CODING.len()..];
        let [b':' | b'=', rest @ ..] = rest else { return None };
        let rest = &rest[rest.iter().take_while(|c| matches!(c, b' ' | b'\t')).count()..];
        let len = rest.iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')).count();
        (len > 0).then_some(&rest[..len])
    })
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declaration_is_a_comment_on_the_first_two_lines() {
        for (text, want) in [
            ("# coding: utf-8\n", Some("utf-8")),
            ("# -*- coding: latin-1 -*-\nx = 1\n", Some("latin-1")),
            ("#coding=utf_8", Some("utf_8")),
            ("  \t# vim: set fileencoding=iso-8859-15 :\n", Some("iso-8859-15")),
            ("#!/usr/bin/python\n# coding: cp1252\n", Some("cp1252")),
            ("\n# coding: cp1252\n", Some("cp1252")),
            ("#!/usr/bin/python\r\n# coding: cp1252\r\n", Some("cp1252")),
            ("#!/usr/bin/python\r# coding: cp1252\r", Some("cp1252")),
            ("\u{feff}# coding: utf-8\n", Some("utf-8")),
            // the first spelling on the line that has a name
            ("# coding: , coding=ascii, coding: big5\n", Some("ascii")),
            ("# encoding:\tutf-7.x\n", Some("utf-7.x")),
            // not a comment, not in reach, not a declaration
            ("coding = 'utf-7'\n", None),
            ("x = 1 # coding: utf-7\n", None),
            ("import os\n# coding: utf-7\n", None),
            ("#\n#\n# coding: utf-7\n", None),
            ("# coding utf-7\n", None),
            ("# coding : utf-7\n", None),
            ("# coding:\n", None),
            ("# decoding\n", None),
            ("", None),
            ("#", None),
            ("\n", None),
        ] {
            assert_eq!(coding(text.as_bytes()), want.map(str::as_bytes), "{text:?}");
        }
        assert_eq!(coding(b"# coding: \xff\n"), None);
    }

    #[test]
    fn a_codec_keeps_ascii_in_place_or_does_not() {
        for name in [
            "utf-8", "UTF8", "utf_8", "U8", "utf-8-unix", "utf-8-sig", "latin-1", "Latin_1", "L1", "iso-8859-1",
            "iso-latin-1-dos", "ISO_8859-15", "latin9", "cp1252", "windows-1252", "ascii", "US-ASCII",
            "ANSI_X3.4-1968", "koi8-r", "euc-jp", "euc_kr", "mac-roman", "cp437", "IBM437",
        ] {
            assert!(keeps_ascii(name.as_bytes()), "{name}");
        }
        for name in [
            "shift_jis", "sjis", "SHIFT-JIS", "cp932", "gbk", "936", "gb18030", "big5", "big5-hkscs", "cp950",
            "johab", "cp949", "hz", "iso2022_jp", "iso-2022-jp", "utf-7", "u7", "UTF_7", "utf-16", "utf-16-le",
            "utf-32", "unicode_escape", "unicode-escape", "raw_unicode_escape", "idna", "punycode", "cp037",
            "cp500", "rot13", "hex", "base64", "zlib", "mbcs", "undefined", "utf-80", "latin-0", "x", "",
            "..", "-",
        ] {
            assert!(!keeps_ascii(name.as_bytes()), "{name}");
        }
        assert!(!keeps_ascii(&b"a".repeat(1000)) && !keeps_ascii(b"\xff"));
    }
}
