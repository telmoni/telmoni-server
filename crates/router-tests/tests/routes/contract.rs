//! Check actual exchanges against the schema vocabulary used by the public contract.
use super::Reply;
use serde_json::Value;
use std::sync::OnceLock;

fn spec() -> &'static Value {
    static DOCUMENT: OnceLock<Value> = OnceLock::new();
    DOCUMENT
        .get_or_init(|| serde_json::from_str(include_str!("../../../api/openapi.json")).unwrap())
}

fn resolve(schema: &Value) -> &Value {
    if let Some(reference) = schema["$ref"].as_str() {
        spec()
            .pointer(reference.strip_prefix('#').unwrap())
            .expect("unresolved OpenAPI reference")
    } else {
        schema
    }
}

fn conforms(schema: &Value, value: &Value) -> bool {
    let s = resolve(schema);
    if let Some(parts) = s["allOf"].as_array() {
        return parts.iter().all(|part| conforms(part, value));
    }
    if let Some(variants) = s["oneOf"].as_array() {
        return variants.iter().filter(|v| conforms(v, value)).count() == 1;
    }
    if let Some(choices) = s["enum"].as_array()
        && !choices.contains(value)
    {
        return false;
    }
    match s["type"].as_str().unwrap() {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.as_str().is_some_and(|text| {
            let n = text.chars().count() as u64;
            n >= s["minLength"].as_u64().unwrap_or(0)
                && n <= s["maxLength"].as_u64().unwrap_or(u64::MAX)
                && match s["pattern"].as_str() {
                    None => true,
                    Some(_) if s["format"] == "uuid" => true,
                    Some("^tmp_[A-Za-z0-9_-]{43}$") => text
                        .strip_prefix(telmoni_types::prefix::WORKSPACE_KEY)
                        .is_some_and(telmoni_auth_provider::is_token),
                    Some("^tmc_[A-Za-z0-9_-]{43}$") => text
                        .strip_prefix(telmoni_types::prefix::CLI_TOKEN)
                        .is_some_and(telmoni_auth_provider::is_token),
                    Some(_) => panic!("unsupported string pattern"),
                }
                && (s["format"] != "uuid"
                    || uuid::Uuid::parse_str(text).is_ok_and(|v| v.to_string() == text))
        }),
        "number" | "integer" => {
            (s["type"] != "integer" || value.is_i64())
                && value.as_f64().is_some_and(|n| {
                    n >= s["minimum"].as_f64().unwrap_or(f64::NEG_INFINITY)
                        && n <= s["maximum"].as_f64().unwrap_or(f64::INFINITY)
                })
        }
        "array" => value.as_array().is_some_and(|items| {
            let n = items.len() as u64;
            n >= s["minItems"].as_u64().unwrap_or(0)
                && n <= s["maxItems"].as_u64().unwrap_or(u64::MAX)
                && items.iter().enumerate().all(|(i, v)| {
                    conforms(&s["items"], v)
                        && (s["uniqueItems"] != true || !items[..i].contains(v))
                })
        }),
        "object" => value.as_object().is_some_and(|obj| {
            let properties = s["properties"].as_object().unwrap();
            s["required"]
                .as_array()
                .unwrap()
                .iter()
                .all(|k| obj.contains_key(k.as_str().unwrap()))
                && obj.iter().all(|(k, v)| {
                    properties
                        .get(k)
                        .map_or(s["additionalProperties"] != false, |field| {
                            conforms(field, v)
                        })
                })
        }),
        other => panic!("unsupported type {other}"),
    }
}

fn check_refs(node: &Value) {
    match node {
        Value::Object(map) => {
            resolve(node);
            for child in map.values() {
                check_refs(child);
            }
        }
        Value::Array(values) => values.iter().for_each(check_refs),
        _ => {}
    }
}

