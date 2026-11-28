//! JSON as serde_json reads and writes it, without serde_json's text machinery: the client's codec on the web.
//!
//! serde_json formats its error messages when it makes them (`invalid type: floating point `1.5`, expected u32 at
//! line 1 column 3`), so every program using it carries a float printer and its tables, Rust's string escaping and
//! line/column counting, whether or not an error ever happens; no feature turns that off. This codec writes and reads
//! the same text with the same rules, with plain errors:
//!
//! * **Writing**: compact, as `serde_json::to_string`: strings escaped as serde_json does (`"`, `\`, and control
//!   characters only, `\u00XX` in lowercase hex); integers exactly (128-bit too); floats in serde_json's notation
//!   (`1.0`, `0.00001`, `1e-6`, `1e+16`; an `f32` with its own shortest digits and range), from JS's own shortest
//!   digits (`String(n)`, through `port::number_to_string`), `null` when not finite; map keys as strings (numbers and
//!   `bool`s quoted), others an error.
//! * **Reading**: serde_json's number rules (an integer is `u64`, or `i64` when negative, `-0` and anything beyond
//!   those a float; `1.0` is a float, not an integer; floats through JS's `Number`, an infinite one an error),
//!   borrowed strings where nothing is escaped, `\u` surrogate pairs (a lone one an error), quoted numbers and
//!   `bool`s as map keys, enums as `"Variant"` or `{"Variant": ..}`, a depth limit of 128, and nothing but
//!   whitespace after the value.
//! * **Errors** are a message (syntax errors with their line and column): `invalid type: string "x", expected u32`.
//!   A value in one is written as JSON writes it (a float as JS does), never through `Debug` or Rust's float
//!   formatting.
//! * serde_json's `RawValue` protocol (the `raw_value` feature): a value kept as its text (`ErrorDetails`).
//! * Unlike serde_json, a struct is read from an object only, not also from an array of its fields (which serde_json
//!   accepts but never writes).
//!
//! Natively the client uses serde_json itself; tests/json.rs checks the two give the same text and values.
use serde::{de, ser, Serialize};
use std::fmt;

/// What went wrong reading or writing JSON
#[derive(Clone, PartialEq, Eq)]
pub struct Error(String);
impl Error {
    fn new(m: &str) -> Error { Error(m.to_string()) }
}
impl fmt::Display for Error { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.0) } }
// (by hand: a derived Debug would escape the message, Rust's string escaping and its tables)
impl fmt::Debug for Error { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("json::Error(")?; f.write_str(&self.0)?; f.write_str(")") } }
impl std::error::Error for Error {}

impl ser::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Error { Error(msg.to_string()) }
}
// serde's defaults format the unexpected value with `Display` (a float through Rust's float printer, a string through
// `Debug`): these write it as JSON would
impl de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Error { Error(msg.to_string()) }
    fn invalid_type(unexp: de::Unexpected<'_>, exp: &dyn de::Expected) -> Error { Error::expected("invalid type: ", unexp, exp) }
    fn invalid_value(unexp: de::Unexpected<'_>, exp: &dyn de::Expected) -> Error { Error::expected("invalid value: ", unexp, exp) }
    fn invalid_length(len: usize, exp: &dyn de::Expected) -> Error {
        let mut m = String::from("invalid length ");
        push_u64(&mut m, len as u64);
        m.push_str(", expected ");
        m.push_str(&exp.to_string());
        Error(m)
    }
    fn unknown_variant(variant: &str, expected: &'static [&'static str]) -> Error { Error::unknown("unknown variant `", variant, expected) }
    fn unknown_field(field: &str, expected: &'static [&'static str]) -> Error { Error::unknown("unknown field `", field, expected) }
    fn missing_field(field: &'static str) -> Error { Error::field("missing field `", field) }
    fn duplicate_field(field: &'static str) -> Error { Error::field("duplicate field `", field) }
}
impl Error {
    fn field(what: &str, field: &str) -> Error {
        let mut m = String::from(what);
        m.push_str(field);
        m.push('`');
        Error(m)
    }
    fn expected(what: &str, unexp: de::Unexpected<'_>, exp: &dyn de::Expected) -> Error {
        use de::Unexpected as U;
        let mut m = String::from(what);
        match unexp {
            U::Bool(b) => { m.push_str("boolean `"); m.push_str(if b { "true" } else { "false" }); m.push('`') }
            U::Unsigned(n) => { m.push_str("integer `"); push_u64(&mut m, n); m.push('`') }
            U::Signed(n) => { m.push_str("integer `"); push_i64(&mut m, n); m.push('`') }
            // (JS's text for it: serde_json's notation would bring its float layout into every program)
            U::Float(x) => { m.push_str("floating point `"); m.push_str(&port::number_to_string(x)); m.push('`') }
            U::Char(c) => { m.push_str("character "); push_str(&mut m, c.encode_utf8(&mut [0; 4])) }
            U::Str(s) => { m.push_str("string "); push_str(&mut m, s) }
            U::Bytes(_) => m.push_str("byte array"),
            U::Unit => m.push_str("null"),
            U::Option => m.push_str("Option value"),
            U::NewtypeStruct => m.push_str("newtype struct"),
            U::Seq => m.push_str("sequence"),
            U::Map => m.push_str("map"),
            U::Enum => m.push_str("enum"),
            U::UnitVariant => m.push_str("unit variant"),
            U::NewtypeVariant => m.push_str("newtype variant"),
            U::TupleVariant => m.push_str("tuple variant"),
            U::StructVariant => m.push_str("struct variant"),
            U::Other(s) => m.push_str(s),
        }
        m.push_str(", expected ");
        m.push_str(&exp.to_string());
        Error(m)
    }
    fn unknown(what: &str, name: &str, expected: &'static [&'static str]) -> Error {
        let mut m = String::from(what);
        m.push_str(name);
        m.push('`');
        if expected.is_empty() { m.push_str(", there are none") } else {
            m.push_str(", expected ");
            if expected.len() > 1 { m.push_str("one of ") }
            for (i, e) in expected.iter().enumerate() {
                if i > 0 { m.push_str(", ") }
                m.push('`');
                m.push_str(e);
                m.push('`');
            }
        }
        Error(m)
    }
}

