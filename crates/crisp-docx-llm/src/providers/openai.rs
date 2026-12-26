//! OpenAI Chat Completions wire format + every provider that ships the
//! same wire-shape under a different host.
//!
//! Most "AI gateway" services (Groq, OpenRouter, Together, Cerebras,
//! Mistral, Nebius, Scaleway, Poe) expose the OpenAI Chat Completions
//! API verbatim. They all accept the same request body
//! (`{model, messages, temperature, max_tokens}`), use
//! `Authorization: Bearer …` for auth, and return the same response
//! shape (`choices[0].message.content`). We reuse one [`OpenAiProvider`]
//! impl for all of them; only the static name + default base URL
//! differ.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    build_translation_prompt, http, Language, ModelInfo, Provider, ProviderConfig, TranslateOptions,
};
use crate::Error;

pub(crate) struct OpenAiProvider {
    name: &'static str,
    /// `None` for a server of one's own that asks for no key.
    api_key: Option<String>,
    model: String,
    base_url: String,
    http: reqwest::Client,
}

impl OpenAiProvider {
    /// Build an OpenAI-compatible provider. `name` is the static tag
    /// used in errors/logs; `default_base` is the host used when the
    /// caller didn't override `cfg.base_url`.
    pub(crate) fn new(
        cfg: ProviderConfig,
        name: &'static str,
        default_base: &'static str,
    ) -> Result<Self, Error> {
        let api_key = cfg.api_key;
        if api_key.is_none() && cfg.base_url.is_none() {
            return Err(Error::Config(format!("{name} requires api_key")));
        }
        let base_url = cfg.base_url.unwrap_or_else(|| default_base.to_string());
        let http = http::client(name)?;
        Ok(Self {
            name,
            api_key,
            model: cfg.model,
            base_url,
            http,
        })
    }

    fn authorized(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.api_key {
            Some(key) => request.bearer_auth(key),
            None => request,
        }
    }
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    temperature: f32,
    max_tokens: u32,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'static str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatChoiceMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChatChoiceMessage {
    content: Option<String>,
}

#[async_trait]
impl Provider for OpenAiProvider {
    fn name(&self) -> &'static str {
        self.name
    }

    async fn translate(
        &self,
        text: &str,
        src: &Language,
        tgt: &Language,
        opts: &TranslateOptions,
    ) -> Result<String, Error> {
        let prompt = build_translation_prompt(text, src, tgt, opts);
        let url = format!("{}/chat/completions", self.base_url);
        let body = ChatRequest {
            model: &self.model,
            messages: vec![ChatMessage {
                role: "user",
                content: &prompt,
            }],
            temperature: opts.temperature,
            max_tokens: opts.max_tokens,
        };
        let request = self.authorized(self.http.post(&url)).json(&body);
        let bytes = http::send(self.name, request, opts.retries).await?;
        let chat: ChatResponse = serde_json::from_slice(&bytes)?;
        let choice = chat.choices.into_iter().next();
        match choice.as_ref().and_then(|c| c.finish_reason.as_deref()) {
            Some("length") => return Err(Error::Truncated(self.name)),
            Some("content_filter") => return Err(Error::Refused(self.name)),
            _ => {}
        }
        let content = choice
            .and_then(|c| c.message.content)
            .ok_or_else(|| Error::BadResponse {
                provider: self.name,
                reason: "missing choices[0].message.content".into(),
            })?;
        Ok(content.trim().to_string())
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, Error> {
        let url = format!("{}/models", self.base_url);
        let request = self.authorized(self.http.get(&url));
        let body = http::send(self.name, request, http::FEW_RETRIES).await?;
        let v: Value = serde_json::from_slice(&body)?;
        let arr = v
            .get("data")
            .and_then(|d| d.as_array())
            .ok_or_else(|| Error::BadResponse {
                provider: self.name,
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
            let cw = m.get("context_window").and_then(|v| v.as_u64());
            let caps = match cw {
                Some(ctx) => format!("ctx: {ctx}"),
                None => "Available".into(),
            };
            out.push(ModelInfo {
                id,
                capabilities: caps,
            });
        }
        Ok(out)
    }
}
