//! `ServerFnError`: what a server function returns on failure, and how it crosses HTTP.
//!
//! Adapted from dioxus-fullstack-core 0.8.0-alpha.4 (`error.rs`: `ServerFnError`, `RequestError`) and
//! dioxus-fullstack 0.8.0-alpha.4 (`magic.rs`: `ErrorPayload`), https://github.com/DioxusLabs/dioxus, MIT OR
//! Apache-2.0 (used under MIT; notice in README.md). The variants and their serialized form are Dioxus's, so the
//! error bodies are the same on the wire; the messages are shorter (no `thiserror`, no debug dump of `details`).
//!
//! `Deserialize` is written by hand (the same form as derived, for JSON), and `details` is JSON text: a derived impl
//! and `serde_json::Value` would cost the web client about a third of what server functions add.
use serde::de::{self, DeserializeOwned, Deserializer, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::fmt;

/// `Result<T, ServerFnError>`
pub type ServerFnResult<T = ()> = Result<T, ServerFnError>;

/// Everything that can go wrong calling a server function: the function's own error (with an HTTP status), or one
/// on the way there and back
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ServerFnError {
    /// the function itself failed: a message, the HTTP status to answer with, and optional structured details
    ServerError {
        message: String,
        code: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        details: Option<ErrorDetails>,
    },
    /// (client) the server could not be reached, or the request could not be made
    Request(RequestError),
    StreamError(String),
    Registration(String),
    UnsupportedRequestMethod(String),
    MiddlewareError(String),
    /// (client) the response was not what the function returns
    Deserialization(String),
    /// (client) an argument could not be encoded
    Serialization(String),
    /// (server) the arguments in the request could not be decoded
    Args(String),
    MissingArg(String),
    Response(String),
    /// the function redirects (`return Err(redirect("/login"))`): the client navigates there, as Solid's `redirect()`
    Redirect { status: u16, location: String },
}

/// `redirect(location)`: what a server function returns to send the app elsewhere (`return Err(redirect("/login"))`,
/// as Solid's `throw redirect("/login")`): a query or an action that gets it navigates there, in the app when it is
/// one of its paths; a server rendering a page answers with the redirect
pub fn redirect(location: impl Into<String>) -> ServerFnError { ServerFnError::Redirect { status: 302, location: location.into() } }

impl ServerFnError {
    /// a server error (status 500) with a message
    pub fn new(message: impl ToString) -> ServerFnError { ServerFnError::ServerError { message: message.to_string(), code: 500, details: None } }
    /// a server error with its own status (`ServerFnError::status(404, "no such todo")`)
    pub fn status(code: u16, message: impl ToString) -> ServerFnError { ServerFnError::ServerError { message: message.to_string(), code, details: None } }
    /// the HTTP status a server answers with for it
    pub fn code(&self) -> u16 {
        match self {
            ServerFnError::ServerError { code, .. } => *code,
            ServerFnError::Request(RequestError::Status(_, code)) => *code,
            ServerFnError::Redirect { status, .. } => *status,
            _ => 500,
        }
    }
}

impl fmt::Display for ServerFnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, detail): (&str, &str) = match self {
            ServerFnError::ServerError { message, .. } => ("error running server function: ", message),
            ServerFnError::Request(e) => { f.write_str("error reaching server to call server function: ")?; return fmt::Display::fmt(e, f) }
            ServerFnError::StreamError(s) => ("error reading response body stream: ", s),
            ServerFnError::Registration(s) => ("error while trying to register the server function: ", s),
            ServerFnError::UnsupportedRequestMethod(s) => ("error trying to build `HTTP` method request: ", s),
            ServerFnError::MiddlewareError(s) => ("error running middleware: ", s),
            ServerFnError::Deserialization(s) => ("error deserializing server function results: ", s),
            ServerFnError::Serialization(s) => ("error serializing server function arguments: ", s),
            ServerFnError::Args(s) => ("error deserializing server function arguments: ", s),
            ServerFnError::MissingArg(s) => ("missing argument ", s),
            ServerFnError::Response(s) => ("error creating response ", s),
            ServerFnError::Redirect { location, .. } => ("redirect to ", location),
        };
        f.write_str(what)?;
        f.write_str(detail)
    }
}
impl std::error::Error for ServerFnError {}

