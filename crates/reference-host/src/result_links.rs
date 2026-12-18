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
        for field in ["results", "outputs", "output", "data"] {
            let Some(items) = response.get(field) else {
                continue;
            };
            for item in items
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(items))
            {
                let Some(url) = item["url"].as_str() else {
                    continue;
                };
                if url.starts_with("https://") {
                    if links.len() == 256 {
                        links.pop_front();
                    }
                    links.push_back(Sha256::digest(url).into());
                }
            }
        }
    }

    pub(super) fn permits(&self, plan: &Value, credential: Option<&str>) -> bool {
        let Some(url) = plan["url"].as_str() else {
            return false;
        };
        credential.is_none()
            && plan["method"] == "GET"
            && plan["sink"]["kind"] == "media"
            && plan["body"]["kind"] == "none"
            && ["headers", "generatedHeaders"]
                .iter()
                .all(|k| plan[*k].as_array().is_some_and(Vec::is_empty))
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
