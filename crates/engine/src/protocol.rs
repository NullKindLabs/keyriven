use crate::util::truncate_text;
use serde::Serialize;
use serde_json::Value;

pub const ACTION_COPY: &str = "copy";
pub const ACTION_DISPLAY: &str = "display";
pub const ACTION_CONFIRM: &str = "confirm";

/// A single result item. Every field is always a string in the protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    pub title: String,
    pub subtitle: String,
    pub action: String,
    pub value: String,
}

impl Item {
    pub fn new(
        title: impl Into<String>,
        subtitle: impl Into<String>,
        action: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            subtitle: subtitle.into(),
            action: action.into(),
            value: value.into(),
        }
    }

    pub fn copy(
        title: impl Into<String>,
        subtitle: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self::new(title, subtitle, ACTION_COPY, value)
    }

    pub fn display(
        title: impl Into<String>,
        subtitle: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self::new(title, subtitle, ACTION_DISPLAY, value)
    }

    pub fn confirm(
        title: impl Into<String>,
        subtitle: impl Into<String>,
        token: impl Into<String>,
    ) -> Self {
        Self::new(title, subtitle, ACTION_CONFIRM, token)
    }
}

/// Response envelope: `{"id":...,"items":[...],"error":null|"..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Response {
    pub id: u64,
    pub items: Vec<Item>,
    pub error: Option<String>,
}

impl Response {
    pub fn ok(id: u64, items: Vec<Item>) -> Self {
        Self {
            id,
            items,
            error: None,
        }
    }

    pub fn error(id: u64, message: impl Into<String>) -> Self {
        Self {
            id,
            items: Vec::new(),
            error: Some(message.into()),
        }
    }

    pub fn error_bounded(id: u64, message: impl AsRef<str>, max_bytes: usize) -> Self {
        Self::error(id, truncate_text(message.as_ref(), max_bytes))
    }

    pub fn to_json_line(&self) -> String {
        // Serialization of these simple types cannot fail.
        serde_json::to_string(self)
            .unwrap_or_else(|_| r#"{"id":0,"items":[],"error":"serialization failed"}"#.to_owned())
    }
}

/// A validated request after checking the contract's strict ID and field types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Search { id: u64, query: String },
    Run { id: u64, value: String },
}

