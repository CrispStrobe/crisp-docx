//! Ollama (`/api/generate`).
//!
//! Local Ollama server, default `http://localhost:11434/api`. No auth.
//! Wire format is `{model, prompt, stream: false}` → `{response: "..."}`.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    build_translation_prompt, http, Language, ModelInfo, Provider, ProviderConfig, TranslateOptions,
};
use crate::Error;

const DEFAULT_BASE: &str = "http://localhost:11434/api";

pub(crate) struct OllamaProvider {
    model: String,
    base_url: String,
    http: reqwest::Client,
}

impl OllamaProvider {
    pub(crate) fn new(cfg: ProviderConfig) -> Result<Self, Error> {
        let base_url = cfg.base_url.unwrap_or_else(|| DEFAULT_BASE.to_string());
        let http = http::client("ollama")?;
        Ok(Self {
            model: cfg.model,
            base_url,
            http,
        })
    }
}

#[derive(Serialize)]
struct GenerateRequest<'a> {
    model: &'a str,
    prompt: &'a str,
    stream: bool,
    options: GenerateOptions,
}

#[derive(Serialize)]
struct GenerateOptions {
    temperature: f32,
}

#[derive(Deserialize)]
struct GenerateResponse {
    response: String,
    #[serde(default)]
    done_reason: Option<String>,
}

#[async_trait]
impl Provider for OllamaProvider {
    fn name(&self) -> &'static str {
        "ollama"
    }

    async fn translate(
        &self,
        text: &str,
        src: &Language,
        tgt: &Language,
        opts: &TranslateOptions,
    ) -> Result<String, Error> {
        let prompt = build_translation_prompt(text, src, tgt, opts);
        let url = format!("{}/generate", self.base_url);
        let body = GenerateRequest {
            model: &self.model,
            prompt: &prompt,
            stream: false,
            options: GenerateOptions {
                temperature: opts.temperature,
            },
        };
        let request = self.http.post(&url).json(&body);
        let bytes = http::send("ollama", request, opts.retries).await?;
        let parsed: GenerateResponse = serde_json::from_slice(&bytes)?;
        if parsed.done_reason.as_deref() == Some("length") {
            return Err(Error::Truncated("ollama"));
        }
        Ok(parsed.response.trim().to_string())
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, Error> {
        let url = format!("{}/tags", self.base_url);
        let request = self.http.get(&url);
        let text = http::send("ollama", request, http::FEW_RETRIES).await?;
        let v: Value = serde_json::from_slice(&text)?;
        let arr = v
            .get("models")
            .and_then(|d| d.as_array())
            .ok_or_else(|| Error::BadResponse {
                provider: "ollama",
                reason: "expected `models` array".into(),
            })?;
        let mut out = Vec::with_capacity(arr.len());
        for m in arr {
            let id = m
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                continue;
            }
            let psize = m
                .get("details")
                .and_then(|d| d.get("parameter_size"))
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string();
            out.push(ModelInfo {
                id,
                capabilities: format!("{psize} params"),
            });
        }
        Ok(out)
    }
}
