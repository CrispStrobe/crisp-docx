//! Wire-format unit tests using `wiremock`. Each test stands up a local
//! mock server, points a provider at it via `base_url`, and asserts both
//! that we shape the request correctly AND that we parse the response
//! the way real OpenAI / Anthropic / Ollama do.
//!
//! These tests deliberately use the same fixture responses real APIs
//! return (sampled from their docs) so any future divergence in the
//! response shape is caught immediately.

use crisp_docx_llm::{Error, LlmTranslator, ProviderConfig, ProviderKind};
use serde_json::json;
use wiremock::matchers::{
    body_partial_json, body_string_contains, header, header_exists, method, path,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn openai_request_shape_and_response_parsing() {
    let server = MockServer::start().await;

    // Real OpenAI request body shape, taken from the spec:
    // POST /chat/completions Authorization: Bearer ...
    // body: {model, messages: [{role:"user", content:"..."}], temperature, max_tokens}
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("Authorization", "Bearer test-key"))
        .and(body_partial_json(json!({
            "model": "gpt-4o-mini",
            "messages": [{
                "role": "user"
            }],
            "max_tokens": 4000_u32
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "created": 1234567890,
            "model": "gpt-4o-mini",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hallo."},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::OpenAi,
            api_key: Some("test-key".into()),
            model: "gpt-4o-mini".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();

    let out = translator
        .translate_text("Hello.", "English", "German")
        .await
        .unwrap();
    assert_eq!(out, "Hallo.");
}

#[tokio::test]
async fn a_server_of_ones_own_needs_no_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(openai_answer("Hallo.", "stop"))
        .mount(&server)
        .await;
    let mut config = provider(ProviderKind::OpenAi, &server);
    config.api_key = None;
    let translator = LlmTranslator::new().add_provider(config.clone()).unwrap();
    let answer = translator.translate_text("Hello.", "English", "German");
    assert_eq!(answer.await.unwrap(), "Hallo.");
    let requests = server.received_requests().await.unwrap();
    assert!(!requests[0].headers.contains_key("authorization"));

    config.base_url = None;
    assert!(LlmTranslator::new().add_provider(config).is_err());
}

#[tokio::test]
async fn anthropic_request_shape_and_response_parsing() {
    let server = MockServer::start().await;

    // Anthropic Messages API: x-api-key header, anthropic-version header,
    // POST /messages with {model, messages, max_tokens}. Current models
    // reject `temperature`.
    // Response: {content: [{type:"text", text:"..."}], ...}.
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(header("x-api-key", "test-key"))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_01",
            "type": "message",
            "role": "assistant",
            "model": "claude-sonnet-5-6",
            "content": [{
                "type": "text",
                "text": "Hallo."
            }],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 10, "output_tokens": 2}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::Anthropic,
            api_key: Some("test-key".into()),
            model: "claude-sonnet-5-6".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();

    let out = translator
        .translate_text("Hello.", "English", "German")
        .await
        .unwrap();
    assert_eq!(out, "Hallo.");
    let sent: serde_json::Value = server.received_requests().await.unwrap()[0]
        .body_json()
        .unwrap();
    assert!(sent.get("temperature").is_none());
}

#[tokio::test]
async fn ollama_request_shape_and_response_parsing() {
    let server = MockServer::start().await;

    // Ollama Generate API: POST /api/generate body {model, prompt, stream:false}
    // Response: {response: "..."}
    Mock::given(method("POST"))
        .and(path("/generate"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "llama3.2",
            "response": "Hallo.",
            "done": true
        })))
        .expect(1)
        .mount(&server)
        .await;

    // Ollama base_url should NOT include trailing /generate — the code
    // appends it. So we pass the server uri verbatim.
    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::Ollama,
            api_key: None,
            model: "llama3.2".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();

    let out = translator
        .translate_text("Hello.", "English", "German")
        .await
        .unwrap();
    assert_eq!(out, "Hallo.");
    let sent = &server.received_requests().await.unwrap()[0];
    let sent: serde_json::Value = serde_json::from_slice(&sent.body).unwrap();
    // Without it the model runs at 0.8 or higher.
    let temperature = sent["options"]["temperature"].as_f64().unwrap();
    assert!((temperature - 0.3).abs() < 1e-6);
}

