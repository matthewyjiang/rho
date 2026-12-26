//! How large a value is as JSON, without writing it.
//!
//! Writing a large request twice to learn its size would double the time that
//! encoding holds an async worker, nearly all of which goes to escaping
//! strings byte by byte. Looking for the escapes alone is many times faster.

use std::fmt::{self, Display};

use serde::{ser, Serialize, Serializer};

/// A size that `value` does not exceed as compact JSON. Strings, which are
/// nearly all of a request, count exactly; numbers and punctuation count a few
/// bytes high.
pub(super) fn json_size(value: &(impl Serialize + ?Sized)) -> serde_json::Result<usize> {
    let mut size = JsonSize(0);
    value.serialize(&mut size)?;
    Ok(size.0)
}

struct JsonSize(usize);

/// The bytes of `text` between its quotes, with serde_json's escapes.
fn escaped_len(text: &str) -> usize {
    let (words, rest) = text.as_bytes().as_chunks::<8>();
    text.len() + words.iter().map(word_escapes).sum::<usize>() + escapes(rest)
}

/// [`escapes`] of eight bytes, tested together as one integer: release builds
/// optimize for size and vectorize no loop.
fn word_escapes(bytes: &[u8; 8]) -> usize {
    const HIGH: u64 = repeat(0x80);
    let word = u64::from_ne_bytes(*bytes);
    let ascii = word & !HIGH;
    // Each sum sets the high bit of its byte unless the byte is of the named
    // kind, and never carries into the next byte.
    let is_not = |byte| (ascii ^ repeat(byte)) + repeat(0x7f);
    let not_control = ascii + repeat(0x80 - 0x20);
    let plain = (not_control & is_not(b'"') & is_not(b'\\')) | word;
    let to_escape = !plain & HIGH;
    if to_escape == 0 {
        return 0;
    }
    if (not_control | word | !is_not(b'\n')) & HIGH == HIGH {
        // Quotes, backslashes and newlines each take a backslash.
        return to_escape.count_ones() as usize;
    }
    escapes(bytes)
}

const fn repeat(byte: u8) -> u64 {
    u64::from_ne_bytes([byte; 8])
}

/// The bytes that escapes add to `bytes`.
fn escapes(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .map(|byte| match byte {
            b'"' | b'\\' | 0x08 | b'\t' | b'\n' | 0x0c | b'\r' => r"\".len(),
            0..0x20 => r"\u001".len(),
            _ => 0,
        })
        .sum()
}

impl JsonSize {
    fn add(&mut self, bytes: usize) -> serde_json::Result<()> {
        self.0 += bytes;
        Ok(())
    }

    fn string(&mut self, text: &str) -> serde_json::Result<()> {
        self.add(escaped_len(text) + r#""""#.len())
    }

    /// An element and the comma after it.
    fn element(&mut self, value: &(impl Serialize + ?Sized)) -> serde_json::Result<()> {
        value.serialize(&mut *self)?;
        self.add(",".len())
    }

    fn field(&mut self, key: &str, value: &(impl Serialize + ?Sized)) -> serde_json::Result<()> {
        self.string(key)?;
        self.add(":".len())?;
        self.element(value)
    }

    /// The brackets of an array or object.
    fn container(&mut self) -> serde_json::Result<&mut Self> {
        self.add("[]".len())?;
        Ok(self)
    }

    /// The object that names an enum variant around its content.
    fn variant(&mut self, name: &str) -> serde_json::Result<()> {
        self.string(name)?;
        self.add("{:}".len())
    }
}

impl fmt::Write for JsonSize {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0 += escaped_len(text);
        Ok(())
    }
}

/// Scalars that take at most `$bytes`.
macro_rules! at_most {
    ($($method:ident($type:ty) = $bytes:expr;)*) => {
        $(fn $method(self, _: $type) -> Result<(), Self::Error> {
            self.add($bytes)
        })*
    };
}

