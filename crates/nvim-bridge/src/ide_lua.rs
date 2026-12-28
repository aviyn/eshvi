//! Neovim behind Claude Code's IDE connection (the `ide` crate): its tools are the functions of
//! `ide.lua`.

use ide::{Answer, Editor};
use nvim_rs::Value;
use serde_json::{json, Value as Json};

use crate::Nvim;

pub(crate) struct Lua(pub Nvim);

impl Editor for Lua {
    fn name(&self) -> &'static str {
        "Eshvi-n"
    }

    /// Call `Eshvi.ide.<what>(args)` in Neovim.
    fn ask(&self, what: &'static str, args: Json) -> Answer {
        let nvim = self.0.clone();
        Box::pin(async move {
            let code = format!("return Eshvi.ide.{what}(...)");
            match nvim.exec_lua(&code, vec![to_value(&args)]).await {
                Ok(v) => Ok(to_json(&v)),
                Err(e) => Err(format!("{what}: {e}")),
            }
        })
    }
}

pub(crate) fn to_value(j: &Json) -> Value {
    match j {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::from(*b),
        Json::Number(n) => n.as_i64().map(Value::from).or_else(|| n.as_f64().map(Value::from)).unwrap_or(Value::Nil),
        Json::String(s) => Value::from(s.as_str()),
        Json::Array(a) => Value::Array(a.iter().map(to_value).collect()),
        Json::Object(o) => Value::Map(o.iter().map(|(k, v)| (Value::from(k.as_str()), to_value(v))).collect()),
    }
}

pub(crate) fn to_json(v: &Value) -> Json {
    match v {
        Value::Nil => Json::Null,
        Value::Boolean(b) => json!(b),
        Value::Integer(i) => i.as_i64().map_or_else(|| json!(i.as_u64()), |i| json!(i)),
        Value::F32(f) => json!(f),
        Value::F64(f) => json!(f),
        // (Not UTF-8, a file name for one: what can be read of it, not nothing.)
        Value::String(s) => json!(String::from_utf8_lossy(s.as_bytes())),
        Value::Binary(b) => json!(String::from_utf8_lossy(b)),
        Value::Array(a) => Json::Array(a.iter().map(to_json).collect()),
        Value::Map(m) => {
            // An empty Lua table comes as an empty map; keep it a list.
            if m.is_empty() {
                return json!([]);
            }
            Json::Object(m.iter().map(|(k, v)| (k.as_str().map_or_else(|| k.to_string(), str::to_owned), to_json(v))).collect())
        }
        Value::Ext(..) => Json::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() {
        let j = json!({ "a": [1, "x", true, null], "b": { "c": 2.5 } });
        assert_eq!(to_json(&to_value(&j)), j);
    }
}