type R<T> = Result<T, Error>;

// ---------------------------------------------------------------- writing

/// `value` as compact JSON, as `serde_json::to_string` writes it
pub fn to_string<T: ?Sized + Serialize>(value: &T) -> R<String> {
    let mut out = String::new();
    value.serialize(&mut Writer { out: &mut out, raw: false })?;
    Ok(out)
}

fn push_u64(out: &mut String, mut n: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 { break }
    }
    // (ASCII digits)
    out.push_str(unsafe { std::str::from_utf8_unchecked(&buf[i..]) })
}
fn push_i64(out: &mut String, n: i64) {
    if n < 0 { out.push('-') }
    push_u64(out, n.unsigned_abs())
}
fn push_u128(out: &mut String, n: u128) {
    const E19: u128 = 10_000_000_000_000_000_000;
    if n <= u64::MAX as u128 { return push_u64(out, n as u64) }
    // the high digits, then the low 19 zero-padded
    push_u128(out, n / E19);
    let low = (n % E19) as u64;
    let mut digits = String::new();
    push_u64(&mut digits, low);
    for _ in digits.len()..19 { out.push('0') }
    out.push_str(&digits)
}
fn push_i128(out: &mut String, n: i128) {
    if n < 0 { out.push('-') }
    push_u128(out, n.unsigned_abs())
}

/// a finite, non-zero magnitude's shortest round-trip digits (no leading or trailing zeros) and the position of the
/// decimal point among them: the value is 0.`digits` × 10^`point`. From JS's `String(n)`, whose digits are the
/// shortest that read back as `n` (the closest to it when several are), as Rust's and serde_json's are.
fn shortest(x: f64) -> (Vec<u8>, i32) {
    let s = port::number_to_string(x);
    let s = s.as_bytes();
    let (mant, exp) = match s.iter().position(|&c| c == b'e') {
        Some(i) => (&s[..i], parse_exp(&s[i + 1..])),
        None => (s, 0),
    };
    let mut digits = Vec::with_capacity(mant.len());
    let mut point = None;
    for &c in mant {
        if c == b'.' { point = Some(digits.len() as i32) } else { digits.push(c) }
    }
    let mut point = point.unwrap_or(digits.len() as i32) + exp;
    let lead = digits.iter().take_while(|&&c| c == b'0').count();
    digits.drain(..lead);
    point -= lead as i32;
    while digits.last() == Some(&b'0') { digits.pop(); }
    (digits, point)
}
/// `+21`, `-7`
fn parse_exp(s: &[u8]) -> i32 {
    let (neg, d) = match s.first() { Some(b'-') => (true, &s[1..]), Some(b'+') => (false, &s[1..]), _ => (false, s) };
    let n = d.iter().fold(0i32, |n, &c| n * 10 + (c - b'0') as i32);
    if neg { -n } else { n }
}
/// serde_json's notation for 0.`digits` × 10^`point`: positional for decimal exponents in `fixed` (an integer with
/// `.0`), else `d.ddde+X` / `de-X`. (zmij's: -5 to 15 for an `f64`, -6 to 12 for an `f32`)
fn push_digits(out: &mut String, neg: bool, d: &[u8], point: i32, fixed: (i32, i32)) {
    let digit = |out: &mut String, c: u8| out.push(c as char);
    if neg { out.push('-') }
    let e = point - 1;
    let len = d.len() as i32;
    if fixed.0 <= e && e <= fixed.1 {
        if point <= 0 {
            out.push_str("0.");
            for _ in point..0 { out.push('0') }
            for &c in d { digit(out, c) }
        } else if point >= len {
            for &c in d { digit(out, c) }
            for _ in len..point { out.push('0') }
            out.push_str(".0");
        } else {
            for &c in &d[..point as usize] { digit(out, c) }
            out.push('.');
            for &c in &d[point as usize..] { digit(out, c) }
        }
    } else {
        digit(out, d[0]);
        if d.len() > 1 {
            out.push('.');
            for &c in &d[1..] { digit(out, c) }
        }
        out.push('e');
        out.push(if e < 0 { '-' } else { '+' });
        push_u64(out, e.unsigned_abs() as u64);
    }
}
/// an `f64` as serde_json writes it (`null` when not finite)
fn push_f64(out: &mut String, x: f64) {
    if !x.is_finite() { return out.push_str("null") }
    if x == 0.0 { return out.push_str(if x.is_sign_negative() { "-0.0" } else { "0.0" }) }
    let (d, point) = shortest(x.abs());
    push_digits(out, x < 0.0, &d, point, (-5, 15))
}
/// an `f32` as serde_json writes it: the shortest digits that read back as the same `f32`
fn push_f32(out: &mut String, x: f32) {
    if !x.is_finite() { return out.push_str("null") }
    if x == 0.0 { return out.push_str(if x.is_sign_negative() { "-0.0" } else { "0.0" }) }
    let a = x.abs();
    let (d, point) = shortest(a as f64);
    // the f64's digits, cut to p digits (rounded the nearer way first), until one reads back as the f32
    let reads_back = |c: &[u8], point: i32| {
        let mut t = String::from("0.");
        for &b in c { t.push(b as char) }
        t.push('e');
        push_i64(&mut t, point as i64);
        port::string_to_number(&t) as f32 == a
    };
    for p in 1..d.len() {
        let down = d[..p].to_vec();
        let mut up = down.clone();
        let mut up_point = point;
        // + 1 in the last place, carrying (99 → 100)
        let mut i = p;
        loop {
            if i == 0 { up.insert(0, b'1'); up_point += 1; break }
            i -= 1;
            if up[i] == b'9' { up[i] = b'0' } else { up[i] += 1; break }
        }
        while up.last() == Some(&b'0') { up.pop(); }
        let mut down = down;
        while down.last() == Some(&b'0') { down.pop(); }
        // the nearer first; on a tie (the digits end in that 5) the even one, as serde_json picks
        let up_first = d[p] > b'5' || (d[p] == b'5' && (p + 1 < d.len() || (d[p - 1] - b'0') % 2 == 1));
        let tries = if up_first { [(&up, up_point), (&down, point)] } else { [(&down, point), (&up, up_point)] };
        for (c, pt) in tries {
            if !c.is_empty() && reads_back(c, pt) { return push_digits(out, x < 0.0, c, pt, F32_FIXED) }
        }
    }
    push_digits(out, x < 0.0, &d, point, F32_FIXED)
}
const F32_FIXED: (i32, i32) = (-6, 12);

