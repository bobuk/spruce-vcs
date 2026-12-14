use crate::error::Error;
use serde_json::{Map, Value, json};

pub struct Out {
    pub human: String,
    pub data: Value,
    pub next: Vec<String>,
}

impl Out {
    pub fn new(human: impl Into<String>, data: Value) -> Out {
        Out { human: human.into(), data, next: vec![] }
    }

    pub fn next(mut self, cmd: impl Into<String>) -> Out {
        self.next.push(cmd.into());
        self
    }
}

/// The `--json` document of a successful operation: `ok: true`, the data's fields, the next commands.
pub fn ok_json(out: &Out) -> Value {
    let mut obj = Map::new();
    obj.insert("ok".into(), Value::Bool(true));
    match &out.data {
        Value::Object(m) => obj.extend(m.clone()),
        Value::Null => {}
        v => {
            obj.insert("result".into(), v.clone());
        }
    }
    obj.insert("recommended_next_commands".into(), json!(out.next));
    Value::Object(obj)
}

/// The `--json` document of a failure: `ok: false`, `error: {code, kind, message}`, extra data, next commands.
pub fn err_json(e: &Error) -> Value {
    let mut obj = Map::new();
    obj.insert("ok".into(), Value::Bool(false));
    obj.insert("error".into(), json!({ "code": e.code(), "kind": e.slug, "message": e.message }));
    if let Value::Object(m) = &e.data {
        obj.extend(m.clone());
    }
    obj.insert("recommended_next_commands".into(), json!(e.next));
    Value::Object(obj)
}