impl<'a> Serializer for &'a mut JsonSize {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = &'a mut JsonSize;
    type SerializeTuple = &'a mut JsonSize;
    type SerializeTupleStruct = &'a mut JsonSize;
    type SerializeTupleVariant = &'a mut JsonSize;
    type SerializeMap = &'a mut JsonSize;
    type SerializeStruct = &'a mut JsonSize;
    type SerializeStructVariant = &'a mut JsonSize;

    at_most! {
        serialize_bool(bool) = "false".len();
        serialize_i8(i8) = "-128".len();
        serialize_i16(i16) = "-32768".len();
        serialize_i32(i32) = "-2147483648".len();
        serialize_i64(i64) = "-9223372036854775808".len();
        serialize_i128(i128) = 40;
        serialize_u8(u8) = "255".len();
        serialize_u16(u16) = "65535".len();
        serialize_u32(u32) = "4294967295".len();
        serialize_u64(u64) = "18446744073709551615".len();
        serialize_u128(u128) = 39;
        serialize_f32(f32) = 24;
        serialize_f64(f64) = 24;
        serialize_unit_struct(&'static str) = "null".len();
    }

    fn serialize_char(self, value: char) -> serde_json::Result<()> {
        self.string(value.encode_utf8(&mut [0; 4]))
    }

    fn serialize_str(self, value: &str) -> serde_json::Result<()> {
        self.string(value)
    }

    fn collect_str<T: Display + ?Sized>(self, value: &T) -> serde_json::Result<()> {
        fmt::write(self, format_args!("{value}")).map_err(ser::Error::custom)?;
        self.add(r#""""#.len())
    }

    fn serialize_bytes(self, value: &[u8]) -> serde_json::Result<()> {
        self.add("[]".len() + value.len() * "255,".len())
    }

    fn serialize_none(self) -> serde_json::Result<()> {
        self.serialize_unit()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> serde_json::Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> serde_json::Result<()> {
        self.add("null".len())
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> serde_json::Result<()> {
        self.string(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> serde_json::Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> serde_json::Result<()> {
        self.variant(variant)?;
        value.serialize(self)
    }

    fn serialize_seq(self, _: Option<usize>) -> serde_json::Result<Self> {
        self.container()
    }

    fn serialize_tuple(self, _: usize) -> serde_json::Result<Self> {
        self.container()
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> serde_json::Result<Self> {
        self.container()
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> serde_json::Result<Self> {
        self.variant(variant)?;
        self.container()
    }

    fn serialize_map(self, _: Option<usize>) -> serde_json::Result<Self> {
        self.container()
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> serde_json::Result<Self> {
        self.container()
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> serde_json::Result<Self> {
        self.variant(variant)?;
        self.container()
    }
}

macro_rules! elements {
    ($($trait:ident::$method:ident,)*) => {
        $(impl ser::$trait for &mut JsonSize {
            type Ok = ();
            type Error = serde_json::Error;

            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> serde_json::Result<()> {
                self.element(value)
            }

            fn end(self) -> serde_json::Result<()> {
                Ok(())
            }
        })*
    };
}

elements! {
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field,
}

macro_rules! fields {
    ($($trait:ident,)*) => {
        $(impl ser::$trait for &mut JsonSize {
            type Ok = ();
            type Error = serde_json::Error;

            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                key: &'static str,
                value: &T,
            ) -> serde_json::Result<()> {
                self.field(key, value)
            }

            fn end(self) -> serde_json::Result<()> {
                Ok(())
            }
        })*
    };
}

fields! {
    SerializeStruct,
    SerializeStructVariant,
}

impl ser::SerializeMap for &mut JsonSize {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> serde_json::Result<()> {
        key.serialize(&mut **self)?;
        // The colon, and the quotes of a key that is not a string.
        self.add(r#""":"#.len())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> serde_json::Result<()> {
        self.element(value)
    }

    fn end(self) -> serde_json::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "json_size_tests.rs"]
mod tests;