const HEX: &[u8; 16] = b"0123456789abcdef";
/// a string, quoted and escaped as serde_json does
fn push_str(out: &mut String, s: &str) {
    out.push('"');
    let b = s.as_bytes();
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        let esc = match c {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            8 => "\\b",
            12 => "\\f",
            0..=0x1f => "",
            _ => continue,
        };
        out.push_str(sub(b, start, i));
        if esc.is_empty() {
            out.push_str("\\u00");
            out.push(HEX[(c >> 4) as usize] as char);
            out.push(HEX[(c & 15) as usize] as char);
        } else {
            out.push_str(esc)
        }
        start = i + 1;
    }
    out.push_str(sub(b, start, b.len()));
    out.push('"');
}
/// `s[a..b]` of a `str`'s bytes where both ends are at ASCII characters (or the ends), so on character boundaries
/// (`&str` slicing would bring in its panic message's escaping)
fn sub(s: &[u8], a: usize, b: usize) -> &str { unsafe { std::str::from_utf8_unchecked(&s[a..b]) } }

/// `raw`: the next string is JSON text, written as it is (serde_json's `RawValue`, as `ErrorDetails` writes itself)
struct Writer<'a> { out: &'a mut String, raw: bool }

/// a sequence, map or struct being written: `close` ends it (`]`, `}`, and `]}` / `}}` for a variant's)
#[doc(hidden)]
pub struct Compound<'a, 'b> { w: &'b mut Writer<'a>, first: bool, close: &'static str }
impl Compound<'_, '_> {
    fn comma(&mut self) { if self.first { self.first = false } else { self.w.out.push(',') } }
    fn field<T: ?Sized + Serialize>(&mut self, key: &str, value: &T) -> R<()> {
        // (a RawValue's one field: its text)
        if self.close.is_empty() { self.w.raw = true; return value.serialize(&mut *self.w) }
        self.comma();
        push_str(self.w.out, key);
        self.w.out.push(':');
        value.serialize(&mut *self.w)
    }
    fn end(self) -> R<()> { self.w.out.push_str(self.close); Ok(()) }
}

impl<'a, 'b> ser::Serializer for &'b mut Writer<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, 'b>;
    type SerializeTuple = Compound<'a, 'b>;
    type SerializeTupleStruct = Compound<'a, 'b>;
    type SerializeTupleVariant = Compound<'a, 'b>;
    type SerializeMap = Compound<'a, 'b>;
    type SerializeStruct = Compound<'a, 'b>;
    type SerializeStructVariant = Compound<'a, 'b>;

    fn serialize_bool(self, v: bool) -> R<()> { self.out.push_str(if v { "true" } else { "false" }); Ok(()) }
    fn serialize_i8(self, v: i8) -> R<()> { push_i64(self.out, v as i64); Ok(()) }
    fn serialize_i16(self, v: i16) -> R<()> { push_i64(self.out, v as i64); Ok(()) }
    fn serialize_i32(self, v: i32) -> R<()> { push_i64(self.out, v as i64); Ok(()) }
    fn serialize_i64(self, v: i64) -> R<()> { push_i64(self.out, v); Ok(()) }
    fn serialize_i128(self, v: i128) -> R<()> { push_i128(self.out, v); Ok(()) }
    fn serialize_u8(self, v: u8) -> R<()> { push_u64(self.out, v as u64); Ok(()) }
    fn serialize_u16(self, v: u16) -> R<()> { push_u64(self.out, v as u64); Ok(()) }
    fn serialize_u32(self, v: u32) -> R<()> { push_u64(self.out, v as u64); Ok(()) }
    fn serialize_u64(self, v: u64) -> R<()> { push_u64(self.out, v); Ok(()) }
    fn serialize_u128(self, v: u128) -> R<()> { push_u128(self.out, v); Ok(()) }
    fn serialize_f32(self, v: f32) -> R<()> { push_f32(self.out, v); Ok(()) }
    fn serialize_f64(self, v: f64) -> R<()> { push_f64(self.out, v); Ok(()) }
    fn serialize_char(self, v: char) -> R<()> { push_str(self.out, v.encode_utf8(&mut [0; 4])); Ok(()) }
    fn serialize_str(self, v: &str) -> R<()> {
        if self.raw { self.raw = false; self.out.push_str(v) } else { push_str(self.out, v) }
        Ok(())
    }
    fn serialize_bytes(self, v: &[u8]) -> R<()> {
        self.out.push('[');
        for (i, b) in v.iter().enumerate() {
            if i > 0 { self.out.push(',') }
            push_u64(self.out, *b as u64);
        }
        self.out.push(']');
        Ok(())
    }
    fn serialize_none(self) -> R<()> { self.serialize_unit() }
    fn serialize_some<T: ?Sized + Serialize>(self, v: &T) -> R<()> { v.serialize(self) }
    fn serialize_unit(self) -> R<()> { self.out.push_str("null"); Ok(()) }
    fn serialize_unit_struct(self, _: &'static str) -> R<()> { self.serialize_unit() }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> R<()> { push_str(self.out, variant); Ok(()) }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _: &'static str, v: &T) -> R<()> { v.serialize(self) }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(self, _: &'static str, _: u32, variant: &'static str, v: &T) -> R<()> {
        self.out.push('{');
        push_str(self.out, variant);
        self.out.push(':');
        v.serialize(&mut *self)?;
        self.out.push('}');
        Ok(())
    }
    fn serialize_seq(self, _: Option<usize>) -> R<Compound<'a, 'b>> { self.out.push('['); Ok(Compound { w: self, first: true, close: "]" }) }
    fn serialize_tuple(self, len: usize) -> R<Compound<'a, 'b>> { self.serialize_seq(Some(len)) }
    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> R<Compound<'a, 'b>> { self.serialize_seq(Some(len)) }
    fn serialize_tuple_variant(self, _: &'static str, _: u32, variant: &'static str, _: usize) -> R<Compound<'a, 'b>> {
        self.out.push('{');
        push_str(self.out, variant);
        self.out.push_str(":[");
        Ok(Compound { w: self, first: true, close: "]}" })
    }
    fn serialize_map(self, _: Option<usize>) -> R<Compound<'a, 'b>> { self.out.push('{'); Ok(Compound { w: self, first: true, close: "}" }) }
    fn serialize_struct(self, name: &'static str, len: usize) -> R<Compound<'a, 'b>> {
        if name == crate::error::RAW { return Ok(Compound { w: self, first: true, close: "" }) }
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(self, _: &'static str, _: u32, variant: &'static str, _: usize) -> R<Compound<'a, 'b>> {
        self.out.push('{');
        push_str(self.out, variant);
        self.out.push_str(":{");
        Ok(Compound { w: self, first: true, close: "}}" })
    }
}

impl ser::SerializeSeq for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> R<()> { self.comma(); v.serialize(&mut *self.w) }
    fn end(self) -> R<()> { Compound::end(self) }
}
impl ser::SerializeTuple for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> R<()> { ser::SerializeSeq::serialize_element(self, v) }
    fn end(self) -> R<()> { Compound::end(self) }
}
impl ser::SerializeTupleStruct for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> R<()> { ser::SerializeSeq::serialize_element(self, v) }
    fn end(self) -> R<()> { Compound::end(self) }
}
impl ser::SerializeTupleVariant for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> R<()> { ser::SerializeSeq::serialize_element(self, v) }
    fn end(self) -> R<()> { Compound::end(self) }
}
impl ser::SerializeMap for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, k: &T) -> R<()> { self.comma(); k.serialize(KeyWriter { out: self.w.out }) }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, v: &T) -> R<()> { self.w.out.push(':'); v.serialize(&mut *self.w) }
    fn end(self) -> R<()> { Compound::end(self) }
}
impl ser::SerializeStruct for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, v: &T) -> R<()> { self.field(key, v) }
    fn end(self) -> R<()> { Compound::end(self) }
}
impl ser::SerializeStructVariant for Compound<'_, '_> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, v: &T) -> R<()> { self.field(key, v) }
    fn end(self) -> R<()> { Compound::end(self) }
}

