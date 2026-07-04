use std::collections::BTreeMap;

use serde_json::Value;

pub fn flatten_item(doc: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(content) = doc.pointer("/item/content") else {
        return out;
    };

    for key in ["title", "note"] {
        if let Some(s) = content.get(key).and_then(Value::as_str)
            && !s.is_empty()
        {
            out.insert(key.to_string(), s.to_string());
        }
    }

    if let Some(extra) = content.get("extra_fields").and_then(Value::as_array) {
        for field in extra {
            let Some(name) = field.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(tagged) = field.get("content").and_then(Value::as_object) else {
                continue;
            };
            let Some((tag, inner)) = tagged.iter().next() else {
                continue;
            };
            let value = match (tag.as_str(), inner) {
                ("Text" | "Hidden" | "Totp", Value::String(s)) => s.clone(),
                ("Timestamp", Value::Number(n)) => n.to_string(),
                _ => continue,
            };
            out.insert(name.to_string(), value);
        }
    }

    if let Some(typed) = content.get("content").and_then(Value::as_object)
        && let Some((tag, body)) = typed.iter().next()
        && let Some(fields) = body.as_object()
    {
        for (name, value) in fields {
            match value {
                Value::String(s) if !s.is_empty() => {
                    out.insert(name.clone(), s.clone());
                }
                Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_string) => {
                    let joined = items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ");
                    out.insert(name.clone(), joined);
                }
                _ => {}
            }
        }
        if tag == "Login"
            && let Some(totp) = fields.get("totp_uri").and_then(Value::as_str)
            && !totp.is_empty()
        {
            out.insert("totp".to_string(), totp.to_string());
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login_fixture() -> Value {
        serde_json::json!({
            "item": {
                "id": "item123",
                "share_id": "share123",
                "vault_id": "vault123",
                "content": {
                    "title": "db",
                    "note": "prod database",
                    "item_uuid": "uuid-1",
                    "content": {
                        "Login": {
                            "email": "",
                            "username": "app_user",
                            "password": "s3cr3t-pw",
                            "urls": ["https://db.example.com", "https://db2.example.com"],
                            "totp_uri": "otpauth://totp/x?secret=ABC",
                            "passkeys": []
                        }
                    },
                    "extra_fields": [
                        {"name": "api_key", "content": {"Hidden": "xyz-123"}},
                        {"name": "rotation", "content": {"Timestamp": 1750000000}}
                    ]
                },
                "state": "Active",
                "flags": [],
                "create_time": "2026-01-01T00:00:00",
                "modify_time": "2026-01-02T00:00:00"
            },
            "attachments": []
        })
    }

    #[test]
    fn flattens_login_item() {
        let map = flatten_item(&login_fixture());
        let expect = [
            ("title", "db"),
            ("note", "prod database"),
            ("api_key", "xyz-123"),
            ("rotation", "1750000000"),
            ("username", "app_user"),
            ("password", "s3cr3t-pw"),
            ("urls", "https://db.example.com, https://db2.example.com"),
            ("totp_uri", "otpauth://totp/x?secret=ABC"),
            ("totp", "otpauth://totp/x?secret=ABC"),
        ];
        for (k, v) in expect {
            assert_eq!(map.get(k).map(String::as_str), Some(v), "field {k}");
        }
        assert!(!map.contains_key("email"), "empty fields are skipped");
        assert!(
            !map.contains_key("passkeys"),
            "non-string arrays are skipped"
        );
        assert_eq!(map.len(), expect.len());
    }

    #[test]
    fn tolerates_unknown_item_types() {
        let doc = serde_json::json!({
            "item": {"content": {
                "title": "wifi-home",
                "note": "",
                "item_uuid": "u",
                "content": {"Wifi": {"ssid": "HomeNet", "password": "wpa-pass", "security": "Wpa2"}},
                "extra_fields": []
            }},
            "attachments": []
        });
        let map = flatten_item(&doc);
        assert_eq!(map.get("ssid").unwrap(), "HomeNet");
        assert_eq!(map.get("password").unwrap(), "wpa-pass");
        assert_eq!(map.get("title").unwrap(), "wifi-home");
        assert!(!map.contains_key("note"));
    }

    #[test]
    fn empty_document_yields_empty_map() {
        assert!(flatten_item(&serde_json::json!({})).is_empty());
    }
}
