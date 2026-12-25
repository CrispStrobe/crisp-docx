//! Anthropic (`/v1/messages`).
//!
//! Wire format diverges from OpenAI: uses `x-api-key` header instead of
//! `Authorization: Bearer`, requires the `anthropic-version` header, and
//! the response field is `content[0].text` rather than `choices[0].message.content`.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    build_translation_prompt, http, Language, ModelInfo, Provider, ProviderConfig, TranslateOptions,
};
use crate::Error;

const DEFAULT_BASE: &str = "https://api.anthropic.com/v1";
const API_VERSION: &str = "2023-06-01";

pub(crate) struct AnthropicProvider {
    api_key: String,
    model: String,
    base_url: String,
    http: reqwest::Client,
}

impl AnthropicProvider {
    pub(crate) fn new(cfg: ProviderConfig) -> Result<Self, Error> {
        let api_key = cfg
            .api_key
            .ok_or_else(|| Error::Config("anthropic requires api_key".into()))?;
        let base_url = cfg.base_url.unwrap_or_else(|| DEFAULT_BASE.to_string());
        let http = http::client("anthropic")?;
        Ok(Self {
            api_key,
            model: cfg.model,
            base_url,
            http,
        })
    }
}

#[derive(Serialize)]
struct MessagesRequest<'a> {
    model: &'a str,
    messages: Vec<Message<'a>>,
    max_tokens: u32,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'static str,
    content: &'a str,
}

#[derive(Deserialize)]
struct MessagesResponse {
    content: Vec<ContentBlock>,
    #[serde(default)]
    stop_reason: Option<String>,
}

#[derive(Deserialize)]
struct ContentBlock {
    #[serde(rename = "type")]
    block_type: String,
    #[serde(default)]
    text: Option<String>,
}

#[async_trait]
impl Provider for AnthropicProvider {
    fn name(&self) -> &'static str {
        "anthropic"
    }

    async fn translate(
        &self,
        text: &str,
        src: &Language,
        tgt: &Language,
        opts: &TranslateOptions,
    ) -> Result<String, Error> {
        let prompt = build_translation_prompt(text, src, tgt, opts.prompt_style);
        let url = format!("{}/messages", self.base_url);
        let body = MessagesRequest {
            model: &self.model,
            messages: vec![Message {
                role: "user",
                content: &prompt,
            }],
            // The thinking of current models counts as well.
            max_tokens: opts.max_tokens.max(16_000),
        };
        let request = self
            .http
            .post(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .json(&body);
        let bytes = http::send("anthropic", request, opts.retries).await?;
        let parsed: MessagesResponse = serde_json::from_slice(&bytes)?;
        match parsed.stop_reason.as_deref() {
            Some("max_tokens" | "model_context_window_exceeded") => {
                return Err(Error::Truncated("anthropic"))
            }
            Some("refusal") => return Err(Error::Refused("anthropic")),
            _ => {}
        }
        let text = parsed
            .content
            .into_iter()
            .find(|b| b.block_type == "text")
            .and_then(|b| b.text)
            .ok_or_else(|| Error::BadResponse {
                provider: "anthropic",
                reason: "no text block in response.content".into(),
            })?;
        Ok(text.trim().to_string())
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, Error> {
        let url = format!("{}/models", self.base_url);
        let request = self
            .http
            .get(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION);
        let text = http::send("anthropic", request, http::FEW_RETRIES).await?;
        let v: Value = serde_json::from_slice(&text)?;
        let arr = v
            .get("data")
            .and_then(|d| d.as_array())
            .ok_or_else(|| Error::BadResponse {
                provider: "anthropic",
                reason: "expected `data` array".into(),
            })?;
        let mut out = Vec::with_capacity(arr.len());
        for m in arr {
            let id = m
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                continue;
            }
            let display = m
                .get("display_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let caps = if display.is_empty() {
                "Available".to_string()
            } else {
                format!("Display: {display}")
            };
            out.push(ModelInfo {
                id,
                capabilities: caps,
            });
        }
        Ok(out)
    }
}