impl Request {
    pub fn id(&self) -> u64 {
        match self {
            Request::Search { id, .. } | Request::Run { id, .. } => *id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestError {
    pub id: u64,
    pub message: String,
}

/// Parse and validate one request line. Errors for valid envelopes with an
/// unsigned integer ID echo that ID; framing/JSON/ID failures use ID 0.
pub fn parse_request(line: &str) -> Result<Request, RequestError> {
    let value: Value = serde_json::from_str(line).map_err(|_| RequestError {
        id: 0,
        message: "Invalid JSON request".to_owned(),
    })?;
    let object = value.as_object().ok_or_else(|| RequestError {
        id: 0,
        message: "Request must be a JSON object".to_owned(),
    })?;

    // IDs must be JSON unsigned integers; floats, negatives and strings fail.
    let id_value = object.get("id");
    let id = match id_value {
        Some(Value::Number(number)) => match number.as_u64() {
            Some(id) if !number.is_f64() => id,
            _ => {
                return Err(RequestError {
                    id: 0,
                    message: "Request id must be an unsigned integer".to_owned(),
                })
            }
        },
        Some(_) => {
            return Err(RequestError {
                id: 0,
                message: "Request id must be an unsigned integer".to_owned(),
            })
        }
        None => {
            return Err(RequestError {
                id: 0,
                message: "Request is missing id".to_owned(),
            })
        }
    };

    let op = match object.get("op") {
        Some(Value::String(op)) => op.as_str(),
        Some(_) => {
            return Err(RequestError {
                id,
                message: "Field op must be a string".to_owned(),
            })
        }
        None => {
            return Err(RequestError {
                id,
                message: "Request is missing op".to_owned(),
            })
        }
    };

    match op {
        "search" => match object.get("query") {
            Some(Value::String(query)) => Ok(Request::Search {
                id,
                query: query.clone(),
            }),
            Some(_) => Err(RequestError {
                id,
                message: "Field query must be a string".to_owned(),
            }),
            None => Err(RequestError {
                id,
                message: "search requires a string query".to_owned(),
            }),
        },
        "run" => match object.get("value") {
            Some(Value::String(value)) => Ok(Request::Run {
                id,
                value: value.clone(),
            }),
            Some(_) => Err(RequestError {
                id,
                message: "Field value must be a string".to_owned(),
            }),
            None => Err(RequestError {
                id,
                message: "run requires a string value".to_owned(),
            }),
        },
        other => Err(RequestError {
            id,
            message: truncate_text(&format!("Unsupported op: {other}"), 160),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_search_and_run() {
        assert_eq!(
            parse_request(r#"{"id":1,"op":"search","query":"= 2+2"}"#).unwrap(),
            Request::Search {
                id: 1,
                query: "= 2+2".into()
            }
        );
        assert_eq!(
            parse_request(r#"{"id":2,"op":"run","value":"token"}"#).unwrap(),
            Request::Run {
                id: 2,
                value: "token".into()
            }
        );
    }

    #[test]
    fn rejects_bad_ids_with_id_zero() {
        for line in [
            r#"{"op":"search","query":"x"}"#,
            r#"{"id":-1,"op":"search","query":"x"}"#,
            r#"{"id":1.5,"op":"search","query":"x"}"#,
            r#"{"id":"1","op":"search","query":"x"}"#,
            r#"{"id":1.0,"op":"search","query":"x"}"#,
            r#"{"id":null,"op":"search","query":"x"}"#,
        ] {
            let err = parse_request(line).unwrap_err();
            assert_eq!(err.id, 0, "line: {line}");
        }
    }

    #[test]
    fn rejects_bad_json_and_shapes() {
        assert!(parse_request("{nope").is_err());
        assert!(parse_request("[]").is_err());
        assert!(parse_request("null").is_err());
        let err = parse_request(r#"{"id":7}"#).unwrap_err();
        assert_eq!(err.id, 7);
        let err = parse_request(r#"{"id":8,"op":"search"}"#).unwrap_err();
        assert_eq!(err.id, 8);
        let err = parse_request(r#"{"id":9,"op":"search","query":5}"#).unwrap_err();
        assert_eq!(err.id, 9);
        let err = parse_request(r#"{"id":10,"op":"run"}"#).unwrap_err();
        assert_eq!(err.id, 10);
        let err = parse_request(r#"{"id":11,"op":"run","value":false}"#).unwrap_err();
        assert_eq!(err.id, 11);
        let err = parse_request(r#"{"id":12,"op":"mystery"}"#).unwrap_err();
        assert_eq!(err.id, 12);
    }

    #[test]
    fn response_has_exact_envelope_and_item_fields() {
        let response = Response::ok(1, vec![Item::copy("4", "Calculator", "4")]);
        let value: Value = serde_json::from_str(&response.to_json_line()).unwrap();
        assert_eq!(
            value,
            json!({
                "id": 1,
                "items": [{"title":"4","subtitle":"Calculator","action":"copy","value":"4"}],
                "error": null
            })
        );
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 3);
        let item = &value["items"][0];
        for field in ["title", "subtitle", "action", "value"] {
            assert!(item.get(field).unwrap().is_string());
        }
        assert_eq!(item.as_object().unwrap().len(), 4);

        let err: Value =
            serde_json::from_str(&Response::error(2, "Readable message").to_json_line()).unwrap();
        assert_eq!(err, json!({"id":2,"items":[],"error":"Readable message"}));
    }

    #[test]
    fn error_text_is_bounded() {
        let response = Response::error_bounded(5, "x".repeat(100), 16);
        assert!(response.error.unwrap().len() <= 16);
    }
}