impl From<serde_json::Error> for ServerFnError {
    fn from(e: serde_json::Error) -> Self { ServerFnError::Deserialization(e.to_string()) }
}

/// What went wrong making the request (Dioxus's `RequestError`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RequestError {
    Builder(String),
    Serialization(String),
    Redirect(String),
    Status(String, u16),
    Timeout(String),
    Request(String),
    Connect(String),
    Body(String),
    Decode(String),
}
impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, s): (&str, &str) = match self {
            RequestError::Builder(s) => ("error building request: ", s),
            RequestError::Serialization(s) => ("error serializing request body: ", s),
            RequestError::Redirect(s) => ("error following redirect: ", s),
            RequestError::Status(s, _) => ("error receiving status code: ", s),
            RequestError::Timeout(s) => ("error timing out: ", s),
            RequestError::Request(s) => ("error sending request: ", s),
            RequestError::Connect(s) => ("error upgrading connection: ", s),
            RequestError::Body(s) => ("request or response body error: ", s),
            RequestError::Decode(s) => ("error decoding response body: ", s),
        };
        f.write_str(what)?;
        f.write_str(s)
    }
}
impl std::error::Error for RequestError {}

/// An error response's body: `{"message": .., "code": .., "data": <the ServerFnError>}` (Dioxus's `ErrorPayload`)
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ErrorPayload<E> {
    pub message: String,
    pub code: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<E>,
}

/// A server error's structured details: any JSON value, kept as its text. On the wire it is the value itself, as
/// Dioxus's `Option<serde_json::Value>` is (`"details":{"field":"title"}`), written and read with serde_json's
/// `RawValue` protocol, which the web codec (json.rs) speaks too.
#[derive(Clone, PartialEq, Eq)]
pub struct ErrorDetails(String);
impl ErrorDetails {
    /// `value` as JSON
    pub fn new<T: ?Sized + Serialize>(value: &T) -> Result<ErrorDetails, ServerFnError> { crate::client::to_json(value).map(ErrorDetails) }
    /// the JSON text, compact (`{"field":"title"}`)
    pub fn json(&self) -> &str { &self.0 }
    /// the details read as a `T`
    pub fn read<T: DeserializeOwned>(&self) -> Result<T, ServerFnError> { crate::client::from_json(&self.0) }
}
impl From<serde_json::Value> for ErrorDetails {
    fn from(v: serde_json::Value) -> ErrorDetails { ErrorDetails::new(&v).expect("a serde_json::Value is always JSON") }
}
// (by hand: the JSON as it is, not a string's escaped Debug)
impl fmt::Debug for ErrorDetails { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.0) } }

/// serde_json's name for a value kept as its JSON text (its `RawValue`; the `raw_value` feature)
pub(crate) const RAW: &str = "$serde_json::private::RawValue";
impl Serialize for ErrorDetails {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct(RAW, 1)?;
        st.serialize_field(RAW, &self.0)?;
        st.end()
    }
}
impl<'de> Deserialize<'de> for ErrorDetails {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<ErrorDetails, D::Error> {
        struct Raw;
        impl<'de> Visitor<'de> for Raw {
            type Value = ErrorDetails;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("any valid JSON value") }
            // (the deserializer hands it over as a map: its own name, then the text)
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<ErrorDetails, M::Error> {
                if m.next_key::<de::IgnoredAny>()?.is_none() { return Err(de::Error::invalid_length(0, &self)) }
                Ok(ErrorDetails(m.next_value::<String>()?))
            }
        }
        d.deserialize_newtype_struct(RAW, Raw)
    }
}

// ---- Deserialize by hand, in the derived form: `{"Variant": content}` (`"Variant"` alone is not one: every variant
// has content), unknown variants an error, a struct variant's unknown fields ignored and its duplicate ones an error

const SERVER_FN_ERROR: &[&str] = &["ServerError", "Request", "StreamError", "Registration", "UnsupportedRequestMethod", "MiddlewareError", "Deserialization", "Serialization", "Args", "MissingArg", "Response"];
const REQUEST_ERROR: &[&str] = &["Builder", "Serialization", "Redirect", "Status", "Timeout", "Request", "Connect", "Body", "Decode"];
const SERVER_ERROR_FIELDS: &[&str] = &["message", "code", "details"];

