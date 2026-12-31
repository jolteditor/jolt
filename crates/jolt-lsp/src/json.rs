//! JSON-RPC's values, for both sides of a server.

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::client::Failure;

/// A message with its parameters.
pub(crate) fn message(mut message: Value, params: Value) -> Value {
    // JSON-RPC allows no `null` parameters.
    if !params.is_null() {
        message["params"] = params;
    }
    message
}

pub(crate) fn to_value(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("LSP's types have string keys")
}

pub(crate) fn to_vec(value: &Value) -> Vec<u8> {
    value.to_string().into_bytes()
}

pub(crate) fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, Failure> {
    serde_json::from_value(value).map_err(|error| Failure::Invalid(error.to_string()))
}
