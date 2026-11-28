//! The web client's JSON codec (`lazuli_server::json`) against serde_json, on both targets (`cargo test`, and `limonite
//! test` in this directory, where the codec takes its number text from JS): the same text written, the same values
//! read, the same inputs refused; and the error payloads on the wire, as Dioxus writes them.
use lazuli_server::{json, ErrorDetails, ErrorPayload, RequestError, ServerFnError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Debug;

/// written the same by both, and read back by both as the value
#[track_caller]
fn same<T: Serialize + DeserializeOwned + PartialEq + Debug>(v: &T) {
    let ours = json::to_string(v).unwrap();
    let theirs = serde_json::to_string(v).unwrap();
    assert_eq!(ours, theirs, "written");
    assert_eq!(&json::from_str::<T>(&theirs).unwrap(), v, "read by the codec: {theirs}");
    assert_eq!(&serde_json::from_str::<T>(&ours).unwrap(), v, "read by serde_json: {ours}");
}
/// read the same by both (or refused by both)
#[track_caller]
fn reads<T: DeserializeOwned + PartialEq + Debug>(text: &str) {
    let ours = json::from_str::<T>(text);
    let theirs = serde_json::from_str::<T>(text);
    match (&ours, &theirs) {
        (Ok(a), Ok(b)) => assert_eq!(a, b, "{text}"),
        (Err(_), Err(_)) => {}
        _ => panic!("{text:?} as {}: the codec gives {ours:?}, serde_json {:?}", std::any::type_name::<T>(), theirs.map_err(|e| e.to_string())),
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Todo { id: u32, title: String, done: bool }
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
enum Shape { Unit, Newtype(i32), Tuple(u8, String), Struct { a: Option<u64>, b: bool } }
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Unit;
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Meters(f64);
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Pair(i8, char);
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Nested {
    id: u64,
    big: u64,
    neg: i64,
    wide: i128,
    uwide: u128,
    small: i8,
    ratio: f32,
    length: Meters,
    todos: Vec<Todo>,
    shapes: Vec<Shape>,
    child: Option<Box<Nested>>,
    by_id: BTreeMap<u32, String>,
    by_neg: BTreeMap<i64, Vec<u8>>,
    flags: BTreeMap<bool, i16>,
    by_name: BTreeMap<String, Option<f64>>,
    unit: (),
    unit_struct: Unit,
    pair: Pair,
    tuple: (u16, String, Option<bool>),
    #[serde(rename = "renamed-field")]
    renamed: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<String>,
    maybe_maybe: Option<Option<u8>>,
}
fn nested(child: Option<Box<Nested>>) -> Nested {
    Nested {
        id: 7,
        big: u64::MAX,
        neg: i64::MIN,
        wide: i128::MIN,
        uwide: u128::MAX,
        small: -128,
        ratio: 0.1,
        length: Meters(1.5e-7),
        todos: vec![Todo { id: 1, title: "Buy milk".into(), done: false }, Todo { id: 2, title: "\"quoted\" \\ back\nslash\ttab é 中文 😀".into(), done: true }],
        shapes: vec![Shape::Unit, Shape::Newtype(-3), Shape::Tuple(255, "t".into()), Shape::Struct { a: None, b: true }, Shape::Struct { a: Some(9007199254740993), b: false }],
        child,
        by_id: [(1, "one".into()), (20, "twenty".into())].into(),
        by_neg: [(-5, vec![0, 255]), (3, vec![])].into(),
        flags: [(false, -1), (true, i16::MAX)].into(),
        by_name: [("a \"key\"\n".into(), Some(2.5)), ("é".into(), None), ("".into(), Some(-0.0))].into(),
        unit: (),
        unit_struct: Unit,
        pair: Pair(-1, 'ß'),
        tuple: (65535, "\u{0}\u{1f}\u{7f}\u{2028}".into(), None),
        renamed: "r".into(),
        skipped: None,
        maybe_maybe: Some(Some(3)),
    }
}

#[test]
fn nested_values() {
    same(&nested(Some(Box::new(nested(None)))));
    same(&vec![Todo { id: 3, title: String::new(), done: true }]);
    same(&Shape::Unit);
    // (as in serde_json, a `Some` of something written as null reads back as `None`)
    assert_eq!(json::to_string(&Some(None::<u8>)).unwrap(), "null");
    reads::<Option<Option<u8>>>("null");
    same(&Some(Shape::Tuple(0, "x".into())));
    same(&(Unit, Meters(-2.0), ()));
    // whitespace anywhere between tokens; unknown fields ignored; `{"Unit": null}` is the unit variant too
    reads::<Todo>(" \n\t{ \"title\" : \"x\" , \"extra\": [1, {\"deep\": null}], \"done\" :true,\"id\":4 } \r\n");
    reads::<Shape>("{\"Unit\":null}");
    reads::<Vec<Shape>>("[\"Unit\", {\"Newtype\": 5}, {\"Tuple\": [1, \"a\"]}, {\"Struct\": {\"b\": true}}]");
    reads::<BTreeMap<String, serde_json::Value>>("{\"a\": [1, -2, 3.5, \"s\", null, true, {\"b\": {}}], \"c\": []}");
}

#[test]
fn serde_attributes() {
    // internally tagged, adjacently tagged and untagged enums and flatten read through `deserialize_any` (serde's
    // buffered content)
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    #[serde(tag = "type")]
    enum Tagged { A { x: i32 }, B { y: String, z: Option<f64> } }
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    #[serde(tag = "t", content = "c")]
    enum Adjacent { A(u8), B { s: String } }
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    #[serde(untagged)]
    enum Loose { Int(i64), Float(f64), Text(String), List(Vec<Loose>) }
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Page { page_number: u32, #[serde(flatten)] rest: BTreeMap<String, u32>, #[serde(default)] missing: Vec<u8> }
    same(&vec![Tagged::A { x: -1 }, Tagged::B { y: "y".into(), z: Some(0.25) }]);
    same(&vec![Adjacent::A(3), Adjacent::B { s: "s".into() }]);
    same(&Loose::List(vec![Loose::Int(-5), Loose::Float(2.5), Loose::Text("t".into()), Loose::List(vec![])]));
    same(&Page { page_number: 2, rest: [("other".into(), 5)].into(), missing: vec![] });
    reads::<Page>("{\"pageNumber\": 1, \"a\": 2}");
    // borrowed strings: where nothing is escaped (an escaped one cannot be borrowed: both refuse it)
    #[derive(Deserialize, Debug, PartialEq)]
    struct Borrowed<'a> { s: &'a str }
    assert_eq!(json::from_str::<Borrowed>("{\"s\": \"plain é\"}").unwrap(), Borrowed { s: "plain é" });
    assert!(json::from_str::<Borrowed>("{\"s\": \"esc\\n\"}").is_err() && serde_json::from_str::<Borrowed>("{\"s\": \"esc\\n\"}").is_err());
}

/// a small deterministic generator (xorshift64*)
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 ^= self.0 >> 12; self.0 ^= self.0 << 25; self.0 ^= self.0 >> 27; self.0.wrapping_mul(0x2545F4914F6CDD1D) }
}

#[test]
fn numbers() {
    // integers at their limits, exactly (beyond 2^53 too)
    same(&[u64::MAX, 0, 1, 9007199254740993, 1 << 63]);
    same(&[i64::MIN, -1, 0, i64::MAX, -9007199254740993]);
    same(&[u128::MAX, 0, u64::MAX as u128 + 1, 10u128.pow(19), 10u128.pow(19) - 1, 10u128.pow(38) + 7]);
    same(&[i128::MIN, i128::MAX, -(10i128.pow(19)), -1]);
    same(&(u8::MAX, i8::MIN, u16::MAX, i16::MIN, u32::MAX, i32::MIN));
    // floats: serde_json's notation, from JS's shortest digits on the web
    let edges = [0.0, -0.0, 1.0, -1.0, 0.1, 0.3, 1.5, 100.0, 123.456, 12345.678, 1e15, 1e16, 1e17, 1.2345e16, 9007199254740992.0, 1e20, 1e21, 1e22,
        1e-4, 1e-5, 1e-6, 1e-7, 1.5e-7, 2.5e-5, 0.000123, 1e100, 1.5e300, -2.5e-10, f64::MAX, f64::MIN, f64::MIN_POSITIVE, 5e-324, 4.9406564584124654e-324,
        2.2250738585072009e-308, 1.7976931348623157e308, 0.1 + 0.2, 1.0 / 3.0, 2.0f64.powi(60), 2.0f64.powi(-60), 9.999999999999999e15, 9.9999999999999999e-6];
    for x in edges { same(&x); same(&-x) }
    let f32_edges = [0.0f32, -0.0, 0.1, 1.0, 1e7, 1e8, 1e10, 16777216.0, 3.4028235e38, 1e-7, 1e-10, 1.17549435e-38, 1e-45, 0.3, 2.5e-5, 1e15, 1e16, 123.456];
    for x in f32_edges { same(&x); same(&-x) }
    let mut r = Rng(0x9E3779B97F4A7C15);
    for _ in 0..2000 {
        let x = f64::from_bits(r.next());
        if x.is_finite() { same(&x) }
        let y = f32::from_bits(r.next() as u32);
        if y.is_finite() { same(&y) }
        // and "ordinary" ones: a few digits at some scale
        let z = (r.next() % 1_000_000) as f64 / 10f64.powi((r.next() % 12) as i32);
        same(&z);
    }
    // not finite: null, as serde_json writes it
    assert_eq!(json::to_string(&[f64::NAN, f64::INFINITY, f64::NEG_INFINITY]).unwrap(), "[null,null,null]");
    assert_eq!(json::to_string(&[f32::NAN, f32::INFINITY]).unwrap(), serde_json::to_string(&[f32::NAN, f32::INFINITY]).unwrap());
    // serde_json's reading rules: `1.0` and `1e2` are floats, `-0` is a float, beyond u64/i64 a float
    for t in ["0", "-0", "1", "-1", "1.0", "1e2", "1E+2", "0.5e-1", "-0.0", "18446744073709551615", "18446744073709551616", "-9223372036854775808",
        "-9223372036854775809", "123456789012345678901234567890", "1e308", "2.2250738585072014e-308", "4e-324", "1.7976931348623157e308", "12.5e-3"] {
        reads::<u64>(t);
        reads::<i64>(t);
        reads::<u32>(t);
        reads::<i8>(t);
        reads::<f64>(t);
        reads::<f32>(t);
        reads::<u128>(t);
        reads::<i128>(t);
        reads::<serde_json::Value>(t);
    }
    // -0 keeps its sign
    assert!(json::from_str::<f64>("-0").unwrap().is_sign_negative());
    // a float that is not exactly a decimal: the nearest, as JS's Number reads it
    assert_eq!(json::from_str::<f64>("0.1").unwrap(), 0.1);
    assert_eq!(json::from_str::<f64>("9007199254740993").unwrap(), 9007199254740992.0);
    // u128 beyond its range, a negative one, infinities
    for t in ["340282366920938463463374607431768211456", "-1", "1e400", "-1e400", "1.5"] { reads::<u128>(t); reads::<f64>(t) }
}

#[test]
fn strings() {
    let all_ascii: String = (0u8..128).map(|b| b as char).collect();
    same(&all_ascii);
    for s in ["", "plain", "é", "中文", "😀", "\u{2028}\u{2029}", "\u{feff}", "a\"b\\c/d", "\u{8}\u{c}\n\r\t", "\u{10ffff}", "mixed: \"é\" \\ 😀 \u{1}"] { same(&s.to_string()); same(&s.chars().next().unwrap_or('x')) }
    // escapes as written by other writers: \/, \u (upper and lower hex), surrogate pairs
    for t in ["\"\\/\"", "\"\\u00e9\\u00C9\"", "\"\\ud83d\\ude00\"", "\"\\uD83D\\uDE00x\"", "\"\\u0000\"", "\"a\\u2028b\"", "\"\\b\\f\\n\\r\\t\\\"\\\\\""] {
        reads::<String>(t);
    }
    // refused by both: lone surrogates, bad escapes, raw control characters, unterminated
    for t in ["\"\\ud83d\"", "\"\\ud83dx\"", "\"\\ude00\"", "\"\\ud83d\\u0041\"", "\"\\x\"", "\"\\u12\"", "\"\\u12g4\"", "\"a\nb\"", "\"\u{1}\"", "\"abc", "\"\\", "abc"] {
        reads::<String>(t);
    }
    // chars: one character only
    for t in ["\"a\"", "\"ab\"", "\"\"", "\"\\u00e9\""] { reads::<char>(t) }
}

#[test]
fn map_keys() {
    same(&BTreeMap::from([(-3i32, 1u8), (0, 2), (7, 3)]));
    same(&BTreeMap::from([(u128::MAX, "max".to_string()), (0, "zero".to_string())]));
    same(&BTreeMap::from([(i128::MIN, ())]));
    same(&BTreeMap::from([(true, 1), (false, 0)]));
    same(&BTreeMap::from([('k', 1)]));
    same(&BTreeMap::from([("Unit".to_string(), 1), ("k\u{0}\"".to_string(), 2)]));
    // numeric keys are quoted numbers, exactly
    for t in ["{\"1\": 0}", "{\"-5\": 0}", "{\"+3\": 0}", "{\" 3\": 0}", "{\"3 \": 0}", "{\"01\": 0}", "{\"1.5\": 0}", "{\"x\": 0}", "{\"\": 0}", "{\"4294967296\": 0}"] {
        reads::<BTreeMap<u32, u8>>(t);
        reads::<BTreeMap<i64, u8>>(t);
        reads::<BTreeMap<i128, u8>>(t);
    }
    for t in ["{\"true\": 1}", "{\"false\": 1}", "{\"yes\": 1}"] { reads::<BTreeMap<bool, u8>>(t) }
    // keys that are not strings are refused when written
    assert!(json::to_string(&BTreeMap::from([((1, 2), 3)])).is_err() && serde_json::to_string(&BTreeMap::from([((1, 2), 3)])).is_err());
    assert!(json::to_string(&BTreeMap::from([(None::<u8>, 3)])).is_err());
}

#[test]
fn refused() {
    // syntax: refused by both
    for t in ["", " ", "nul", "tru", "nulll", "[1,]", "[1 2]", "[", "]", "{\"a\":1,}", "{\"a\" 1}", "{\"a\":1", "{a:1}", "{1:1}", "01", "1.", "-", ".5", "+1", "1e", "1e+",
        "--1", "0x10", "NaN", "Infinity", "[1]]", "{} {}", "\"a\" \"b\"", "[\"a\",]"] {
        reads::<serde_json::Value>(t);
        reads::<Vec<u8>>(t);
    }
    // types: refused by both
    for t in ["\"7\"", "true", "null", "[]", "{}", "-1", "256", "1.5"] { reads::<u8>(t) }
    for t in ["1", "true", "[]", "{}", "null"] { reads::<String>(t) }
    for t in ["{\"id\": 1, \"title\": \"t\"}", "{\"id\": 1, \"title\": \"t\", \"done\": false, \"id\": 2}", "{\"id\": \"1\", \"title\": \"t\", \"done\": false}", "[1, \"t\"]", "\"Todo\"", "null"] {
        reads::<Todo>(t);
    }
    for t in ["\"Nope\"", "{\"Nope\": 1}", "{\"Unit\": 1}", "\"Newtype\"", "{\"Newtype\": 1, \"Unit\": null}", "{}", "7", "[\"Unit\"]", "{\"Tuple\": [1]}", "{\"Tuple\": [1, \"a\", 2]}"] {
        reads::<Shape>(t);
    }
    for t in ["[1, 2]", "[1, 2, 3, 4]", "[1]"] { reads::<(u8, u8, u8)>(t) }
    // nesting deeper than 128 is refused, as serde_json does
    let deep = |n: usize| "[".repeat(n) + &"]".repeat(n);
    reads::<serde_json::Value>(&deep(100));
    reads::<serde_json::Value>(&deep(200));
    // the one difference: serde_json also reads a struct from an array of its fields (which it never writes)
    assert!(serde_json::from_str::<Todo>("[1, \"t\", true]").is_ok() && json::from_str::<Todo>("[1, \"t\", true]").is_err());
}

#[test]
fn error_messages() {
    let e = |t: &str| json::from_str::<Todo>(t).unwrap_err().to_string();
    assert_eq!(e("{\"id\": \"1\"}"), "invalid type: string \"1\", expected u32");
    assert_eq!(e("{\"id\": 1.5}"), "invalid type: floating point `1.5`, expected u32");
    assert_eq!(e("{\"id\": -1}"), "invalid value: integer `-1`, expected u32");
    assert_eq!(e("{\"id\": 1, \"title\": \"t\"}"), "missing field `done`");
    assert_eq!(e("{\"id\": 1, \"id\": 1}"), "duplicate field `id`");
    assert_eq!(e("[1]"), "invalid type: sequence, expected struct Todo");
    assert_eq!(e("{\"id\": 1,}"), "trailing comma at line 1 column 10");
    assert_eq!(e("{\"id\":\n 1 2"), "expected `,` or `}` at line 2 column 4");
    assert_eq!(json::from_str::<Shape>("\"Round\"").unwrap_err().to_string(), "unknown variant `Round`, expected one of `Unit`, `Newtype`, `Tuple`, `Struct`");
    assert_eq!(json::from_str::<(u8, u8)>("[1]").unwrap_err().to_string(), "invalid length 1, expected a tuple of size 2");
    assert_eq!(json::from_str::<u8>("1 x").unwrap_err().to_string(), "trailing characters at line 1 column 3");
}

/// `ServerFnError` as Dioxus 0.8 declares it (derived serde, `details` a `serde_json::Value`): the wire form the
/// hand-written `Deserialize` and `ErrorDetails` must read and write
mod dioxus {
    use serde::{Deserialize, Serialize};
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
    pub enum ServerFnError {
        ServerError { message: String, code: u16, #[serde(skip_serializing_if = "Option::is_none")] details: Option<serde_json::Value> },
        Request(RequestError),
        StreamError(String),
        Registration(String),
        UnsupportedRequestMethod(String),
        MiddlewareError(String),
        Deserialization(String),
        Serialization(String),
        Args(String),
        MissingArg(String),
        Response(String),
    }
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
    pub enum RequestError { Builder(String), Serialization(String), Redirect(String), Status(String, u16), Timeout(String), Request(String), Connect(String), Body(String), Decode(String) }
}

fn all_errors() -> Vec<(ServerFnError, dioxus::ServerFnError)> {
    use dioxus::{RequestError as DR, ServerFnError as D};
    let details = serde_json::json!({ "field": "title", "limits": [1, 2.5, -3], "nested": { "ok": false, "none": null }, "text": "é \"q\"\n" });
    let s = || "why: \"quoted\" é\n".to_string();
    let mut v = vec![
        (ServerFnError::ServerError { message: s(), code: 404, details: None }, D::ServerError { message: s(), code: 404, details: None }),
        (ServerFnError::ServerError { message: s(), code: 422, details: Some(details.clone().into()) }, D::ServerError { message: s(), code: 422, details: Some(details) }),
        (ServerFnError::StreamError(s()), D::StreamError(s())),
        (ServerFnError::Registration(s()), D::Registration(s())),
        (ServerFnError::UnsupportedRequestMethod(s()), D::UnsupportedRequestMethod(s())),
        (ServerFnError::MiddlewareError(s()), D::MiddlewareError(s())),
        (ServerFnError::Deserialization(s()), D::Deserialization(s())),
        (ServerFnError::Serialization(s()), D::Serialization(s())),
        (ServerFnError::Args(s()), D::Args(s())),
        (ServerFnError::MissingArg(s()), D::MissingArg(s())),
        (ServerFnError::Response(s()), D::Response(s())),
    ];
    let reqs: Vec<(RequestError, DR)> = vec![
        (RequestError::Builder(s()), DR::Builder(s())),
        (RequestError::Serialization(s()), DR::Serialization(s())),
        (RequestError::Redirect(s()), DR::Redirect(s())),
        (RequestError::Status(s(), 503), DR::Status(s(), 503)),
        (RequestError::Timeout(s()), DR::Timeout(s())),
        (RequestError::Request(s()), DR::Request(s())),
        (RequestError::Connect(s()), DR::Connect(s())),
        (RequestError::Body(s()), DR::Body(s())),
        (RequestError::Decode(s()), DR::Decode(s())),
    ];
    v.extend(reqs.into_iter().map(|(a, b)| (ServerFnError::Request(a), D::Request(b))));
    v
}

#[test]
fn error_payloads() {
    for (ours, theirs) in all_errors() {
        // our error written by either codec is Dioxus's text, and each reads the other's
        let wire = serde_json::to_string(&theirs).unwrap();
        assert_eq!(json::to_string(&ours).unwrap(), wire);
        assert_eq!(serde_json::to_string(&ours).unwrap(), wire);
        assert_eq!(json::from_str::<ServerFnError>(&wire).unwrap(), ours, "{wire}");
        assert_eq!(serde_json::from_str::<ServerFnError>(&wire).unwrap(), ours, "{wire}");
        assert_eq!(serde_json::from_str::<dioxus::ServerFnError>(&json::to_string(&ours).unwrap()).unwrap(), theirs);
        // in an error response's body
        let p = ErrorPayload { message: ours.to_string(), code: ours.code(), data: Some(ours.clone()) };
        let body = json::to_string(&p).unwrap();
        assert_eq!(body, serde_json::to_string(&ErrorPayload { message: ours.to_string(), code: ours.code(), data: Some(theirs.clone()) }).unwrap());
        assert_eq!(json::from_str::<ErrorPayload<ServerFnError>>(&body).unwrap(), p);
    }
    // details of null are none, as with Dioxus's `Option<serde_json::Value>`
    let null = ServerFnError::ServerError { message: "m".into(), code: 500, details: Some(serde_json::Value::Null.into()) };
    assert_eq!(json::to_string(&null).unwrap(), "{\"ServerError\":{\"message\":\"m\",\"code\":500,\"details\":null}}");
    assert_eq!(json::from_str::<ServerFnError>(&json::to_string(&null).unwrap()).unwrap(), ServerFnError::status(500, "m"));
    // details: the JSON text as it came (its whitespace too)
    let e = json::from_str::<ServerFnError>("{\"ServerError\": {\"code\": 400, \"details\": { \"a\" : [1, 2.5 ] , \"b\":\"\\u00e9\" }, \"message\": \"m\", \"other\": 1}}").unwrap();
    let ServerFnError::ServerError { details: Some(d), .. } = &e else { panic!("{e:?}") };
    assert_eq!(d.json(), "{ \"a\" : [1, 2.5 ] , \"b\":\"\\u00e9\" }");
    #[derive(Deserialize, Debug, PartialEq)]
    struct D { a: Vec<f64>, b: String }
    assert_eq!(d.read::<D>().unwrap(), D { a: vec![1.0, 2.5], b: "é".into() });
    assert_eq!(ErrorDetails::new(&D { a: vec![0.5], b: "x".into() }.a).unwrap().json(), "[0.5]");
    // refused: unknown variants, missing fields, a unit-variant form, details that are not JSON
    for t in ["{\"Nope\": \"x\"}", "\"Args\"", "{\"ServerError\": {\"message\": \"m\"}}", "{\"ServerError\": {\"code\": 1, \"code\": 2, \"message\": \"m\"}}", "{\"Request\": {\"Status\": [\"m\"]}}",
        "{\"ServerError\": {\"message\": \"m\", \"code\": 1, \"details\": [1,]}}", "{\"Args\": 1}"] {
        reads::<ServerFnError>(t);
    }
}

#[test]
fn decoding_responses() {
    use lazuli_server::__private::decode;
    // a 2xx body is the value; an empty one is null
    assert_eq!(decode::<Vec<Todo>>(200, "[{\"id\":1,\"title\":\"a\",\"done\":false}]"), Ok(vec![Todo { id: 1, title: "a".into(), done: false }]));
    assert_eq!(decode::<()>(200, ""), Ok(()));
    assert_eq!(decode::<Option<u8>>(204, ""), Ok(None));
    assert!(matches!(decode::<u32>(200, "\"seven\""), Err(ServerFnError::Deserialization(_))));
    // an error body: its ServerFnError, or its message and status (and `data` as details), or the text
    let wire = serde_json::to_string(&dioxus::ServerFnError::ServerError { message: "short and stout".into(), code: 418, details: Some(serde_json::json!({"k": [true]})) }).unwrap();
    let body = format!("{{\"message\":\"teapot\",\"code\":418,\"data\":{wire}}}");
    assert_eq!(decode::<u8>(418, &body), Err(ServerFnError::ServerError { message: "short and stout".into(), code: 418, details: Some(serde_json::json!({"k": [true]}).into()) }));
    assert_eq!(decode::<u8>(400, "{\"message\":\"bad\",\"code\":400,\"data\":{\"Args\":\"no title\"}}"), Err(ServerFnError::Args("no title".into())));
    assert_eq!(decode::<u8>(409, "{\"message\":\"m\",\"code\":409}"), Err(ServerFnError::ServerError { message: "m".into(), code: 409, details: None }));
    assert_eq!(decode::<u8>(409, "{\"message\":\"m\",\"code\":409,\"data\":{\"why\":1}}"), Err(ServerFnError::ServerError { message: "m".into(), code: 409, details: Some(serde_json::json!({"why": 1}).into()) }));
    assert_eq!(decode::<u8>(500, "it broke"), Err(ServerFnError::ServerError { message: "HTTP 500: it broke".into(), code: 500, details: None }));
    assert_eq!(decode::<u8>(404, ""), Err(ServerFnError::ServerError { message: "HTTP 404: ".into(), code: 404, details: None }));
}

#[test]
fn bodies() {
    // what a client sends: the body arguments as a JSON object
    #[derive(Serialize)]
    struct Body<'a> { title: &'a str, tags: Vec<&'a str>, at: Option<f64>, n: u64 }
    let b = Body { title: "é \"x\"", tags: vec!["a", "b"], at: Some(1.0), n: u64::MAX };
    assert_eq!(lazuli_server::__private::json_body(&b).unwrap(), serde_json::to_string(&b).unwrap());
}