/// a map's key: a string; a number or `bool` in quotes; anything else an error (serde_json's rules)
struct KeyWriter<'a> { out: &'a mut String }
fn key_must_be_a_string() -> Error { Error::new("key must be a string") }
impl KeyWriter<'_> {
    fn quoted(self, f: impl FnOnce(&mut String)) -> R<()> { self.out.push('"'); f(self.out); self.out.push('"'); Ok(()) }
}
impl ser::Serializer for KeyWriter<'_> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = ser::Impossible<(), Error>;
    type SerializeTuple = ser::Impossible<(), Error>;
    type SerializeTupleStruct = ser::Impossible<(), Error>;
    type SerializeTupleVariant = ser::Impossible<(), Error>;
    type SerializeMap = ser::Impossible<(), Error>;
    type SerializeStruct = ser::Impossible<(), Error>;
    type SerializeStructVariant = ser::Impossible<(), Error>;
    fn serialize_bool(self, v: bool) -> R<()> { self.quoted(|o| o.push_str(if v { "true" } else { "false" })) }
    fn serialize_i8(self, v: i8) -> R<()> { self.quoted(|o| push_i64(o, v as i64)) }
    fn serialize_i16(self, v: i16) -> R<()> { self.quoted(|o| push_i64(o, v as i64)) }
    fn serialize_i32(self, v: i32) -> R<()> { self.quoted(|o| push_i64(o, v as i64)) }
    fn serialize_i64(self, v: i64) -> R<()> { self.quoted(|o| push_i64(o, v)) }
    fn serialize_i128(self, v: i128) -> R<()> { self.quoted(|o| push_i128(o, v)) }
    fn serialize_u8(self, v: u8) -> R<()> { self.quoted(|o| push_u64(o, v as u64)) }
    fn serialize_u16(self, v: u16) -> R<()> { self.quoted(|o| push_u64(o, v as u64)) }
    fn serialize_u32(self, v: u32) -> R<()> { self.quoted(|o| push_u64(o, v as u64)) }
    fn serialize_u64(self, v: u64) -> R<()> { self.quoted(|o| push_u64(o, v)) }
    fn serialize_u128(self, v: u128) -> R<()> { self.quoted(|o| push_u128(o, v)) }
    fn serialize_f32(self, v: f32) -> R<()> { if !v.is_finite() { return Err(Error::new("float key must be finite (got NaN or +/-inf)")) } self.quoted(|o| push_f32(o, v)) }
    fn serialize_f64(self, v: f64) -> R<()> { if !v.is_finite() { return Err(Error::new("float key must be finite (got NaN or +/-inf)")) } self.quoted(|o| push_f64(o, v)) }
    fn serialize_char(self, v: char) -> R<()> { push_str(self.out, v.encode_utf8(&mut [0; 4])); Ok(()) }
    fn serialize_str(self, v: &str) -> R<()> { push_str(self.out, v); Ok(()) }
    fn serialize_bytes(self, _: &[u8]) -> R<()> { Err(key_must_be_a_string()) }
    fn serialize_none(self) -> R<()> { Err(key_must_be_a_string()) }
    fn serialize_some<T: ?Sized + Serialize>(self, v: &T) -> R<()> { v.serialize(self) }
    fn serialize_unit(self) -> R<()> { Err(key_must_be_a_string()) }
    fn serialize_unit_struct(self, _: &'static str) -> R<()> { Err(key_must_be_a_string()) }
    fn serialize_unit_variant(self, _: &'static str, _: u32, variant: &'static str) -> R<()> { push_str(self.out, variant); Ok(()) }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _: &'static str, v: &T) -> R<()> { v.serialize(self) }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(self, _: &'static str, _: u32, _: &'static str, _: &T) -> R<()> { Err(key_must_be_a_string()) }
    fn serialize_seq(self, _: Option<usize>) -> R<Self::SerializeSeq> { Err(key_must_be_a_string()) }
    fn serialize_tuple(self, _: usize) -> R<Self::SerializeTuple> { Err(key_must_be_a_string()) }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> R<Self::SerializeTupleStruct> { Err(key_must_be_a_string()) }
    fn serialize_tuple_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> R<Self::SerializeTupleVariant> { Err(key_must_be_a_string()) }
    fn serialize_map(self, _: Option<usize>) -> R<Self::SerializeMap> { Err(key_must_be_a_string()) }
    fn serialize_struct(self, _: &'static str, _: usize) -> R<Self::SerializeStruct> { Err(key_must_be_a_string()) }
    fn serialize_struct_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> R<Self::SerializeStructVariant> { Err(key_must_be_a_string()) }
}

// ---------------------------------------------------------------- reading

/// `text` as a `T`, as `serde_json::from_str` reads it
pub fn from_str<'de, T: de::Deserialize<'de>>(text: &'de str) -> R<T> {
    let mut r = Reader { s: text.as_bytes(), i: 0, depth: 128 };
    let v = T::deserialize(&mut r)?;
    r.ws();
    if r.i < r.s.len() { return Err(r.err("trailing characters")) }
    Ok(v)
}

/// a number as serde_json reads it: an integer is `U64`, or `I64` when negative; `-0`, a fraction, an exponent, and
/// an integer beyond those are `F64`
enum Num { U64(u64), I64(i64), F64(f64) }
impl Num {
    fn visit<'de, V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self { Num::U64(n) => v.visit_u64(n), Num::I64(n) => v.visit_i64(n), Num::F64(x) => v.visit_f64(x) }
    }
}
/// a string read: borrowed from the text when nothing in it is escaped
enum Text<'de> { Borrowed(&'de str), Owned(String) }
impl<'de> Text<'de> {
    fn visit<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self { Text::Borrowed(s) => v.visit_borrowed_str(s), Text::Owned(s) => v.visit_string(s) }
    }
    fn as_str(&self) -> &str { match self { Text::Borrowed(s) => s, Text::Owned(s) => s } }
}

