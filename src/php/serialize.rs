// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
PHP's `serialize()` format, read: [`unserialize`] for the value, and
[`is_serialized`] for whether bytes are one and nothing else.

Strings are byte strings with a byte length, as PHP writes them, so this
reads bytes and never text: on text decoded from bytes a declared length
and the cursor stop agreeing at the first character past ASCII.

Read are null, booleans, integers, floats, strings, arrays and objects
with their properties. References (`R:`, `r:`), enumerations (`E:`) and
custom serializations (`C:`) are refused, not skipped: a value that was
not read to its end has not been read.

The input is untrusted. Nothing in it can make the reader panic, nest
deeper than a fixed bound, or allocate for what it has not read: memory
is taken for the values as they come, and a count the input declares
reserves none.
*/

use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::str;

/// How deep arrays and objects may nest.
const MAX_DEPTH: usize = 256;

/// A PHP value, unserialized.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Vec<u8>),
    /// Key and value pairs, in order; a key is a [`Value::Int`] or a
    /// [`Value::Str`].
    Array(Vec<(Value, Value)>),
    /// An object: its class, and its properties as an array has its
    /// pairs. A private or protected property's name carries PHP's NUL
    /// bytes around its class or `*`.
    Object { class: Vec<u8>, props: Vec<(Value, Value)> },
}

/// Why a value could not be read: where, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed(pub usize);

/// What the reader makes of each value it has read: the value, or
/// nothing at all when only the format is being checked.
trait Shape: Sized {
    fn null() -> Self;
    fn bool(value: bool) -> Self;
    fn int(value: i64) -> Self;
    fn float(value: f64) -> Self;
    fn string(bytes: &[u8]) -> Self;
    fn array(pairs: Vec<(Self, Self)>) -> Self;
    fn object(class: &[u8], props: Vec<(Self, Self)>) -> Self;
}

/// A cursor over the serialized bytes.
struct Reader<'a> {
    input: &'a [u8],
    at: usize,
}

/**
The value serialized in `input`, which must hold that and nothing else
but white space after it.

```
use minilex::php::serialize::{Value, unserialize};

let value = unserialize(br#"a:2:{i:0;s:9:"hello.php";s:1:"n";i:-42;}"#).unwrap();
assert_eq!(value.string_values().unwrap(), ["hello.php"]);
assert_eq!(value.get(b"n"), Some(&Value::Int(-42)));
assert!(unserialize(b"i:1;trailing").is_err());
```
*/
pub fn unserialize(input: &[u8]) -> Result<Value, Malformed> {
    read(input)
}

/**
Whether the whole of `input` is one well-formed serialized value, white
space after it aside. Nothing is built: this costs a pass and no memory.

Reading to the end is the entire test. A check of how the bytes begin
hands whoever writes them an exemption four characters long (`a:1:{` in
front of anything); a value that parses has accounted for every byte as
a string of declared length or a typed scalar, so a PHP tag inside it is
a string's content and can be nothing else.
*/
pub fn is_serialized(input: &[u8]) -> bool {
    read::<()>(input).is_ok()
}

fn read<S: Shape>(input: &[u8]) -> Result<S, Malformed> {
    let mut reader = Reader { input, at: 0 };
    let value: S = reader.value(0)?;
    match input[reader.at..].iter().all(u8::is_ascii_whitespace) {
        true => Ok(value),
        false => Err(Malformed(reader.at)),
    }
}

impl Value {
    /// The string's bytes, if this is one.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The string, lossily as UTF-8, if this is one.
    pub fn to_str_lossy(&self) -> Option<String> {
        self.as_bytes().map(|s| String::from_utf8_lossy(s).into_owned())
    }

    /// The pairs of an array or the properties of an object, in order.
    pub fn pairs(&self) -> Option<&[(Value, Value)]> {
        match self {
            Value::Array(pairs) | Value::Object { props: pairs, .. } => Some(pairs),
            _ => None,
        }
    }

    /// The value under the string key `key` of an array or an object.
    pub fn get(&self, key: &[u8]) -> Option<&Value> {
        self.pairs()?.iter().find(|(k, _)| k.as_bytes() == Some(key)).map(|(_, v)| v)
    }