#[test]
fn openapi_covers_every_registered_operation() {
    check_refs(spec());
    let mut ops = Vec::new();
    let mut names = std::collections::HashSet::new();
    for (path, methods) in spec()["paths"].as_object().unwrap() {
        for (method, op) in methods.as_object().unwrap() {
            let name = op["operationId"].as_str().unwrap();
            ops.push((format!("{} {path}", method.to_uppercase()), name));
            assert!(names.insert(name));
            let [tag] = op["tags"].as_array().unwrap().as_slice() else {
                panic!("Expected one resource group for {name}");
            };
            assert!(
                spec()["tags"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["name"] == *tag)
            );
            let security = &op["security"];
            match (method.as_str(), path.as_str()) {
                (
                    "post",
                    "/v1/auth/browser-sign-ins" | "/v1/auth/device-codes" | "/v1/auth/token",
                ) => {
                    assert_eq!(security, &serde_json::json!([]))
                }
                ("delete", "/v1/auth/session") => {
                    assert_eq!(security, &serde_json::json!([{},{"Session":[]}]))
                }
                ("get", "/v1/workspaces/{workspace}") => {
                    assert_eq!(security, &serde_json::json!([{"WorkspaceKey":[]}]))
                }
                _ => assert_eq!(security, &serde_json::json!([{"Session":[]}])),
            }
            for (status, response) in op["responses"].as_object().unwrap() {
                if status == "204" {
                    continue;
                }
                let json = &resolve(response)["content"]["application/json"];
                assert!(
                    conforms(&json["schema"], &json["example"]),
                    "{method} {path} {status}"
                );
            }
            for parameter in op["parameters"].as_array().unwrap() {
                if parameter["in"] == "path" {
                    let name = parameter["name"].as_str().unwrap();
                    assert!(path.contains(&format!("{{{name}}}")));
                    assert_eq!(parameter["required"], true);
                }
            }
            for segment in path.split('/').filter(|s| s.starts_with('{')) {
                assert!(
                    op["parameters"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|param| param["in"] == "path"
                            && param["name"] == segment[1..segment.len() - 1])
                );
            }
            let body = &op["requestBody"]["content"]["application/json"];
            if !body.is_null() {
                assert!(conforms(&body["schema"], &body["example"]), "{path}");
            }
        }
    }
    ops.sort_unstable();
    let expected: Vec<_> = telmoni_router_tests::API
        .iter()
        .map(|&(path, id)| (path.to_owned(), id))
        .collect();
    assert_eq!(ops, expected);
}

pub(super) fn exchange(method: &str, path: &str, body: Option<&str>, reply: &Reply) {
    let path = path.split('?').next().unwrap();
    let route = spec()["paths"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(template, _)| {
            let mut segments = path.split('/');
            template.split('/').all(|key| {
                segments
                    .next()
                    .is_some_and(|actual| key.starts_with('{') || key == actual)
            }) && segments.next().is_none()
        });
    let Some((template, methods)) = route else {
        assert_eq!(reply.status.as_u16(), 404);
        return;
    };
    let op = &methods[method.to_ascii_lowercase()];
    if reply.status.is_success()
        && let Some(data) = body
    {
        let schema = &op["requestBody"]["content"]["application/json"]["schema"];
        assert!(
            conforms(schema, &serde_json::from_str(data).unwrap()),
            "{method} {template} request"
        );
    }
    let response = resolve(&op["responses"][reply.status.as_str()]);
    assert!(!response.is_null(), "{method} {template} {}", reply.status);
    if reply.status.as_u16() == 204 {
        assert!(reply.body.is_empty());
        return;
    }
    assert_eq!(reply.header("content-type"), Some("application/json"));
    if let Some(headers) = response["headers"].as_object() {
        for (name, header) in headers {
            let value = reply.header(name);
            if header["required"] == true {
                assert!(value.is_some(), "{method} {template} missing {name}");
            }
            if let Some(value) = value {
                let schema = &header["schema"];
                let data = if schema["type"] == "integer" {
                    serde_json::from_str(value).unwrap()
                } else {
                    Value::String(value.into())
                };
                assert!(conforms(schema, &data), "{method} {template} {name}");
            }
        }
    }
    let data: Value = serde_json::from_str(&reply.body).unwrap();
    assert!(
        conforms(&response["content"]["application/json"]["schema"], &data),
        "{method} {template} response {}",
        reply.status
    );
}