struct Reader<'de> { s: &'de [u8], i: usize, depth: u32 }

/// the start of a value: a scalar read whole, or the `[` or `{` of one with elements
enum Tok<'de> { Null, Bool(bool), Str(Text<'de>), Num(Num), Seq, Map }

impl<'de> Reader<'de> {
    /// (once for every visitor, so each `deserialize_any` only dispatches)
    #[inline(never)]
    fn token(&mut self) -> R<Tok<'de>> {
        Ok(match self.peek()? {
            b'n' => { self.word(b"null")?; Tok::Null }
            b't' => { self.word(b"true")?; Tok::Bool(true) }
            b'f' => { self.word(b"false")?; Tok::Bool(false) }
            b'"' => Tok::Str(self.string()?),
            b'-' | b'0'..=b'9' => Tok::Num(self.number()?),
            c @ (b'[' | b'{') => { self.enter()?; self.i += 1; if c == b'[' { Tok::Seq } else { Tok::Map } }
            _ => return Err(self.err("expected value")),
        })
    }
    /// a syntax error, with where it is: the character at `i` (1-based line and column, in bytes, as serde_json
    /// counts; at the end, the last character)
    #[inline(never)]
    fn err(&self, m: &str) -> Error {
        let upto = &self.s[..(self.i + 1).min(self.s.len())];
        let line = 1 + upto.iter().filter(|&&c| c == b'\n').count() as u64;
        let col = upto.iter().rev().take_while(|&&c| c != b'\n').count() as u64;
        let mut t = String::from(m);
        t.push_str(" at line ");
        push_u64(&mut t, line);
        t.push_str(" column ");
        push_u64(&mut t, col);
        Error(t)
    }
    fn ws(&mut self) { while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\n' | b'\r' | b'\t') { self.i += 1 } }
    /// the next character after whitespace (not consumed)
    #[inline(never)]
    fn peek(&mut self) -> R<u8> {
        self.ws();
        match self.s.get(self.i) { Some(&c) => Ok(c), None => Err(self.err("EOF while parsing a value")) }
    }
    #[inline(never)]
    fn word(&mut self, w: &[u8]) -> R<()> {
        let rest = &self.s[self.i..];
        if rest.starts_with(w) { self.i += w.len(); return Ok(()) }
        Err(self.err(if w.starts_with(rest) { "EOF while parsing a value" } else { "expected ident" }))
    }
    fn enter(&mut self) -> R<()> {
        if self.depth == 0 { return Err(self.err("recursion limit exceeded")) }
        self.depth -= 1;
        Ok(())
    }

    /// a string, at its opening quote
    #[inline(never)]
    fn string(&mut self) -> R<Text<'de>> {
        self.i += 1;
        let s = self.s;
        let mut start = self.i;
        let mut owned: Option<String> = None;
        loop {
            let Some(&c) = s.get(self.i) else { return Err(self.err("EOF while parsing a string")) };
            match c {
                b'"' => {
                    let run = sub(s, start, self.i);
                    self.i += 1;
                    return Ok(match owned { None => Text::Borrowed(run), Some(mut o) => { o.push_str(run); Text::Owned(o) } });
                }
                b'\\' => {
                    let o = owned.get_or_insert_with(String::new);
                    o.push_str(sub(s, start, self.i));
                    self.i += 1;
                    let Some(&e) = s.get(self.i) else { return Err(self.err("EOF while parsing a string")) };
                    self.i += 1;
                    match e {
                        b'"' => o.push('"'),
                        b'\\' => o.push('\\'),
                        b'/' => o.push('/'),
                        b'b' => o.push('\u{8}'),
                        b'f' => o.push('\u{c}'),
                        b'n' => o.push('\n'),
                        b'r' => o.push('\r'),
                        b't' => o.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let c = if (0xD800..0xDC00).contains(&hi) {
                                if s.get(self.i) != Some(&b'\\') || s.get(self.i + 1) != Some(&b'u') { return Err(self.err("lone leading surrogate in hex escape")) }
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) { return Err(self.err("lone leading surrogate in hex escape")) }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else if (0xDC00..0xE000).contains(&hi) {
                                return Err(self.err("lone trailing surrogate in hex escape"))
                            } else { hi };
                            // (not a surrogate, so a char)
                            o.push(char::from_u32(c).unwrap_or('\u{fffd}'));
                        }
                        _ => { self.i -= 1; return Err(self.err("invalid escape")) }
                    }
                    start = self.i;
                }
                0..=0x1f => return Err(self.err("control character (\\u0000-\\u001F) found while parsing a string")),
                _ => self.i += 1,
            }
        }
    }
    fn hex4(&mut self) -> R<u32> {
        let mut n = 0;
        for _ in 0..4 {
            let Some(&c) = self.s.get(self.i) else { return Err(self.err("EOF while parsing a string")) };
            let d = match c { b'0'..=b'9' => c - b'0', b'a'..=b'f' => c - b'a' + 10, b'A'..=b'F' => c - b'A' + 10, _ => return Err(self.err("invalid escape")) };
            n = n * 16 + d as u32;
            self.i += 1;
        }
        Ok(n)
    }

    /// the digits of an integer (`0`, or no leading zero), at its first digit: where they end
    fn int_digits(&mut self) -> R<()> {
        match self.byte() {
            b'0' => { self.i += 1; if self.byte().is_ascii_digit() { return Err(self.err("invalid number")) } }
            b'1'..=b'9' => { self.more_digits(); }
            _ => return Err(self.number_err()),
        }
        Ok(())
    }
    /// the byte at `i`, 0 at the end
    fn byte(&self) -> u8 { if self.i < self.s.len() { self.s[self.i] } else { 0 } }
    /// past the digits at `i`: whether there was one
    fn more_digits(&mut self) -> bool {
        let start = self.i;
        while self.byte().is_ascii_digit() { self.i += 1 }
        self.i > start
    }
    fn number_err(&self) -> Error { self.err(if self.i >= self.s.len() { "EOF while parsing a value" } else { "invalid number" }) }
    /// a number, at its first character
    #[inline(never)]
    fn number(&mut self) -> R<Num> {
        let start = self.i;
        let neg = self.byte() == b'-';
        if neg { self.i += 1 }
        let digits = self.i;
        self.int_digits()?;
        let int_end = self.i;
        let mut float = false;
        if self.byte() == b'.' {
            self.i += 1;
            if !self.more_digits() { return Err(self.number_err()) }
            float = true;
        }
        if matches!(self.byte(), b'e' | b'E') {
            self.i += 1;
            if matches!(self.byte(), b'+' | b'-') { self.i += 1 }
            if !self.more_digits() { return Err(self.number_err()) }
            float = true;
        }
        if !float {
            let mut n: u64 = 0;
            let mut fits = true;
            for &c in &self.s[digits..int_end] {
                match n.checked_mul(10).and_then(|n| n.checked_add((c - b'0') as u64)) { Some(m) => n = m, None => { fits = false; break } }
            }
            if fits {
                if !neg { return Ok(Num::U64(n)) }
                if n == 0 { return Ok(Num::F64(-0.0)) }
                if n <= 1 << 63 { return Ok(Num::I64((n as i64).wrapping_neg())) }
            }
        }
        let x = port::string_to_number(sub(self.s, start, self.i));
        if x.is_infinite() { return Err(self.err("number out of range")) }
        Ok(Num::F64(x))
    }
    /// a 128-bit integer (`deserialize_u128`/`i128`): (negative, magnitude)
    fn int128(&mut self) -> R<(bool, u128)> {
        let neg = self.peek()? == b'-';
        if neg { self.i += 1 }
        let digits = self.i;
        self.int_digits()?;
        let mut n: u128 = 0;
        for &c in &self.s[digits..self.i] {
            n = match n.checked_mul(10).and_then(|n| n.checked_add((c - b'0') as u128)) { Some(m) => m, None => return Err(self.err("number out of range")) };
        }
        if matches!(self.s.get(self.i), Some(b'.' | b'e' | b'E')) { return Err(self.err("invalid number")) }
        Ok((neg, n))
    }
    fn u128(&mut self) -> R<u128> {
        match self.int128()? { (false, n) => Ok(n), (true, _) => Err(self.err("number out of range")) }
    }
    fn i128(&mut self) -> R<i128> {
        match self.int128()? {
            (true, n) if n <= 1 << 127 => Ok((n as i128).wrapping_neg()),
            (false, n) if n <= i128::MAX as u128 => Ok(n as i128),
            _ => Err(self.err("number out of range")),
        }
    }

    /// after a `[` or `{` was read: the separator before the next element, or the end (`true`: there is one)
    #[inline(never)]
    fn more(&mut self, first: &mut bool, close: u8) -> R<bool> {
        let c = self.peek()?;
        if c == close { return Ok(false) }
        if *first { *first = false; return Ok(true) }
        if c != b',' { return Err(self.err(if close == b']' { "expected `,` or `]`" } else { "expected `,` or `}`" })) }
        self.i += 1;
        if self.peek()? == close { return Err(self.err("trailing comma")) }
        Ok(true)
    }
    #[inline(never)]
    fn close(&mut self, close: u8) -> R<()> {
        self.depth += 1;
        match self.peek()? {
            c if c == close => { self.i += 1; Ok(()) }
            b',' => Err(self.err("trailing characters")),
            _ => Err(self.err(if close == b']' { "expected `,` or `]`" } else { "expected `,` or `}`" })),
        }
    }
    /// an object's `:`
    /// a value nothing reads
    #[inline(never)]
    fn skip(&mut self) -> R<()> {
        let mut first = true;
        match self.token()? {
            Tok::Seq => { while self.more(&mut first, b']')? { self.skip()? } self.close(b']') }
            Tok::Map => {
                while self.more(&mut first, b'}')? {
                    if self.peek()? != b'"' { return Err(self.err("key must be a string")) }
                    self.string()?;
                    self.colon()?;
                    self.skip()?;
                }
                self.close(b'}')
            }
            _ => Ok(()),
        }
    }
    #[inline(never)]
    fn colon(&mut self) -> R<()> {
        if self.peek()? != b':' { return Err(self.err("expected `:`")) }
        self.i += 1;
        Ok(())
    }
}