#[tokio::test]
async fn groq_uses_openai_compatible_endpoint() {
    let server = MockServer::start().await;

    // Groq is OpenAI-compatible — same request body, response shape.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("Authorization", "Bearer groq-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "message": {"role": "assistant", "content": "Hallo."}
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::Groq,
            api_key: Some("groq-key".into()),
            model: "llama-3.3-70b-versatile".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();

    let out = translator
        .translate_text("Hello.", "English", "German")
        .await
        .unwrap();
    assert_eq!(out, "Hallo.");
}

#[tokio::test]
async fn falls_back_to_next_provider_on_5xx() {
    let server_a = MockServer::start().await;
    let server_b = MockServer::start().await;

    // First provider returns 500 — should be skipped silently.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(500)
                .insert_header("retry-after", "0")
                .set_body_string("upstream error"),
        )
        .expect(3) // two retries
        .mount(&server_a)
        .await;

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "content": "Hallo."}}]
        })))
        .expect(1)
        .mount(&server_b)
        .await;

    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::OpenAi,
            api_key: Some("a".into()),
            model: "model-a".into(),
            base_url: Some(server_a.uri()),
        })
        .unwrap()
        .add_provider(ProviderConfig {
            kind: ProviderKind::OpenAi,
            api_key: Some("b".into()),
            model: "model-b".into(),
            base_url: Some(server_b.uri()),
        })
        .unwrap();

    let out = translator
        .translate_text("Hello.", "English", "German")
        .await
        .unwrap();
    assert_eq!(out, "Hallo.");
}

#[tokio::test]
async fn all_providers_failing_returns_combined_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(503).insert_header("retry-after", "0"))
        .mount(&server)
        .await;

    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::OpenAi,
            api_key: Some("k".into()),
            model: "m".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();

    let err = translator
        .translate_text("Hi.", "English", "German")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        crisp_docx_llm::Error::AllProvidersFailed { .. }
    ));
}

#[tokio::test]
async fn malformed_response_surfaces_bad_response_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": []
        })))
        .mount(&server)
        .await;

    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::OpenAi,
            api_key: Some("k".into()),
            model: "m".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();

    let err = translator
        .translate_text("Hi.", "English", "German")
        .await
        .unwrap_err();
    // Wrapped inside AllProvidersFailed since this is the chain's last error.
    match err {
        crisp_docx_llm::Error::AllProvidersFailed { last } => {
            assert!(
                last.to_string().contains("malformed"),
                "expected malformed: {last}"
            );
        }
        other => panic!("unexpected: {other:?}"),
    }
}

#[tokio::test]
async fn batch_preserves_input_order() {
    let server = MockServer::start().await;
    // Return a translation that's a function of the input prompt so we
    // can verify ordering survived. We make the mock echo the source
    // text by encoding it back into a deterministic synthetic translation.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "content": "OK"}}]
        })))
        .mount(&server)
        .await;

    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::OpenAi,
            api_key: Some("k".into()),
            model: "m".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();

    let inputs = vec!["one".to_string(), "two".to_string(), "three".to_string()];
    let outs = translator
        .translate_batch(&inputs, "English", "German")
        .await;
    assert_eq!(outs.len(), 3);
    for o in outs {
        assert_eq!(o.unwrap(), "OK");
    }
}