    /// The string values of an array, in order; `None` if this is not an
    /// array.
    pub fn string_values(&self) -> Option<Vec<String>> {
        match self {
            Value::Array(pairs) => Some(pairs.iter().filter_map(|(_, v)| v.to_str_lossy()).collect()),
            _ => None,
        }
    }

    /// The string keys of an array, in order; `None` if this is not an
    /// array.
    pub fn string_keys(&self) -> Option<Vec<String>> {
        match self {
            Value::Array(pairs) => Some(pairs.iter().filter_map(|(k, _)| k.to_str_lossy()).collect()),
            _ => None,
        }
    }
}

impl Shape for Value {
    fn null() -> Self {
        Value::Null
    }

    fn bool(value: bool) -> Self {
        Value::Bool(value)
    }

    fn int(value: i64) -> Self {
        Value::Int(value)
    }

    fn float(value: f64) -> Self {
        Value::Float(value)
    }

    fn string(bytes: &[u8]) -> Self {
        Value::Str(bytes.to_vec())
    }

    fn array(pairs: Vec<(Self, Self)>) -> Self {
        Value::Array(pairs)
    }

    fn object(class: &[u8], props: Vec<(Self, Self)>) -> Self {
        Value::Object { class: class.to_vec(), props }
    }
}

/// The format alone: every value is nothing, and a list of nothings
/// takes no memory.
impl Shape for () {
    fn null() {}

    fn bool(_: bool) {}

    fn int(_: i64) {}

    fn float(_: f64) {}

    fn string(_: &[u8]) {}

    fn array(_: Vec<((), ())>) {}

    fn object(_: &[u8], _: Vec<((), ())>) {}
}

impl<'a> Reader<'a> {
    fn value<S: Shape>(&mut self, depth: usize) -> Result<S, Malformed> {
        let start: usize = self.at;
        match self.next()? {
            b'N' => {
                self.expect(b';')?;
                Ok(S::null())
            }
            b'b' => {
                self.expect(b':')?;
                match self.text_until(b';')? {
                    "0" => Ok(S::bool(false)),
                    "1" => Ok(S::bool(true)),
                    _ => Err(Malformed(start)),
                }
            }
            b'i' => {
                self.expect(b':')?;
                let text: &str = self.text_until(b';')?;
                Ok(S::int(text.parse().map_err(|_| Malformed(start))?))
            }
            b'd' => {
                self.expect(b':')?;
                let text: &str = self.text_until(b';')?;
                let float: f64 = match text {
                    "INF" => f64::INFINITY,
                    "-INF" => f64::NEG_INFINITY,
                    "NAN" => f64::NAN,
                    // digits as PHP writes them: Rust's own words for infinity are not among them
                    _ if text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'E' | b'e')) => {
                        text.parse().map_err(|_| Malformed(start))?
                    }
                    _ => return Err(Malformed(start)),
                };
                Ok(S::float(float))
            }
            b's' => {
                self.expect(b':')?;
                let bytes: &[u8] = self.counted(start)?;
                self.expect(b';')?;
                Ok(S::string(bytes))
            }
            b'a' if depth < MAX_DEPTH => {
                self.expect(b':')?;
                Ok(S::array(self.pairs(depth)?))
            }
            b'O' if depth < MAX_DEPTH => {
                self.expect(b':')?;
                let class: &[u8] = self.counted(start)?;
                self.expect(b':')?;
                Ok(S::object(class, self.pairs(depth)?))
            }
            _ => Err(Malformed(start)),
        }
    }

    /// `<count>:{` and that many pairs of key and value, then `}`: an
    /// array's elements or an object's properties.
    fn pairs<S: Shape>(&mut self, depth: usize) -> Result<Vec<(S, S)>, Malformed> {
        let count: usize = self.len_until(b':')?;
        self.expect(b'{')?;
        /* nothing is reserved for the count: a pair of values is many
           times the six bytes its shortest spelling takes, so room for
           as many pairs as the rest of the input could spell is sixteen
           times the input, at every level of the nesting again */
        let mut pairs: Vec<(S, S)> = Vec::new();
        for _ in 0..count {
            // a key is an integer or a string, and nothing else
            if !matches!(self.input.get(self.at), Some(b'i' | b's')) {
                return Err(Malformed(self.at));
            }
            let key: S = self.value(depth + 1)?;
            let value: S = self.value(depth + 1)?;
            pairs.push((key, value));
        }
        self.expect(b'}')?;
        Ok(pairs)
    }

    /// `<length>:"` and that many bytes, then `"`: a string's bytes or a
    /// class's name. `start` is where the value they belong to starts.
    fn counted(&mut self, start: usize) -> Result<&'a [u8], Malformed> {
        let len: usize = self.len_until(b':')?;
        self.expect(b'"')?;
        let end: usize =
            self.at.checked_add(len).filter(|&end| end <= self.input.len()).ok_or(Malformed(start))?;
        let bytes: &[u8] = &self.input[self.at..end];
        self.at = end;
        self.expect(b'"')?;
        Ok(bytes)
    }

    fn next(&mut self) -> Result<u8, Malformed> {
        let byte: u8 = *self.input.get(self.at).ok_or(Malformed(self.at))?;
        self.at += 1;
        Ok(byte)
    }

    fn expect(&mut self, byte: u8) -> Result<(), Malformed> {
        match self.next()? == byte {
            true => Ok(()),
            false => Err(Malformed(self.at - 1)),
        }
    }

    /// The text up to `end`, which is consumed too.
    fn text_until(&mut self, end: u8) -> Result<&'a str, Malformed> {
        let start: usize = self.at;
        let len: usize = self.input[start..].iter().position(|&b| b == end).ok_or(Malformed(start))?;
        self.at = start + len + 1;
        str::from_utf8(&self.input[start..start + len]).map_err(|_| Malformed(start))
    }

    /// A length or a count: digits only, as PHP writes them.
    fn len_until(&mut self, end: u8) -> Result<usize, Malformed> {
        let start: usize = self.at;
        let text: &str = self.text_until(end)?;
        match !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
            true => text.parse().map_err(|_| Malformed(start)),
            false => Err(Malformed(start)),
        }
    }
}