macro_rules! number {
    ($($f:ident)*) => { $(fn $f<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.token()? { Tok::Num(n) => n.visit(v), t => Err(mismatch(&t, &v)) }
    })* };
}
macro_rules! only {
    ($tok:ident($x:ident) => $x2:ident.visit; $($f:ident)*) => { $(fn $f<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.token()? { Tok::$tok($x) => $x2.visit(v), t => Err(mismatch(&t, &v)) }
    })* };
}

impl<'de> de::Deserializer<'de> for &mut Reader<'de> {
    type Error = Error;
    #[inline(never)]
    fn deserialize_any<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.token()? {
            Tok::Null => v.visit_unit(),
            Tok::Bool(b) => v.visit_bool(b),
            Tok::Str(t) => t.visit(v),
            Tok::Num(n) => n.visit(v),
            Tok::Seq => {
                let r = v.visit_seq(Seq { r: &mut *self, first: true })?;
                self.close(b']')?;
                Ok(r)
            }
            Tok::Map => {
                let r = v.visit_map(Map { r: &mut *self, first: true })?;
                self.close(b'}')?;
                Ok(r)
            }
        }
    }
    #[inline(never)]
    fn deserialize_option<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        if self.peek()? == b'n' { self.word(b"null")?; v.visit_none() } else { v.visit_some(self) }
    }
    #[inline(never)]
    fn deserialize_newtype_struct<V: de::Visitor<'de>>(self, name: &'static str, v: V) -> R<V::Value> {
        // serde_json's RawValue protocol: the value's text, handed over as a map of its name to the text
        if name == crate::error::RAW {
            self.ws();
            let start = self.i;
            self.skip()?;
            return v.visit_map(RawText(Some(sub(self.s, start, self.i))))
        }
        v.visit_newtype_struct(self)
    }
    #[inline(never)]
    fn deserialize_enum<V: de::Visitor<'de>>(self, _: &'static str, _: &'static [&'static str], v: V) -> R<V::Value> {
        match self.peek()? {
            b'"' => v.visit_enum(Variant { r: self, content: false }),
            b'{' => {
                self.enter()?;
                self.i += 1;
                let r = v.visit_enum(Variant { r: &mut *self, content: true })?;
                self.close(b'}')?;
                Ok(r)
            }
            _ => Err(self.err("expected value")),
        }
    }
    fn deserialize_u128<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> { v.visit_u128(self.u128()?) }
    fn deserialize_i128<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> { v.visit_i128(self.i128()?) }
    // the others take only their own kind of value (as serde_json's do), so each type's visitor brings in only the
    // `visit_*` methods it needs; anything else is one error, made in one place
    number! { deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_f64 }
    /// (beyond an `f32`'s range is an error, as in serde_json, not infinity)
    fn deserialize_f32<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.token()? {
            Tok::Num(Num::F64(x)) if (x as f32).is_infinite() => Err(self.err("number out of range")),
            Tok::Num(n) => n.visit(v),
            t => Err(mismatch(&t, &v)),
        }
    }
    only! { Str(t) => t.visit; deserialize_str deserialize_string deserialize_identifier deserialize_char }
    fn deserialize_bool<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.token()? { Tok::Bool(b) => v.visit_bool(b), t => Err(mismatch(&t, &v)) }
    }
    fn deserialize_unit<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.token()? { Tok::Null => v.visit_unit(), t => Err(mismatch(&t, &v)) }
    }
    fn deserialize_unit_struct<V: de::Visitor<'de>>(self, _: &'static str, v: V) -> R<V::Value> { self.deserialize_unit(v) }
    #[inline(never)]
    fn deserialize_seq<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.token()? {
            Tok::Seq => {
                let r = v.visit_seq(Seq { r: &mut *self, first: true })?;
                self.close(b']')?;
                Ok(r)
            }
            t => Err(mismatch(&t, &v)),
        }
    }
    fn deserialize_tuple<V: de::Visitor<'de>>(self, _: usize, v: V) -> R<V::Value> { self.deserialize_seq(v) }
    fn deserialize_tuple_struct<V: de::Visitor<'de>>(self, _: &'static str, _: usize, v: V) -> R<V::Value> { self.deserialize_seq(v) }
    #[inline(never)]
    fn deserialize_map<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.token()? {
            Tok::Map => {
                let r = v.visit_map(Map { r: &mut *self, first: true })?;
                self.close(b'}')?;
                Ok(r)
            }
            t => Err(mismatch(&t, &v)),
        }
    }
    /// (an object; serde_json also takes an array of the fields in order, which it never writes)
    fn deserialize_struct<V: de::Visitor<'de>>(self, _: &'static str, _: &'static [&'static str], v: V) -> R<V::Value> { self.deserialize_map(v) }
    fn deserialize_ignored_any<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> { self.skip()?; v.visit_unit() }
    serde::forward_to_deserialize_any! { bytes byte_buf }
}