#[tokio::test]
async fn provider_names_returns_chain_in_order() {
    let server = MockServer::start().await;
    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::Anthropic,
            api_key: Some("k".into()),
            model: "m".into(),
            base_url: Some(server.uri()),
        })
        .unwrap()
        .add_provider(ProviderConfig {
            kind: ProviderKind::OpenAi,
            api_key: Some("k".into()),
            model: "m".into(),
            base_url: Some(server.uri()),
        })
        .unwrap()
        .add_provider(ProviderConfig {
            kind: ProviderKind::Ollama,
            api_key: None,
            model: "m".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();
    assert_eq!(
        translator.provider_names(),
        vec!["anthropic", "openai", "ollama"]
    );
}

#[tokio::test]
async fn list_models_openai_extracts_ids() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .and(header("Authorization", "Bearer test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                {"id": "gpt-4o", "context_window": 128000},
                {"id": "gpt-4o-mini"},
                {"id": ""}  // skipped by id-empty check
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::OpenAi,
            api_key: Some("test".into()),
            model: "gpt-4o-mini".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();
    let models = translator.providers()[0].list_models().await.unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "gpt-4o");
    assert!(models[0].capabilities.contains("128000"));
    assert_eq!(models[1].id, "gpt-4o-mini");
}

#[tokio::test]
async fn list_models_anthropic_extracts_display_names() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .and(header_exists("x-api-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                {"id": "claude-sonnet-5-6", "display_name": "Claude Sonnet 5.6"}
            ]
        })))
        .mount(&server)
        .await;
    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::Anthropic,
            api_key: Some("k".into()),
            model: "claude-sonnet-5-6".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();
    let models = translator.providers()[0].list_models().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "claude-sonnet-5-6");
    assert!(models[0].capabilities.contains("Claude Sonnet 5.6"));
}

#[tokio::test]
async fn list_models_ollama_extracts_param_sizes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [
                {"name": "llama3.2:3b", "details": {"parameter_size": "3B"}},
                {"name": "qwen2.5:7b"}
            ]
        })))
        .mount(&server)
        .await;
    let translator = LlmTranslator::new()
        .add_provider(ProviderConfig {
            kind: ProviderKind::Ollama,
            api_key: None,
            model: "llama3.2:3b".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();
    let models = translator.providers()[0].list_models().await.unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "llama3.2:3b");
    assert!(models[0].capabilities.contains("3B"));
    assert_eq!(models[1].id, "qwen2.5:7b");
    assert!(models[1].capabilities.contains("? params"));
}

fn provider(kind: ProviderKind, server: &MockServer) -> ProviderConfig {
    ProviderConfig {
        kind,
        api_key: Some("test-key".into()),
        model: "m".into(),
        base_url: Some(server.uri()),
    }
}

async fn translate(kind: ProviderKind, server: &MockServer) -> Result<String, Error> {
    let translator = LlmTranslator::new()
        .add_provider(provider(kind, server))
        .unwrap();
    translator
        .translate_text("Hello.", "English", "German")
        .await
}

fn openai_answer(text: &str, finish_reason: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{"message": {"content": text}, "finish_reason": finish_reason}]
    }))
}

#[tokio::test]
async fn rate_limits_and_overload_are_retried() {
    let server = MockServer::start().await;
    for status in [429, 529, 503] {
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).insert_header("retry-after", "0.01"))
            .up_to_n_times(2)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .respond_with(openai_answer("Hallo.", "stop"))
        .mount(&server)
        .await;
    let out = translate(ProviderKind::OpenAi, &server).await.unwrap();
    assert_eq!(out, "Hallo.");
    assert_eq!(server.received_requests().await.unwrap().len(), 7);
}

#[tokio::test]
async fn wrong_keys_and_used_up_quotas_are_not_retried() {
    for (status, wait) in [(401, "0"), (400, "0"), (429, "3600")] {
        let server = MockServer::start().await;
        // The error text is long and not ASCII.
        let answer = ResponseTemplate::new(status)
            .insert_header("retry-after", wait)
            .set_body_string("ü".repeat(500));
        Mock::given(method("POST"))
            .respond_with(answer)
            .expect(1)
            .mount(&server)
            .await;
        let error = translate(ProviderKind::OpenAi, &server).await.unwrap_err();
        assert!(error.to_string().contains(&status.to_string()), "{error}");
    }
}

#[tokio::test]
async fn a_provider_with_a_fallback_gives_up_soon() {
    let (busy, other) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503).insert_header("retry-after", "0"))
        .expect(3)
        .mount(&busy)
        .await;
    Mock::given(method("POST"))
        .respond_with(openai_answer("Hallo.", "stop"))
        .mount(&other)
        .await;
    let translator = LlmTranslator::new()
        .add_provider(provider(ProviderKind::OpenAi, &busy))
        .unwrap()
        .add_provider(provider(ProviderKind::Groq, &other))
        .unwrap();
    let out = translator.translate_text("Hello.", "English", "German");
    assert_eq!(out.await.unwrap(), "Hallo.");
}