/// a variant's name (or, `field`, a field's) as its index in `names`; an unknown field is `usize::MAX`
struct Index { names: &'static [&'static str], field: bool }
impl<'de> de::DeserializeSeed<'de> for Index {
    type Value = usize;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<usize, D::Error> { d.deserialize_identifier(self) }
}
impl<'de> Visitor<'de> for Index {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(if self.field { "field identifier" } else { "variant identifier" }) }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<usize, E> {
        match self.names.iter().position(|n| *n == s) {
            Some(i) => Ok(i),
            None if self.field => Ok(usize::MAX),
            None => Err(E::unknown_variant(s, self.names)),
        }
    }
}

impl<'de> Deserialize<'de> for ServerFnError {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<ServerFnError, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = ServerFnError;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("enum ServerFnError") }
            fn visit_enum<A: EnumAccess<'de>>(self, a: A) -> Result<ServerFnError, A::Error> {
                let (i, v) = a.variant_seed(Index { names: SERVER_FN_ERROR, field: false })?;
                Ok(match i {
                    0 => v.struct_variant(SERVER_ERROR_FIELDS, ServerError)?,
                    1 => ServerFnError::Request(v.newtype_variant()?),
                    _ => {
                        let s: String = v.newtype_variant()?;
                        match i {
                            2 => ServerFnError::StreamError(s),
                            3 => ServerFnError::Registration(s),
                            4 => ServerFnError::UnsupportedRequestMethod(s),
                            5 => ServerFnError::MiddlewareError(s),
                            6 => ServerFnError::Deserialization(s),
                            7 => ServerFnError::Serialization(s),
                            8 => ServerFnError::Args(s),
                            9 => ServerFnError::MissingArg(s),
                            _ => ServerFnError::Response(s),
                        }
                    }
                })
            }
        }
        d.deserialize_enum("ServerFnError", SERVER_FN_ERROR, V)
    }
}
/// `ServerFnError::ServerError`'s fields
struct ServerError;
impl<'de> Visitor<'de> for ServerError {
    type Value = ServerFnError;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("struct variant ServerFnError::ServerError") }
    fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<ServerFnError, M::Error> {
        let (mut message, mut code, mut details) = (None, None, None);
        while let Some(k) = m.next_key_seed(Index { names: SERVER_ERROR_FIELDS, field: true })? {
            let dup = match k {
                0 => message.replace(m.next_value::<String>()?).is_some(),
                1 => code.replace(m.next_value::<u16>()?).is_some(),
                2 => details.replace(m.next_value::<Option<ErrorDetails>>()?).is_some(),
                _ => { m.next_value::<de::IgnoredAny>()?; false }
            };
            if dup { return Err(de::Error::duplicate_field(SERVER_ERROR_FIELDS[k])) }
        }
        Ok(ServerFnError::ServerError {
            message: message.ok_or_else(|| de::Error::missing_field("message"))?,
            code: code.ok_or_else(|| de::Error::missing_field("code"))?,
            details: details.flatten(),
        })
    }
}

impl<'de> Deserialize<'de> for RequestError {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<RequestError, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = RequestError;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("enum RequestError") }
            fn visit_enum<A: EnumAccess<'de>>(self, a: A) -> Result<RequestError, A::Error> {
                let (i, v) = a.variant_seed(Index { names: REQUEST_ERROR, field: false })?;
                if i == 3 { return v.tuple_variant(2, Status) }
                let s: String = v.newtype_variant()?;
                Ok(match i {
                    0 => RequestError::Builder(s),
                    1 => RequestError::Serialization(s),
                    2 => RequestError::Redirect(s),
                    4 => RequestError::Timeout(s),
                    5 => RequestError::Request(s),
                    6 => RequestError::Connect(s),
                    7 => RequestError::Body(s),
                    _ => RequestError::Decode(s),
                })
            }
        }
        d.deserialize_enum("RequestError", REQUEST_ERROR, V)
    }
}
/// `RequestError::Status(message, status)`
struct Status;
impl<'de> Visitor<'de> for Status {
    type Value = RequestError;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("tuple variant RequestError::Status") }
    fn visit_seq<S: SeqAccess<'de>>(self, mut s: S) -> Result<RequestError, S::Error> {
        let m: String = s.next_element()?.ok_or_else(|| de::Error::invalid_length(0, &self))?;
        let c: u16 = s.next_element()?.ok_or_else(|| de::Error::invalid_length(1, &self))?;
        Ok(RequestError::Status(m, c))
    }
}
