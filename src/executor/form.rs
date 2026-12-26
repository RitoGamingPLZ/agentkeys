//! `form = true`: the agent's JSON object as
//! `application/x-www-form-urlencoded` fields, nested the way Stripe (and
//! PHP, Rails) read them: `a[b]=c`, `items[0][price]=x`.

use mcp_warden_core::config::Preset;
use mcp_warden_core::error::{Result, WardenError};
use serde_json::Value;

/// The deepest nesting and the most fields of one body.
const MAX_DEPTH: usize = 8;
const MAX_FIELDS: usize = 1000;

/// The fields `body` is sent as. Anything that would be lost, or read as
/// something else than the JSON said, is refused. The checks on parameter
/// names hold for the encoded names too.
pub(crate) fn fields(preset: &Preset, body: &Value) -> Result<Vec<(String, String)>> {
    let Value::Object(_) = body else {
        return Err(refuse("the body must be a JSON object"));
    };
    let mut out = Vec::new();
    add(&mut out, String::new(), body, 0)?;
    let names = out
        .iter()
        .map(|(k, _)| (k.clone(), String::new()))
        .collect();
    super::http::check_query_and_body_keys(Some(&names), None)?;
    super::http::check_auth_query_name(preset, Some(&names))?;
    Ok(out)
}

fn add(out: &mut Vec<(String, String)>, name: String, value: &Value, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(refuse("the body is nested too deeply"));
    }
    let scalar = match value {
        Value::Null => return Err(refuse("null cannot be sent; leave the field out")),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            if items.is_empty() && depth > 0 {
                return Err(refuse("an empty list cannot be sent; leave the field out"));
            }
            for (i, item) in items.iter().enumerate() {
                add(out, format!("{name}[{i}]"), item, depth + 1)?;
            }
            return Ok(());
        }
        Value::Object(map) => {
            if map.is_empty() && depth > 0 {
                return Err(refuse(
                    "an empty object cannot be sent; leave the field out",
                ));
            }
            for (key, item) in map {
                if key.is_empty() || key.chars().any(|c| c == '[' || c == ']' || c.is_control()) {
                    return Err(refuse(
                        "a field name must not be empty or contain '[', ']' or control \
                         characters",
                    ));
                }
                let inner = if depth == 0 {
                    key.clone()
                } else {
                    format!("{name}[{key}]")
                };
                add(out, inner, item, depth + 1)?;
            }
            return Ok(());
        }
    };
    if out.len() == MAX_FIELDS {
        return Err(refuse("the body has too many fields"));
    }
    out.push((name, scalar));
    Ok(())
}

fn refuse(why: &str) -> WardenError {
    WardenError::Validation(format!("this preset sends form data: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn preset() -> Preset {
        serde_json::from_value(json!({
            "name": "p", "type": "http", "description": "",
            "approval": "prompt", "form": true,
        }))
        .unwrap()
    }

    fn pairs(body: Value) -> Vec<(String, String)> {
        fields(&preset(), &body).unwrap()
    }

    fn refused(body: Value) -> String {
        fields(&preset(), &body).unwrap_err().to_string()
    }

    #[test]
    fn nests_the_way_stripe_reads_it() {
        let got = pairs(json!({
            "amount": 500, "ratio": 1.5, "live": false, "note": "a&b=c",
            "a": { "b": "c" }, "items": [{ "price": "x" }, { "price": "y" }],
        }));
        let got: Vec<String> = got.iter().map(|(k, v)| format!("{k}={v}")).collect();
        assert_eq!(
            got,
            [
                "amount=500",
                "ratio=1.5",
                "live=false",
                "note=a&b=c",
                "a[b]=c",
                "items[0][price]=x",
                "items[1][price]=y",
            ]
        );
        assert!(pairs(json!({})).is_empty());
    }

    #[test]
    fn what_would_be_lost_or_misread_is_refused() {
        for (body, why) in [
            (json!("a=b"), "JSON object"),
            (json!([]), "JSON object"),
            (json!({ "a": [null] }), "null"),
            (json!({ "a": [] }), "empty list"),
            (json!({ "a": {} }), "empty object"),
            (json!({ "": 1 }), "field name"),
            (json!({ "a]": 1 }), "field name"),
            (json!({ "a": { "b\n": 1 } }), "field name"),
            (json!({ "_method": ["PUT"] }), "override the HTTP method"),
            (json!({ "a": [[[[[[[[[1]]]]]]]]] }), "too deeply"),
            (json!({ "a": vec![1; MAX_FIELDS + 1] }), "too many"),
        ] {
            let error = refused(body.clone());
            assert!(error.contains(why), "{body}: {error}");
        }
    }

    #[test]
    fn the_query_credential_cannot_be_set_as_a_field() {
        let mut p = preset();
        p.auth = serde_json::from_value(json!({ "type": "query", "name": "key", "secret": "k" }))
            .unwrap();
        let error = fields(&p, &json!({ "KEY": { "x": "mine" } })).unwrap_err();
        assert!(error.to_string().contains("credential"), "{error}");
    }
}