impl Display for Malformed {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "not a serialized PHP value (at byte {})", self.0)
    }
}

impl Error for Malformed {}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrays_of_strings() {
        // the length counts bytes: é is two
        let raw = r#"a:3:{i:0;s:19:"akismet/akismet.php";i:1;s:9:"hello.php";i:2;s:11:"café/x.php";}"#;
        let value = unserialize(raw.as_bytes()).unwrap();
        assert_eq!(value.string_values().unwrap(), ["akismet/akismet.php", "hello.php", "café/x.php"]);
        assert_eq!(unserialize(b"a:0:{}").unwrap().string_values().unwrap(), Vec::<String>::new());
        let raw = br#"a:2:{s:19:"akismet/akismet.php";i:1700000000;s:9:"hello.php";i:1700000001;}"#;
        let value = unserialize(raw).unwrap();
        assert_eq!(value.string_keys().unwrap(), ["akismet/akismet.php", "hello.php"]);
        assert_eq!(value.get(b"hello.php"), Some(&Value::Int(1_700_000_001)));
        assert_eq!(value.get(b"absent"), None);
    }

    #[test]
    fn scalars() {
        assert_eq!(unserialize(b"N;").unwrap(), Value::Null);
        assert_eq!(unserialize(b"b:1;").unwrap(), Value::Bool(true));
        assert_eq!(unserialize(b"i:-42;").unwrap(), Value::Int(-42));
        assert_eq!(unserialize(b"d:0.5;").unwrap(), Value::Float(0.5));
        assert_eq!(unserialize(b"d:1.0E+25;").unwrap(), Value::Float(1.0e25));
        assert_eq!(unserialize(b"d:-INF;").unwrap(), Value::Float(f64::NEG_INFINITY));
        assert!(matches!(unserialize(b"d:NAN;"), Ok(Value::Float(f)) if f.is_nan()));
        // a string holding the delimiters, and the byte length counting bytes
        assert_eq!(unserialize(br#"s:5:"a";b"";"#).unwrap(), Value::Str(br#"a";b""#.to_vec()));
        assert_eq!(unserialize(b"s:0:\"\";\n").unwrap(), Value::Str(Vec::new()));
        assert_eq!(unserialize(b"s:2:\"\xff\xfe\";").unwrap().as_bytes(), Some(&b"\xff\xfe"[..]));
        assert_eq!(unserialize(b"i:1;").unwrap().string_values(), None);
        assert_eq!(unserialize(b"i:1;").unwrap().pairs(), None);
    }

    #[test]
    fn objects() {
        let raw = b"O:8:\"stdClass\":2:{s:1:\"a\";i:1;s:4:\"\0*\0b\";a:1:{i:0;N;}}";
        let value = unserialize(raw).unwrap();
        let Value::Object { class, props } = &value else { panic!("{value:?}") };
        assert_eq!((class.as_slice(), props.len()), (&b"stdClass"[..], 2));
        assert_eq!(value.get(b"a"), Some(&Value::Int(1)));
        assert_eq!(value.get(b"\0*\0b").and_then(Value::pairs).map(<[_]>::len), Some(1));
        assert_eq!(value.string_values(), None, "an object is no array");
        assert!(is_serialized(raw));
    }

    #[test]
    fn malformed() {
        for bad in [
            &b""[..],
            b"s:5:\"abc\";",
            b"s:-1:\"\";",
            b"s:99999999999999999999:\"\";",
            b"a:2:{i:0;s:1:\"x\";}",
            b"a:1:{a:0:{}i:1;}",
            b"a:1:{N;i:1;}",
            b"O:8:\"stdClass\":0:{",
            b"O:99:\"stdClass\":0:{}",
            b"b:2;",
            b"b:;",
            b"i;",
            b"i:;",
            b"i:1e5;",
            b"i:99999999999999999999;",
            b"d:inf;",
            b"d:nan;",
            b"d:;",
            b"i:1;x",
            b"i:1",
            b"R:1;",
            b"E:7:\"Foo:Bar\";",
            b"C:3:\"Foo\":0:{}",
            b" i:1;",
        ] {
            assert!(unserialize(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
            assert!(!is_serialized(bad), "{:?}", String::from_utf8_lossy(bad));
        }
        assert_eq!(unserialize(b"i:1;x"), Err(Malformed(4)));
        assert_eq!(Malformed(4).to_string(), "not a serialized PHP value (at byte 4)");
    }

    /// Nesting is bounded, and a declared count reserves nothing the
    /// input cannot fill.
    #[test]
    fn hostile_input_costs_nothing() {
        let nested = |depth: usize| -> Vec<u8> {
            [b"a:1:{i:0;".repeat(depth), b"N;".to_vec(), b"}".repeat(depth)].concat()
        };
        assert!(is_serialized(&nested(MAX_DEPTH)));
        assert!(unserialize(&nested(MAX_DEPTH)).is_ok());
        assert!(!is_serialized(&nested(MAX_DEPTH + 1)));
        assert!(unserialize(&nested(MAX_DEPTH + 1)).is_err());
        assert!(unserialize(b"a:4000000000:{}").is_err());
        /* a count far past what follows, at every level: read in the
           megabytes it is long, where room for the count at each level
           came to gigabytes */
        let greedy = [b"a:999999999:{i:0;".repeat(MAX_DEPTH - 1), b"a:999999999:{".to_vec(), vec![b'x'; 1 << 20]];
        assert!(unserialize(&greedy.concat()).is_err());
        assert!(!is_serialized(b"a:18446744073709551615:{}"));
        assert!(!is_serialized(b"s:18446744073709551615:\"\";"));
        // a length that lands inside a character is bytes all the same
        assert!(!is_serialized("s:1:\"\u{e9}\";".as_bytes()));
        assert!(is_serialized("s:2:\"\u{e9}\";".as_bytes()));
    }

    /// The whole of the input, and nothing in front of it: a prefix that
    /// looks serialized vouches for nothing behind it.
    #[test]
    fn is_serialized_reads_to_the_end() {
        assert!(is_serialized(b"a:1:{i:0;s:21:\"<?php eval($_POST[1])\";}\r\n \t"));
        assert!(!is_serialized(b"a:1:{i:0;s:1:\"x\";}<?php eval($_POST[1]);"));
        assert!(!is_serialized(b"a:1:{<?php eval($_POST[1]);"));
        assert!(!is_serialized(b"hello.php"));
    }
}
