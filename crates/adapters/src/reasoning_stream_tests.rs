//! Reasoning text each protocol streams arrives as reasoning deltas, apart
//! from the answer; no live providers.

use crate::streaming_conformance_tests::collect_events;
use kernel::connector::*;
use serde_json::{json, Value};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|value| format!("data: {value}\n\n"))
        .collect()
}

async fn events_of(adapter: &dyn LlmProviderAdapter) -> Vec<ProviderStreamEvent> {
    collect_events(adapter, &[]).await.unwrap().1
}

async fn server_with(body: String) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    server
}

fn split(events: Vec<ProviderStreamEvent>) -> (String, String) {
    let (mut reasoning, mut text) = (String::new(), String::new());
    for event in events {
        match event {
            ProviderStreamEvent::ReasoningDelta(part) => reasoning.push_str(&part),
            ProviderStreamEvent::TextDelta(part) => text.push_str(&part),
        }
    }
    (reasoning, text)
}

#[tokio::test]
async fn anthropic_thinking_deltas_are_reasoning() {
    let body = sse(&[
        json!({"type": "message_start", "message": {}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "Let me "}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "think."}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Answer"}}),
        json!({"type": "content_block_stop", "index": 1}),
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 3}}),
        json!({"type": "message_stop"}),
    ]);
    let server = server_with(body).await;
    let adapter = crate::anthropic::AnthropicAdapter::new("key".into())
        .with_base_url(server.uri())
        .with_model("fixture".into())
        .with_thinking(Some(ThinkingMode::Adaptive));
    assert_eq!(
        split(events_of(&adapter).await),
        ("Let me think.".into(), "Answer".into())
    );
    // Summarized thinking is asked for, unless turned off.
    let sent = |index: usize| {
        let server = &server;
        async move {
            let requests = server.received_requests().await.unwrap();
            serde_json::from_slice::<Value>(&requests[index].body).unwrap()
        }
    };
    assert_eq!(sent(0).await["thinking"]["display"], "summarized");
    let quiet = adapter.with_thinking_shown(false);
    let _ = events_of(&quiet).await;
    assert_eq!(sent(1).await["thinking"]["display"], "omitted");
}

#[tokio::test]
async fn gemini_thought_parts_are_reasoning_and_thoughts_are_asked_for() {
    let body = sse(&[
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "Considering.", "thought": true}]}}]}),
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "Answer"}]}, "finishReason": "STOP"}], "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}}),
    ]);
    let server = server_with(body).await;
    let adapter = crate::gemini::GeminiAdapter::new("key".into())
        .with_base_url(server.uri())
        .with_model("gemini-3-flash".into());
    assert_eq!(
        split(events_of(&adapter).await),
        ("Considering.".into(), "Answer".into())
    );
    let request: Value =
        serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
    assert_eq!(
        request["generationConfig"]["thinkingConfig"]["includeThoughts"],
        true
    );
}

#[tokio::test]
async fn chat_completions_reasoning_content_and_reasoning_are_reasoning() {
    let body = [
        sse(&[
            json!({"choices": [{"index": 0, "delta": {"role": "assistant", "reasoning_content": "Step one. "}}]}),
            json!({"choices": [{"index": 0, "delta": {"reasoning": "Step two."}}]}),
            json!({"choices": [{"index": 0, "delta": {"content": "Answer"}, "finish_reason": "stop"}]}),
        ]),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let server = server_with(body).await;
    let adapter = crate::openai_compatible::OpenAiCompatibleAdapter::new(
        format!("{}/v1", server.uri()),
        "fixture",
    );
    assert_eq!(
        split(events_of(&adapter).await),
        ("Step one. Step two.".into(), "Answer".into())
    );
}

#[tokio::test]
async fn responses_reasoning_summaries_are_reasoning() {
    let done = json!({"type": "response.completed", "response": {
        "status": "completed",
        "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Answer"}]}],
        "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
    }});
    let body = sse(&[
        json!({"type": "response.reasoning_summary_text.delta", "delta": "Summary."}),
        json!({"type": "response.output_text.delta", "delta": "Answer"}),
        done,
    ]);
    let server = server_with(body).await;
    let adapter = crate::openai_responses::OpenAiResponsesAdapter::new(
        format!("{}/v1", server.uri()),
        "key",
        "fixture",
    );
    assert_eq!(
        split(events_of(&adapter).await),
        ("Summary.".into(), "Answer".into())
    );
}

#[tokio::test]
async fn reasoning_does_not_count_as_visible_output() {
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
    let sink = ProviderEventSink::new(sender);
    sink.emit(ProviderStreamEvent::ReasoningDelta("thinking".into()))
        .await;
    assert!(!sink.has_emitted(), "a retry after reasoning alone is safe");
    sink.emit(ProviderStreamEvent::TextDelta("answer".into()))
        .await;
    assert!(sink.has_emitted());
    assert_eq!(
        receiver.recv().await,
        Some(ProviderStreamEvent::ReasoningDelta("thinking".into()))
    );
}