/// a value of the wrong kind for the type read
#[inline(never)]
fn mismatch(t: &Tok<'_>, exp: &dyn de::Expected) -> Error {
    use de::Unexpected as U;
    let u = match t {
        Tok::Null => U::Unit,
        Tok::Bool(b) => U::Bool(*b),
        Tok::Str(s) => U::Str(s.as_str()),
        Tok::Num(Num::U64(n)) => U::Unsigned(*n),
        Tok::Num(Num::I64(n)) => U::Signed(*n),
        Tok::Num(Num::F64(x)) => U::Float(*x),
        Tok::Seq => U::Seq,
        Tok::Map => U::Map,
    };
    de::Error::invalid_type(u, exp)
}

/// a value's JSON text, as serde_json hands a `RawValue` over: one entry, from its name to the text
struct RawText<'de>(Option<&'de str>);
impl<'de> de::MapAccess<'de> for RawText<'de> {
    type Error = Error;
    fn next_key_seed<K: de::DeserializeSeed<'de>>(&mut self, seed: K) -> R<Option<K::Value>> {
        if self.0.is_none() { return Ok(None) }
        seed.deserialize(de::value::BorrowedStrDeserializer::new(crate::error::RAW)).map(Some)
    }
    fn next_value_seed<V: de::DeserializeSeed<'de>>(&mut self, seed: V) -> R<V::Value> {
        seed.deserialize(de::value::BorrowedStrDeserializer::new(self.0.take().unwrap_or("null")))
    }
}

