//! Integration tests for Anthropic adapter with tool use using wiremock.

#[cfg(test)]
mod tests {
    use crate::anthropic::AnthropicAdapter;
    use kernel::connector::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn anthropic_tool_use_response() {
        let mock_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [
                    {"type": "text", "text": "I'll read that file for you."},
                    {"type": "tool_use", "id": "toolu_01", "name": "read_file", "input": {"path": "/tmp/test.txt"}}
                ],
                "stop_reason": "tool_use",
                "usage": {"input_tokens": 30, "output_tokens": 20, "cache_read_input_tokens": 9}
            })))
            .mount(&mock_server)
            .await;

        let adapter =
            AnthropicAdapter::new("test-key".to_string()).with_base_url(mock_server.uri());
        let session = adapter.create_session().await.unwrap();

        let tools = vec![ToolDefinition {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: serde_json::json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        }];

        let resp = session
            .send_with_tools(vec![StandardMessage::user("Read /tmp/test.txt")], &tools)
            .await
            .unwrap();

        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "toolu_01");
        assert_eq!(resp.tool_calls[0].name, "read_file");
        assert_eq!(resp.tool_calls[0].arguments["path"], "/tmp/test.txt");
        // Anthropic's `input_tokens` excludes cache reads: the prompt total
        // is the sum, with the read recorded as part of it.
        assert_eq!(resp.tokens_used, 59);
        assert_eq!(resp.usage, LlmUsage::reported(39, 20, 9));
    }

    /// A model that thinks without being asked answers with a thinking block
    /// first; the text after it is the answer.
    #[tokio::test]
    async fn anthropic_text_after_a_thinking_block_is_the_answer() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [
                    {"type": "thinking", "thinking": "weighing it", "signature": "sig"},
                    {"type": "text", "text": "{\"memories\":[]"},
                    {"type": "text", "text": ",\"skill\":null}"}
                ],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 10, "output_tokens": 40}
            })))
            .mount(&mock_server)
            .await;
        let adapter =
            AnthropicAdapter::new("test-key".to_string()).with_base_url(mock_server.uri());
        let session = adapter.create_session().await.unwrap();
        let response = session
            .send(vec![StandardMessage::user("review")])
            .await
            .unwrap();
        assert_eq!(response.content, "{\"memories\":[],\"skill\":null}");
    }

    #[tokio::test]
    async fn anthropic_plain_text_response() {
        let mock_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "Hello! How can I help?"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 10, "output_tokens": 8}
            })))
            .mount(&mock_server)
            .await;

        let adapter =
            AnthropicAdapter::new("test-key".to_string()).with_base_url(mock_server.uri());
        let session = adapter.create_session().await.unwrap();

        let resp = session
            .send(vec![StandardMessage::user("Hi")])
            .await
            .unwrap();
        assert_eq!(resp.content, "Hello! How can I help?");
        assert!(resp.tool_calls.is_empty());
    }

    fn read_file_tool() -> ToolDefinition {
        ToolDefinition {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: serde_json::json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        }
    }

    #[tokio::test]
    async fn cache_breakpoints_and_effort_are_sent_when_resolved_and_cache_usage_is_read() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "ok"}],
                "stop_reason": "end_turn",
                "usage": {
                    "input_tokens": 10,
                    "cache_read_input_tokens": 3000,
                    "cache_creation_input_tokens": 200,
                    "output_tokens": 5
                }
            })))
            .mount(&server)
            .await;
        let adapter = AnthropicAdapter::new("k".into()).with_base_url(server.uri());
        let capabilities = adapter.capabilities();
        assert!(capabilities.prompt_caching);
        assert_eq!(
            capabilities.reasoning_effort,
            ReasoningEffortParameter::Native
        );
        let options = LlmRequestOptions {
            reasoning_effort: Some(ReasoningEffort::Low),
            prompt_cache: true,
            ..Default::default()
        }
        .resolved_for(&capabilities);
        let session = adapter.create_session().await.unwrap();
        let response = session
            .send_with_options(
                vec![
                    StandardMessage::system("stable system prompt"),
                    StandardMessage::user("first"),
                    StandardMessage::assistant("answer"),
                    StandardMessage::user("second"),
                ],
                &[read_file_tool()],
                options,
            )
            .await
            .unwrap();
        let body: serde_json::Value =
            serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
        let ephemeral = serde_json::json!({"type": "ephemeral"});
        assert_eq!(body["tools"][0]["cache_control"], ephemeral);
        assert_eq!(body["system"][0]["cache_control"], ephemeral);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[2]["content"][0]["text"], "second");
        assert_eq!(messages[2]["content"][0]["cache_control"], ephemeral);
        assert_eq!(
            messages[0]["content"], "first",
            "only the final turn is marked"
        );
        assert_eq!(body["output_config"]["effort"], "low");

        assert_eq!(response.usage.input_tokens, 3210);
        assert_eq!(response.usage.cached_tokens, 3000);
        assert_eq!(response.usage.cache_write_tokens, 200);
        assert_eq!(response.usage.output_tokens, 5);
    }

    #[tokio::test]
    async fn nothing_is_marked_or_set_when_the_options_do_not_ask() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "ok"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 10, "output_tokens": 5}
            })))
            .mount(&server)
            .await;
        let adapter = AnthropicAdapter::new("k".into()).with_base_url(server.uri());
        // An operator who says the model takes no effort setting: the
        // connector drops the effort before the adapter sees it.
        let mut capabilities = adapter.capabilities();
        capabilities.reasoning_effort = ReasoningEffortParameter::None;
        capabilities.prompt_caching = false;
        let options = LlmRequestOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            prompt_cache: true,
            ..Default::default()
        }
        .resolved_for(&capabilities);
        assert_eq!(options.reasoning_effort, None);
        assert!(!options.prompt_cache);
        let session = adapter.create_session().await.unwrap();
        session
            .send_with_options(
                vec![StandardMessage::system("s"), StandardMessage::user("u")],
                &[read_file_tool()],
                options,
            )
            .await
            .unwrap();
        let text =
            String::from_utf8(server.received_requests().await.unwrap()[0].body.clone()).unwrap();
        assert!(!text.contains("cache_control"), "{text}");
        assert!(!text.contains("output_config"), "{text}");
    }

    /// A cached request without tools or a system prompt (the orchestrator's
    /// triage, a flock lead's planning turn) carries neither field: the API
    /// answers `tools: null` with a 400 ("Input should be a valid array").
    #[tokio::test]
    async fn a_cached_request_without_tools_or_system_sends_neither_field() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "ok"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 10, "output_tokens": 5}
            })))
            .mount(&server)
            .await;
        let adapter = AnthropicAdapter::new("k".into()).with_base_url(server.uri());
        let options = LlmRequestOptions {
            prompt_cache: true,
            ..Default::default()
        }
        .resolved_for(&adapter.capabilities());
        assert!(options.prompt_cache);
        let session = adapter.create_session().await.unwrap();
        session
            .send_with_options(vec![StandardMessage::user("triage this")], &[], options)
            .await
            .unwrap();
        let body: serde_json::Value =
            serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
        assert!(body.get("tools").is_none(), "{body}");
        assert!(body.get("system").is_none(), "{body}");
        // No thinking block is replayed: no thinking setting and no beta.
        assert!(body.get("thinking").is_none(), "{body}");
        let request = &server.received_requests().await.unwrap()[0];
        assert!(request.headers.get("anthropic-beta").is_none());
        assert_eq!(
            body["messages"][0]["content"][0]["cache_control"],
            serde_json::json!({"type": "ephemeral"})
        );
    }

    /// A system message added after the conversation began (a turn's
    /// memory block) stays in place on the user's side, so the system prompt
    /// of every later request is the one the conversation started with.
    #[tokio::test]
    async fn a_later_system_message_stays_in_place_and_the_system_prompt_stays() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "ok"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 10, "output_tokens": 5}
            })))
            .mount(&server)
            .await;
        let adapter = AnthropicAdapter::new("k".into()).with_base_url(server.uri());
        let session = adapter.create_session().await.unwrap();
        session
            .send_with_options(
                vec![
                    StandardMessage::system("stable system prompt"),
                    StandardMessage::user("first"),
                    StandardMessage::assistant("answer"),
                    StandardMessage::system("Relevant memories: the tests use pytest"),
                    StandardMessage::user("second"),
                ],
                &[],
                LlmRequestOptions::default(),
            )
            .await
            .unwrap();
        let body: serde_json::Value =
            serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
        assert_eq!(
            body["system"],
            serde_json::json!([{"type": "text", "text": "stable system prompt"}])
        );
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 4, "{body}");
        assert_eq!(messages[2]["role"], "user");
        let note = messages[2]["content"][0]["text"].as_str().unwrap();
        assert!(note.contains("the tests use pytest"), "{note}");
        assert_eq!(messages[3]["content"], "second");
    }

    fn sse(events: &[serde_json::Value]) -> String {
        events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect()
    }

    fn text_stream() -> String {
        use serde_json::json;
        sse(&[
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 3, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "done"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 2}}),
            json!({"type": "message_stop"}),
        ])
    }

    /// One request through an adapter asked for `thinking`; the body it sent.
    async fn sent_body(
        model: &str,
        thinking: Option<ThinkingMode>,
        options: LlmRequestOptions,
        streaming: bool,
    ) -> serde_json::Value {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .and(wiremock::matchers::body_partial_json(
                serde_json::json!({"stream": true}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string(text_stream()))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "done"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 3, "output_tokens": 2}
            })))
            .with_priority(6)
            .mount(&server)
            .await;
        let adapter = AnthropicAdapter::new("k".into())
            .with_base_url(server.uri())
            .with_model(model.into())
            .with_thinking(thinking);
        let options = options.resolved_for(&adapter.capabilities());
        let session = adapter.create_session().await.unwrap();
        let messages = vec![StandardMessage::user("go")];
        let response = if streaming {
            session
                .send_streaming_with_options(messages, &[], options)
                .await
        } else {
            session.send_with_options(messages, &[], options).await
        }
        .unwrap();
        assert_eq!(response.content, "done");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].headers.get("anthropic-beta").is_none());
        serde_json::from_slice(&requests[0].body).unwrap()
    }

    fn allowance(tokens: u32) -> LlmRequestOptions {
        LlmRequestOptions {
            max_output_tokens: Some(tokens),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn anthropic_request_without_settings_keeps_4096_and_no_thinking() {
        let body = sent_body("claude-haiku-5-5", None, LlmRequestOptions::default(), true).await;
        assert_eq!(body["max_tokens"], 4096, "{body}");
        assert!(body.get("thinking").is_none(), "{body}");
        assert!(body.get("output_config").is_none(), "{body}");
    }

    #[tokio::test]
    async fn anthropic_sends_the_allowance_adaptive_thinking_and_effort() {
        let adaptive = Some(ThinkingMode::Adaptive);
        let options = LlmRequestOptions {
            reasoning_effort: Some(ReasoningEffort::Medium),
            ..allowance(32_000)
        };
        let body = sent_body("claude-haiku-5-5", adaptive, options, true).await;
        assert_eq!(body["max_tokens"], 32_000, "{body}");
        assert_eq!(body["stream"], true, "{body}");
        // Adaptive only: a token budget is rejected by current models. The
        // summarized thinking is asked for, to be shown as reasoning.
        assert_eq!(
            body["thinking"],
            serde_json::json!({"type": "adaptive", "display": "summarized"}),
            "{body}"
        );
        // Effort sits inside `output_config`, not at the top level.
        assert_eq!(
            body["output_config"],
            serde_json::json!({"effort": "medium"}),
            "{body}"
        );
        assert!(body.get("effort").is_none(), "{body}");
        // The default allowance for a known model, with no thinking setting.
        let body = sent_body("claude-haiku-5-5", None, allowance(16_000), true).await;
        assert_eq!(body["max_tokens"], 16_000, "{body}");
        assert!(body.get("thinking").is_none(), "{body}");
    }

    #[tokio::test]
    async fn anthropic_caps_the_allowance_at_the_documented_model_maximum() {
        let adaptive = Some(ThinkingMode::Adaptive);
        let options = LlmRequestOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            ..allowance(500_000)
        };
        for (model, max, takes_adaptive) in [
            ("claude-haiku-5-5", 128_000, true),
            ("claude-opus-5-5", 128_000, true),
            ("claude-sonnet-5-5", 128_000, true),
            ("anthropic.claude-opus-4-8", 128_000, true),
            // These think only with a token budget, which is never sent.
            ("claude-haiku-4-5-20251001", 64_000, false),
            ("claude-3-5-sonnet-20241022", 4_096, false),
        ] {
            let body = sent_body(model, adaptive, options, true).await;
            assert_eq!(body["max_tokens"], max, "{model}: {body}");
            assert_eq!(
                body.get("thinking").is_some(),
                takes_adaptive,
                "{model}: {body}"
            );
            assert_eq!(body["output_config"]["effort"], "high", "{model}: {body}");
            assert!(
                body["thinking"].get("budget_tokens").is_none(),
                "{model}: {body}"
            );
            let adapter = AnthropicAdapter::new("k".into());
            let info = adapter.model_info(model).await;
            assert_eq!(info.capabilities.max_output_tokens, Some(max), "{model}");
        }
        // An id the table does not know is sent what was asked for, and
        // reports no maximum.
        let body = sent_body("gateway-model", adaptive, options, true).await;
        assert_eq!(body["max_tokens"], 500_000, "{body}");
        let adapter = AnthropicAdapter::new("k".into());
        let info = adapter.model_info("gateway-model").await;
        assert_eq!(info.capabilities.max_output_tokens, None);
    }

    #[tokio::test]
    async fn anthropic_streams_a_unary_request_with_a_large_allowance() {
        let body = sent_body("claude-haiku-5-5", None, allowance(32_000), false).await;
        assert_eq!(body["stream"], true, "{body}");
        assert_eq!(body["max_tokens"], 32_000, "{body}");
        let body = sent_body("claude-haiku-5-5", None, allowance(16_000), false).await;
        assert!(body.get("stream").is_none(), "{body}");
        assert_eq!(body["max_tokens"], 16_000, "{body}");
    }

    #[tokio::test]
    async fn anthropic_turns_thinking_off_only_where_the_model_allows_it() {
        let off = Some(ThinkingMode::Off);
        let none = LlmRequestOptions::default();
        let body = sent_body("claude-haiku-5-5", off, none, true).await;
        assert_eq!(
            body["thinking"],
            serde_json::json!({"type": "disabled"}),
            "{body}"
        );
        for model in ["claude-opus-5-5", "claude-sonnet-5-5", "claude-fable-5-2"] {
            let body = sent_body(model, off, none, true).await;
            assert!(body.get("thinking").is_none(), "{model}: {body}");
        }
    }

    /// One streamed reply to a request with one tool. A reply that carries
    /// tool calls is then sent back with a result for each, as the executor
    /// does, and that request must be accepted too.
    async fn streamed(events: &[serde_json::Value]) -> Result<LlmResponse, kernel::ConnectorError> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(events)))
            .mount(&server)
            .await;
        let tools = vec![ToolDefinition {
            name: "write_file".into(),
            description: "Write a file".into(),
            parameters: serde_json::json!({"type": "object"}),
        }];
        let session = AnthropicAdapter::new("k".into())
            .with_base_url(server.uri())
            .with_model("claude-haiku-5-5".into())
            .create_session()
            .await
            .unwrap();
        let user = StandardMessage::user("go");
        let response = session
            .send_streaming_with_options(vec![user.clone()], &tools, allowance(64))
            .await?;
        if !response.tool_calls.is_empty() {
            server.reset().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(200).set_body_string(text_stream()))
                .expect(1)
                .mount(&server)
                .await;
            let mut assistant = StandardMessage::assistant(&response.content);
            assistant.tool_calls = Some(response.tool_calls.clone());
            assistant.provider_metadata = response.provider_metadata.clone();
            let mut history = vec![user, assistant];
            history.extend(
                response
                    .tool_calls
                    .iter()
                    .map(|call| StandardMessage::tool_result(&call.id, "not executed")),
            );
            session
                .send_streaming_with_options(history, &tools, allowance(64))
                .await
                .expect("the reply and its tool results are replayable");
        }
        Ok(response)
    }

    /// The output limit can stop a reply in the middle of a tool call. That
    /// is a normal stop, not a broken stream: the text is kept and the call
    /// comes back flagged, so it is answered instead of executed.
    #[tokio::test]
    async fn anthropic_stream_cut_off_inside_a_tool_call_is_a_max_tokens_reply() {
        use serde_json::json;
        let start = [
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 9, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Writing it."}}),
            json!({"type": "content_block_stop", "index": 1}),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "toolu_cut", "name": "write_file", "input": {}}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":\"a.py\",\"content\":\"import os"}}),
        ];
        let end = [
            json!({"type": "message_delta", "delta": {"stop_reason": "max_tokens"}, "usage": {"output_tokens": 64}}),
            json!({"type": "message_stop"}),
        ];
        // The cut-off block is left open, or closed with incomplete JSON.
        for closed in [false, true] {
            let mut events = start.to_vec();
            if closed {
                events.push(json!({"type": "content_block_stop", "index": 2}));
            }
            events.extend(end.clone());
            let response = streamed(&events).await.unwrap();
            assert_eq!(response.finish_reason.as_deref(), Some("max_tokens"));
            assert_eq!(response.content, "Writing it.");
            assert_eq!(response.usage.output_tokens, 64);
            assert_eq!(response.tool_calls.len(), 1, "closed={closed}");
            let call = &response.tool_calls[0];
            assert_eq!(
                (call.id.as_str(), call.name.as_str()),
                ("toolu_cut", "write_file")
            );
            assert_eq!(call.arguments, json!({}));
            assert!(
                call.malformed.is_some(),
                "closed={closed}: the call must not run"
            );
            // The reply can be sent back as it is.
            let blocks = response.provider_metadata.unwrap().payload()["blocks"].clone();
            assert_eq!(blocks[2]["input"], json!({}));
        }
        // Any other stop with an open block is still a broken stream.
        let mut events = start.to_vec();
        events.extend([
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}),
            json!({"type": "message_stop"}),
        ]);
        assert!(streamed(&events).await.is_err());
    }

    /// Thinking can use the whole limit: the reply then has no text and no
    /// call, and still ends normally with `max_tokens`.
    #[tokio::test]
    async fn anthropic_stream_cut_off_while_thinking_is_an_empty_max_tokens_reply() {
        use serde_json::json;
        let response = streamed(&[
            json!({"type": "message_start", "message": {}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "still weighing"}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "max_tokens"}}),
            json!({"type": "message_stop"}),
        ])
        .await
        .unwrap();
        assert_eq!(response.finish_reason.as_deref(), Some("max_tokens"));
        assert!(response.content.is_empty() && response.tool_calls.is_empty());
    }

    #[tokio::test]
    async fn anthropic_unary_reply_cut_off_in_a_tool_call_flags_only_that_call() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [
                    {"type": "tool_use", "id": "toolu_1", "name": "read_file", "input": {"path": "a"}},
                    {"type": "tool_use", "id": "toolu_2", "name": "write_file", "input": {"path": "b"}}
                ],
                "stop_reason": "max_tokens",
                "usage": {"input_tokens": 3, "output_tokens": 64}
            })))
            .mount(&server)
            .await;
        let response = AnthropicAdapter::new("k".into())
            .with_base_url(server.uri())
            .create_session()
            .await
            .unwrap()
            .send(vec![StandardMessage::user("go")])
            .await
            .unwrap();
        assert_eq!(response.finish_reason.as_deref(), Some("max_tokens"));
        assert!(response.tool_calls[0].malformed.is_none());
        assert!(response.tool_calls[1].malformed.is_some());
    }

    /// Adaptive thinking from the first request: the signed thinking block
    /// the model returns with a tool call goes back unchanged with the tool
    /// result, and with thinking off it is left out.
    #[tokio::test]
    async fn anthropic_replays_thinking_blocks_unchanged_between_tool_turns() {
        use serde_json::json;
        use wiremock::matchers::{body_partial_json, header};
        let first = sse(&[
            json!({"type": "message_start", "message": {}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig-1"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "redacted_thinking", "data": "opaque"}}),
            json!({"type": "content_block_stop", "index": 1}),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "read", "input": {}}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":\"a\"}"}}),
            json!({"type": "content_block_stop", "index": 2}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}),
            json!({"type": "message_stop"}),
        ]);
        let tools = vec![ToolDefinition {
            name: "read".into(),
            description: "Read a file".into(),
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        }];
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(
                json!({"thinking": {"type": "adaptive"}, "max_tokens": 32_000}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string(first))
            .expect(1)
            .mount(&server)
            .await;
        let adapter = |thinking| {
            AnthropicAdapter::new("k".into())
                .with_base_url(server.uri())
                .with_model("claude-haiku-5-5".into())
                .with_thinking(Some(thinking))
        };
        let session = adapter(ThinkingMode::Adaptive)
            .create_session()
            .await
            .unwrap();
        let user = StandardMessage::user("read a");
        let response = session
            .send_streaming_with_options(vec![user.clone()], &tools, allowance(32_000))
            .await
            .unwrap();
        let request = &server.received_requests().await.unwrap()[0];
        let sent: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(
            sent["thinking"],
            json!({"type": "adaptive", "display": "summarized"}),
            "{sent}"
        );
        assert!(request.headers.get("anthropic-beta").is_none());
        let blocks = response.provider_metadata.as_ref().unwrap().payload()["blocks"].clone();
        assert_eq!(
            blocks,
            json!([
                {"type": "thinking", "thinking": "", "signature": "sig-1"},
                {"type": "redacted_thinking", "data": "opaque"},
                {"type": "tool_use", "id": "toolu_1", "name": "read", "input": {"path": "a"}}
            ])
        );
        let mut assistant = StandardMessage::assistant("");
        assistant.tool_calls = Some(response.tool_calls);
        assistant.provider_metadata = response.provider_metadata;
        let history = vec![
            user,
            assistant,
            StandardMessage::tool_result("toolu_1", "contents"),
        ];

        server.reset().await;
        Mock::given(method("POST"))
            .and(header("anthropic-beta", "thinking-binding-controls-2026-08-01"))
            .and(body_partial_json(json!({
                "thinking": {"type": "adaptive", "block_binding": {"prefix_mismatch_behavior": "drop_block"}},
                "messages": [
                    {"role": "user", "content": "read a"},
                    {"role": "assistant", "content": blocks},
                    {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "contents"}]}
                ]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_string(text_stream()))
            .expect(1)
            .mount(&server)
            .await;
        session
            .send_streaming_with_options(history.clone(), &tools, allowance(32_000))
            .await
            .unwrap();
        let sent: serde_json::Value =
            serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
        assert_eq!(sent["messages"][1]["content"], blocks, "{sent}");

        server.reset().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(text_stream()))
            .expect(1)
            .mount(&server)
            .await;
        adapter(ThinkingMode::Off)
            .create_session()
            .await
            .unwrap()
            .send_streaming_with_options(history, &tools, allowance(32_000))
            .await
            .unwrap();
        let request = &server.received_requests().await.unwrap()[0];
        let sent: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(sent["thinking"], json!({"type": "disabled"}), "{sent}");
        assert_eq!(sent["messages"][1]["content"], json!([blocks[2]]), "{sent}");
        assert!(request.headers.get("anthropic-beta").is_none());
    }
}
