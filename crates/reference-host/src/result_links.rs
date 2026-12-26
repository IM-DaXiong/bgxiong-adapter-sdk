//! Exact media links returned by a credentialed API during one broker invocation.
//! Keep only bounded digests, never signed URLs or reusable origin grants.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, sync::Mutex};

#[derive(Default)]
pub(super) struct ResultLinks(Mutex<VecDeque<[u8; 32]>>);

impl ResultLinks {
    pub(super) fn remember(&self, bytes: &[u8]) {
        let Ok(response) = serde_json::from_slice::<Value>(bytes) else {
            return;
        };
        let Ok(mut links) = self.0.lock() else { return };
        // Only follow structured output fields, never links in prompts, inputs or logs.
        fn collect(node: &Value, links: &mut VecDeque<[u8; 32]>) {
            match node {
                Value::String(url) if url.starts_with("https://") => {
                    if links.len() == 256 {
                        links.pop_front();
                    }
                    links.push_back(Sha256::digest(url).into());
                }
                Value::Array(items) => {
                    for item in items {
                        collect(item, links);
                    }
                }
                Value::Object(fields) => {
                    for (name, child) in fields {
                        // Providers can add nesting and field names without a host update.
                        // Ignore echoed input and diagnostic branches. A link grants no
                        // authority over a different path, query, header or credential.
                        if !matches!(
                            name.as_str(),
                            "input"
                                | "inputs"
                                | "request"
                                | "prompt"
                                | "parameters"
                                | "logs"
                                | "error"
                                | "debug"
                                | "metadata"
                        ) && (!child.is_string()
                            || !matches!(name.as_str(), "message" | "content" | "text"))
                        {
                            collect(child, links);
                        }
                    }
                }
                _ => {}
            }
        }
        collect(&response, &mut links);
    }

    pub(super) fn permits(&self, plan: &Value, credential: Option<&str>) -> bool {
        let Some(url) = plan["url"].as_str() else {
            return false;
        };
        credential.is_none()
            && plan["method"] == "GET"
            && plan["sink"]["kind"] == "media"
            && plan["body"]["kind"] == "none"
            && plan["generatedHeaders"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && plan["headers"].as_array().is_some_and(|headers| {
                headers.is_empty()
                    || (headers.len() == 1
                        && headers[0]["name"] == "Referer"
                        && headers[0]["value"].as_str().is_some_and(|v| {
                            url::Url::parse(v).is_ok_and(|u| {
                                u.scheme() == "https" && u.origin().ascii_serialization() + "/" == v
                            })
                        }))
            })
            && self
                .0
                .lock()
                .is_ok_and(|links| links.contains(&Sha256::digest(url).into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn nested_outputs_are_scoped_and_ignore_input_links() {
        let links = ResultLinks::default();
        let url = "https://rotating.example/asset?signature=a";
        let mut plan = json!({"method":"GET","url":url,"sink":{"kind":"media"},"body":{"kind":"none"},
            "headers":[{"name":"Referer","value":"https://provider.example/"}],"generatedHeaders":[]});
        links.remember(
            &serde_json::to_vec(&json!({"data":{"input":{"url":url},"prompt":url}})).unwrap(),
        );
        assert!(!links.permits(&plan, None));
        links.remember(
            &serde_json::to_vec(&json!({"data":[{"outputs":[{"video":{"url":url}}]}]})).unwrap(),
        );
        assert!(links.permits(&plan, None));
        plan["headers"][0]["value"] = json!("https://provider.example/?secret=x");
        assert!(!links.permits(&plan, None));
    }

    #[test]
    fn exact_media_get_only_in_the_receiving_broker() {
        let links = ResultLinks::default();
        let url = "https://new-cdn.example/file.png?signature=abc";
        let plan = json!({"method":"GET","url":url,"sink":{"kind":"media"},"body":{"kind":"none"},
            "headers":[],"generatedHeaders":[]});
        assert!(!links.permits(&plan, None));
        links.remember(&serde_json::to_vec(&json!({"results":[{"url":url}]})).unwrap());
        assert!(links.permits(&plan, None));
        assert!(!ResultLinks::default().permits(&plan, None));
        assert!(!links.permits(&plan, Some("key")));
        for (key, value) in [
            (
                "url",
                json!("https://new-cdn.example/file.png?signature=xyz"),
            ),
            ("method", json!("POST")),
            ("headers", json!([{"name":"Cookie"}])),
            ("generatedHeaders", json!([{"kind":"bearer"}])),
            ("body", json!({"kind":"bytes"})),
            ("sink", json!({"kind":"buffer"})),
        ] {
            let mut changed = plan.clone();
            changed[key] = value;
            assert!(!links.permits(&changed, None));
        }
    }
}