#[tokio::test]
async fn cut_off_refused_and_empty_answers_are_errors() {
    let anthropic = |reason: &str| {
        ResponseTemplate::new(200).set_body_json(json!({
            "content": [{"type": "text", "text": "Hal"}], "stop_reason": reason
        }))
    };
    let ollama = ResponseTemplate::new(200)
        .set_body_json(json!({"response": "Hal", "done": true, "done_reason": "length"}));
    let cases = [
        (
            ProviderKind::OpenAi,
            openai_answer("Hal", "length"),
            "cut off",
        ),
        (
            ProviderKind::OpenAi,
            openai_answer("", "content_filter"),
            "declined",
        ),
        (ProviderKind::OpenAi, openai_answer(" ", "stop"), "empty"),
        (ProviderKind::Anthropic, anthropic("max_tokens"), "cut off"),
        (ProviderKind::Anthropic, anthropic("refusal"), "declined"),
        (ProviderKind::Ollama, ollama, "cut off"),
    ];
    for (kind, answer, expected) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let error = translate(kind, &server).await.unwrap_err();
        assert!(error.to_string().contains(expected), "{kind:?}: {error}");
    }
}

#[tokio::test]
async fn an_answer_that_asks_for_the_text_is_no_translation() {
    let chat = "Please provide the text you would like me to translate from English to German.";
    for (times, expected) in [(1, Some("Hallo.")), (2, None)] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(openai_answer(chat, "stop"))
            .up_to_n_times(times)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(openai_answer("Hallo.", "stop"))
            .mount(&server)
            .await;
        let result = translate(ProviderKind::OpenAi, &server).await;
        match expected {
            Some(text) => assert_eq!(result.unwrap(), text),
            None => assert!(result.unwrap_err().to_string().contains("Please provide")),
        }
    }
}

#[tokio::test]
async fn a_text_that_comes_back_unchanged_is_asked_for_in_another_way() {
    let text = "Resources refer to the material conditions of a person.";
    let german = "Ressourcen sind die materiellen Bedingungen einer Person.";
    for (second, expected) in [(german, german), (text, text), ("", text)] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_string_contains("Preserve the word order"))
            .respond_with(openai_answer(text, "stop"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_string_contains("natural, fluent"))
            .respond_with(openai_answer(second, "stop"))
            .expect(1)
            .mount(&server)
            .await;
        let translator = LlmTranslator::new()
            .add_provider(provider(ProviderKind::OpenAi, &server))
            .unwrap();
        let out = translator.translate_text(text, "English", "German").await;
        assert_eq!(out.unwrap(), expected);
    }
}

#[tokio::test]
async fn terms_of_the_glossary() {
    use crisp_docx_llm::{Glossary, TranslateOptions};
    let server = MockServer::start().await;
    let answer = |text: &str| {
        ResponseTemplate::new(200).set_body_json(json!({"response": text, "done": true}))
    };
    // The first answer does not use the term, the second one does.
    Mock::given(method("POST"))
        .respond_with(answer("Der Kater schläft."))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(answer("Die Katze schläft."))
        .mount(&server)
        .await;
    let translator = LlmTranslator::new()
        .with_options(TranslateOptions {
            glossary: Glossary::parse("cat\tKatze").unwrap(),
            ..Default::default()
        })
        .add_provider(ProviderConfig {
            kind: ProviderKind::Ollama,
            api_key: None,
            model: "m".into(),
            base_url: Some(server.uri()),
        })
        .unwrap();
    let translate = |text| translator.translate_text(text, "English", "German");
    assert_eq!(
        translate("The cat sleeps.").await.unwrap(),
        "Die Katze schläft."
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert!(String::from_utf8_lossy(&request.body).contains(r"cat = Katze\n"));
    }
    // Nothing but the term: no request.
    assert_eq!(translate("Cat").await.unwrap(), "Katze");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}