struct Seq<'a, 'de> { r: &'a mut Reader<'de>, first: bool }
impl<'de> de::SeqAccess<'de> for Seq<'_, 'de> {
    type Error = Error;
    #[inline(never)]
    fn next_element_seed<T: de::DeserializeSeed<'de>>(&mut self, seed: T) -> R<Option<T::Value>> {
        if !self.r.more(&mut self.first, b']')? { return Ok(None) }
        seed.deserialize(&mut *self.r).map(Some)
    }
}
struct Map<'a, 'de> { r: &'a mut Reader<'de>, first: bool }
impl<'de> de::MapAccess<'de> for Map<'_, 'de> {
    type Error = Error;
    #[inline(never)]
    fn next_key_seed<K: de::DeserializeSeed<'de>>(&mut self, seed: K) -> R<Option<K::Value>> {
        if !self.r.more(&mut self.first, b'}')? { return Ok(None) }
        if self.r.peek()? != b'"' { return Err(self.r.err("key must be a string")) }
        seed.deserialize(Key { r: &mut *self.r }).map(Some)
    }
    #[inline(never)]
    fn next_value_seed<V: de::DeserializeSeed<'de>>(&mut self, seed: V) -> R<V::Value> {
        self.r.colon()?;
        seed.deserialize(&mut *self.r)
    }
}

/// an enum: `"Variant"` (`content` false) or `{"Variant": content}` (after its `{`)
struct Variant<'a, 'de> { r: &'a mut Reader<'de>, content: bool }
impl<'a, 'de> de::EnumAccess<'de> for Variant<'a, 'de> {
    type Error = Error;
    type Variant = Variant<'a, 'de>;
    #[inline(never)]
    fn variant_seed<T: de::DeserializeSeed<'de>>(self, seed: T) -> R<(T::Value, Variant<'a, 'de>)> {
        if self.content && self.r.peek()? != b'"' { return Err(self.r.err("key must be a string")) }
        let v = seed.deserialize(Key { r: &mut *self.r })?;
        if self.content { self.r.colon()? }
        Ok((v, self))
    }
}
impl<'de> de::VariantAccess<'de> for Variant<'_, 'de> {
    type Error = Error;
    fn unit_variant(self) -> R<()> { if self.content { de::Deserialize::deserialize(&mut *self.r) } else { Ok(()) } }
    #[inline(never)]
    fn newtype_variant_seed<T: de::DeserializeSeed<'de>>(self, seed: T) -> R<T::Value> {
        if !self.content { return Err(de::Error::invalid_type(de::Unexpected::UnitVariant, &"newtype variant")) }
        seed.deserialize(&mut *self.r)
    }
    fn tuple_variant<V: de::Visitor<'de>>(self, _: usize, v: V) -> R<V::Value> {
        if !self.content { return Err(de::Error::invalid_type(de::Unexpected::UnitVariant, &"tuple variant")) }
        de::Deserializer::deserialize_seq(&mut *self.r, v)
    }
    fn struct_variant<V: de::Visitor<'de>>(self, _: &'static [&'static str], v: V) -> R<V::Value> {
        if !self.content { return Err(de::Error::invalid_type(de::Unexpected::UnitVariant, &"struct variant")) }
        de::Deserializer::deserialize_map(&mut *self.r, v)
    }
}

/// an object's key (at its opening quote): a string, or a number or `bool` in one
struct Key<'a, 'de> { r: &'a mut Reader<'de> }
impl<'de> Key<'_, 'de> {
    /// the key's text read as a number (`"12"`: 12), as serde_json reads numeric keys
    fn number(self) -> R<Num> {
        let t = self.r.string()?;
        let s = t.as_str();
        let bad = || Error::new("invalid value: expected key to be a number in quotes");
        if s.is_empty() || !matches!(s.as_bytes()[0], b'-' | b'0'..=b'9') { return Err(bad()) }
        let mut k = Reader { s: s.as_bytes(), i: 0, depth: 0 };
        let n = k.number().map_err(|_| bad())?;
        if k.i != s.len() { return Err(bad()) }
        Ok(n)
    }
    /// the key's text read as a 128-bit integer
    fn int<N>(self, read: fn(&mut Reader<'_>) -> R<N>) -> R<N> {
        let t = self.r.string()?;
        let mut k = Reader { s: t.as_str().as_bytes(), i: 0, depth: 0 };
        let starts = matches!(k.s.first(), Some(b'-' | b'0'..=b'9'));
        match read(&mut k) { Ok(n) if starts && k.i == k.s.len() => Ok(n), _ => Err(Error::new("invalid value: expected key to be a number in quotes")) }
    }
}
macro_rules! numeric_key {
    ($($f:ident)*) => { $(fn $f<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> { self.number()?.visit(v) })* };
}
impl<'de> de::Deserializer<'de> for Key<'_, 'de> {
    type Error = Error;
    #[inline(never)]
    fn deserialize_any<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> { self.r.string()?.visit(v) }
    numeric_key! { deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_f32 deserialize_f64 }
    fn deserialize_i128<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> { let n = self.int(|k| k.i128())?; v.visit_i128(n) }
    fn deserialize_u128<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> { let n = self.int(|k| k.u128())?; v.visit_u128(n) }
    fn deserialize_bool<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> {
        match self.r.string()?.as_str() {
            "true" => v.visit_bool(true),
            "false" => v.visit_bool(false),
            _ => Err(Error::new("invalid value: expected key to be a boolean in quotes")),
        }
    }
    #[inline(never)]
    fn deserialize_option<V: de::Visitor<'de>>(self, v: V) -> R<V::Value> { v.visit_some(self) }
    #[inline(never)]
    fn deserialize_newtype_struct<V: de::Visitor<'de>>(self, _: &'static str, v: V) -> R<V::Value> { v.visit_newtype_struct(self) }
    #[inline(never)]
    fn deserialize_enum<V: de::Visitor<'de>>(self, _: &'static str, _: &'static [&'static str], v: V) -> R<V::Value> {
        v.visit_enum(Variant { r: self.r, content: false })
    }
    serde::forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}
