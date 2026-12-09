//! Translating messages with a LibreTranslate server of one's own choosing
//! (self-hosted; maybe one from RaijinHub later). Into the app language.
//!
//! POST <server>/translate {q, source: "auto", target, format: "text", api_key}
//! → {translatedText, detectedLanguage: {language}}.

use serde::Deserialize;

#[derive(Debug, Clone)]
pub enum Translation {
    Loading,
    /// The text and the language it came from (if the server said).
    Done(String, Option<String>),
    Failed(String),
}

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "translatedText")]
    text: Option<String>,
    #[serde(rename = "detectedLanguage")]
    detected: Option<Detected>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Detected {
    language: Option<String>,
}

/// LibreTranslate's names differ for Chinese (newer: zh-Hans).
fn target_code(app: &str) -> &str {
    match app {
        "zh" => "zh-Hans",
        other => other,
    }
}

pub async fn translate(server: String, key: Option<String>, text: String, app_lang: &'static str) -> Result<(String, Option<String>), String> {
    let base = server.trim().trim_end_matches('/');
    let base = if base.starts_with("http://") || base.starts_with("https://") { base.to_string() } else { format!("https://{base}") };
    let url = format!("{base}/translate");
    let mut target = target_code(app_lang).to_string();
    for attempt in 0..2 {
        let mut body = serde_json::json!({ "q": text, "source": "auto", "target": target, "format": "text" });
        if let Some(k) = key.as_deref().filter(|k| !k.trim().is_empty()) {
            body["api_key"] = k.trim().into();
        }
        let res = crate::media::http()
            .post(&url)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .timeout(std::time::Duration::from_secs(25))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = res.status();
        let bytes = res.bytes().await.map_err(|e| e.to_string())?;
        let answer: Answer = serde_json::from_slice(&bytes).map_err(|e| format!("{status}: {e}"))?;
        if let Some(t) = answer.text {
            return Ok((t, answer.detected.and_then(|d| d.language)));
        }
        // Older servers know Chinese only as "zh".
        if attempt == 0 && target == "zh-Hans" {
            target = "zh".into();
            continue;
        }
        return Err(answer.error.unwrap_or_else(|| status.to_string()));
    }
    Err("no answer".into())
}

/// Server set? (No default yet.)
pub fn configured(server: &Option<String>) -> bool {
    server.as_deref().is_some_and(|s| !s.trim().is_empty())
}
