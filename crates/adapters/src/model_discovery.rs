//! Model discovery for every provider with a model-listing endpoint.
//!
//! `GET {base}/models` is the one listing every OpenAI-compatible server
//! implements, but each reports a model's limits under its own field names.
//! This module reads the documented spellings and turns them into
//! [`ModelInfo`] values; anything a server does not report keeps the
//! adapter's own default. Gemini and Anthropic page their listings.

use std::time::Duration;

use kernel::connector::{ModelInfo, ModelSource, ProviderCapabilities, ReasoningEffortParameter};
use kernel::ConnectorError;
use serde_json::Value;

/// Upper bound on models read from one listing.
const MAX_MODELS: usize = 2_048;
/// Upper bound on a model identifier.
const MAX_MODEL_ID_BYTES: usize = 1_024;
/// Upper bound on one listing response body.
const MAX_LISTING_BYTES: usize = 8 * 1024 * 1024;
/// Upper bound on pages followed in a paged listing.
const MAX_LISTING_PAGES: usize = 16;
const LISTING_TIMEOUT: Duration = Duration::from_secs(5);

fn listing_error(detail: &str) -> ConnectorError {
    ConnectorError::ProtocolError(format!("model listing {detail}"))
}

/// A client that never follows redirects, so a key sent in a header
/// (`x-api-key`, `x-goog-api-key`) cannot reach another origin. A redirect
/// is reported as the HTTP error it is.
fn listing_client() -> Result<reqwest::Client, ConnectorError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(LISTING_TIMEOUT)
        .build()
        .map_err(|_| ConnectorError::ConnectionFailed("model listing client unavailable".into()))
}

/// Send one listing request. HTTP failures carry the shared bounded (8 KiB),
/// redacted diagnostic; an oversized or non-JSON body fails with fixed text
/// and is never echoed.
async fn fetch_listing(
    provider: &str,
    request: reqwest::RequestBuilder,
) -> Result<Value, ConnectorError> {
    let mut response = request
        .send()
        .await
        .map_err(|error| crate::transport_error(provider, error))?;
    if !response.status().is_success() {
        return Err(crate::provider_http_error(provider, response).await);
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_LISTING_BYTES as u64)
    {
        return Err(listing_error("exceeds the 8 MiB limit"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| crate::transport_error(provider, error))?
    {
        if bytes.len() + chunk.len() > MAX_LISTING_BYTES {
            return Err(listing_error("exceeds the 8 MiB limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| listing_error("is not valid JSON"))
}

/// `GET {base}/models`, the OpenAI listing, with an optional bearer key.
pub(crate) async fn list_openai_compatible(
    provider: &str,
    base_url: &str,
    api_key: &str,
    defaults: &ProviderCapabilities,
) -> Result<Vec<ModelInfo>, ConnectorError> {
    let mut request = listing_client()?.get(format!("{}/models", base_url.trim_end_matches('/')));
    if !api_key.is_empty() {
        request = request.bearer_auth(api_key);
    }
    let listing = fetch_listing(provider, request).await?;
    Ok(into_infos(parse_openai_models(&listing)?, defaults))
}

/// Gemini's `GET {base}/v1beta/models`, paged by `nextPageToken`. Only
/// models that serve `generateContent` (what the adapter calls) are kept;
/// `models/` is stripped from each resource name.
pub(crate) async fn list_gemini(
    provider: &str,
    base_url: &str,
    api_key: &str,
    defaults: &ProviderCapabilities,
) -> Result<Vec<ModelInfo>, ConnectorError> {
    let client = listing_client()?;
    let url = format!("{}/v1beta/models", base_url.trim_end_matches('/'));
    let models = paged(
        provider,
        |cursor| {
            let request = client
                .get(&url)
                .header("x-goog-api-key", api_key)
                .query(&[("pageSize", "1000")]);
            match cursor {
                Some(token) => request.query(&[("pageToken", token)]),
                None => request,
            }
        },
        |page| {
            let entries = page
                .get("models")
                .and_then(Value::as_array)
                .ok_or_else(|| listing_error("has no models array"))?;
            let generates = |entry: &&Value| {
                entry
                    .get("supportedGenerationMethods")
                    .is_none_or(|methods| {
                        string_list_contains(methods, &["generateContent"]) == Some(true)
                    })
            };
            Ok(entries
                .iter()
                .filter(generates)
                .filter_map(openai_entry)
                .map(|mut model| {
                    if let Some(id) = model.id.strip_prefix("models/") {
                        model.id = id.to_string();
                    }
                    model
                })
                .collect())
        },
        |page| match page.get("nextPageToken") {
            None => Ok(None),
            Some(Value::String(token)) => Ok((!token.is_empty()).then(|| token.clone())),
            Some(_) => Err(listing_error("has an invalid page token")),
        },
    )
    .await?;
    Ok(into_infos(models, defaults))
}

/// Anthropic's Models API, `GET {base}/models`, paged by `has_more` and
/// `last_id` (<https://docs.anthropic.com/en/api/models-list>).
pub(crate) async fn list_anthropic(
    provider: &str,
    base_url: &str,
    api_key: &str,
    defaults: &ProviderCapabilities,
) -> Result<Vec<ModelInfo>, ConnectorError> {
    let client = listing_client()?;
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let models = paged(
        provider,
        |cursor| {
            let request = client
                .get(&url)
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
                .query(&[("limit", "1000")]);
            match cursor {
                Some(after) => request.query(&[("after_id", after)]),
                None => request,
            }
        },
        |page| {
            page.get("data")
                .and_then(Value::as_array)
                .ok_or_else(|| listing_error("has no data array"))?;
            parse_openai_models(page)
        },
        |page| match page.get("has_more") {
            Some(Value::Bool(true)) => page
                .get("last_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(|id| Some(id.to_string()))
                .ok_or_else(|| listing_error("has more pages but no last_id")),
            _ => Ok(None),
        },
    )
    .await?;
    Ok(into_infos(models, defaults))
}

/// Follow a paged listing: at most [`MAX_LISTING_PAGES`] pages and
/// [`MAX_MODELS`] models; a repeated cursor is an error, not a loop.
async fn paged(
    provider: &str,
    request: impl Fn(Option<&str>) -> reqwest::RequestBuilder,
    entries: impl Fn(&Value) -> Result<Vec<DiscoveredModel>, ConnectorError>,
    next: impl Fn(&Value) -> Result<Option<String>, ConnectorError>,
) -> Result<Vec<DiscoveredModel>, ConnectorError> {
    let mut models = Vec::new();
    let mut cursors = Vec::new();
    for _ in 0..MAX_LISTING_PAGES {
        let page = fetch_listing(provider, request(cursors.last().map(String::as_str))).await?;
        models.extend(entries(&page)?);
        if models.len() >= MAX_MODELS {
            models.truncate(MAX_MODELS);
            return Ok(models);
        }
        match next(&page)? {
            None => return Ok(models),
            Some(cursor) if cursors.contains(&cursor) => {
                return Err(listing_error("repeated a page cursor"))
            }
            Some(cursor) => cursors.push(cursor),
        }
    }
    Err(listing_error("has more than 16 pages"))
}

fn into_infos(models: Vec<DiscoveredModel>, defaults: &ProviderCapabilities) -> Vec<ModelInfo> {
    models
        .into_iter()
        .map(|model| model.into_model_info(defaults))
        .collect()
}

/// What one listing entry says about a model. `None` means "not reported".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DiscoveredModel {
    pub(crate) id: String,
    pub(crate) context_window: Option<u32>,
    pub(crate) max_output_tokens: Option<u32>,
    pub(crate) tool_calls: Option<bool>,
    pub(crate) json_schema_output: Option<bool>,
    pub(crate) vision: Option<bool>,
    pub(crate) reasoning_content: Option<bool>,
    pub(crate) prompt_caching: Option<bool>,
    pub(crate) reasoning_effort: Option<ReasoningEffortParameter>,
}

impl DiscoveredModel {
    /// Lay the discovered values over an adapter's default capabilities.
    pub(crate) fn into_model_info(self, defaults: &ProviderCapabilities) -> ModelInfo {
        let mut capabilities = defaults.clone();
        if let Some(context_window) = self.context_window {
            capabilities.context_window = Some(context_window);
        }
        if let Some(max_output_tokens) = self.max_output_tokens {
            capabilities.max_output_tokens = Some(max_output_tokens);
        }
        if let Some(tool_calls) = self.tool_calls {
            capabilities.tool_calls = tool_calls;
            if !tool_calls {
                capabilities.parallel_tool_calls = false;
                capabilities.forced_tool_choice = false;
            }
        }
        if let Some(json_schema_output) = self.json_schema_output {
            capabilities.json_schema_output = json_schema_output;
        }
        if let Some(vision) = self.vision {
            capabilities.vision = vision;
        }
        if let Some(reasoning_content) = self.reasoning_content {
            capabilities.reasoning_content = reasoning_content;
        }
        if let Some(prompt_caching) = self.prompt_caching {
            capabilities.prompt_caching = prompt_caching;
        }
        if let Some(reasoning_effort) = self.reasoning_effort {
            capabilities.reasoning_effort = reasoning_effort;
        }
        ModelInfo::new(self.id, capabilities, ModelSource::Discovered)
    }
}

fn positive_u32(value: &Value) -> Option<u32> {
    let number = match value {
        Value::Number(number) => number.as_u64()?,
        // Some gateways serialize limits as decimal strings.
        Value::String(text) => text.trim().parse::<u64>().ok()?,
        _ => return None,
    };
    (number > 0).then(|| u32::try_from(number).unwrap_or(u32::MAX))
}

fn first_positive(entry: &Value, pointers: &[&str]) -> Option<u32> {
    pointers
        .iter()
        .find_map(|pointer| entry.pointer(pointer).and_then(positive_u32))
}

fn string_list_contains(value: &Value, wanted: &[&str]) -> Option<bool> {
    let list = value.as_array()?;
    Some(list.iter().filter_map(Value::as_str).any(|item| {
        wanted
            .iter()
            .any(|candidate| item.eq_ignore_ascii_case(candidate))
    }))
}

/// Read one entry of an OpenAI-compatible model listing.
fn openai_entry(entry: &Value) -> Option<DiscoveredModel> {
    let id = entry
        .get("id")
        .or_else(|| entry.get("name"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= MAX_MODEL_ID_BYTES)?;
    // In order: OpenRouter (`context_length`, `top_provider.context_length`),
    // Groq and others (`context_window`), vLLM and Glyd (`max_model_len`),
    // llama.cpp (`meta.n_ctx_train`, the training window), assorted
    // gateways, and Anthropic (`max_input_tokens`).
    let context_window = first_positive(
        entry,
        &[
            "/context_length",
            "/context_window",
            "/max_model_len",
            "/max_context_length",
            "/n_ctx",
            "/top_provider/context_length",
            "/meta/n_ctx",
            "/meta/n_ctx_train",
            "/limits/context_tokens",
            "/inputTokenLimit",
            "/max_input_tokens",
        ],
    );
    let max_output_tokens = first_positive(
        entry,
        &[
            "/max_output_tokens",
            "/max_completion_tokens",
            "/top_provider/max_completion_tokens",
            "/limits/max_output_tokens",
            "/outputTokenLimit",
        ],
    );
    // OpenRouter lists the request parameters a model accepts; Ollama-style
    // gateways list `capabilities`.
    let parameters = &entry["supported_parameters"];
    let capabilities = &entry["capabilities"];
    // Mistral lists `capabilities` as an object of flags.
    let flag = |name: &str| capabilities.get(name).and_then(Value::as_bool);
    let tool_calls = string_list_contains(parameters, &["tools"])
        .or_else(|| string_list_contains(capabilities, &["tools", "tool_calls"]))
        .or_else(|| flag("function_calling"));
    let json_schema_output = string_list_contains(parameters, &["structured_outputs"])
        .or_else(|| string_list_contains(&entry["reply_forms"], &["json_schema"]));
    let reasoning_content = string_list_contains(parameters, &["reasoning", "include_reasoning"])
        .or_else(|| string_list_contains(capabilities, &["thinking", "reasoning"]));
    let vision = string_list_contains(&entry["architecture"]["input_modalities"], &["image"])
        .or_else(|| string_list_contains(&entry["input_modalities"], &["image"]))
        .or_else(|| string_list_contains(capabilities, &["vision"]))
        .or_else(|| flag("vision"));
    // A listing that prices cache writes says the model caches only what
    // the request marks (explicit breakpoints); automatic caches price only
    // the reads.
    let prompt_caching = entry["pricing"]
        .get("input_cache_write")
        .map(price_is_positive);
    // `reasoning` is the unified `reasoning: {effort}` object; a bare
    // `reasoning_effort` is the OpenAI chat-completions field.
    let reasoning_effort = if string_list_contains(parameters, &["reasoning"]) == Some(true) {
        Some(ReasoningEffortParameter::Reasoning)
    } else if string_list_contains(parameters, &["reasoning_effort"]) == Some(true) {
        Some(ReasoningEffortParameter::ReasoningEffort)
    } else {
        None
    };
    Some(DiscoveredModel {
        id: id.to_string(),
        context_window,
        max_output_tokens,
        tool_calls,
        json_schema_output,
        vision,
        reasoning_content,
        prompt_caching,
        reasoning_effort,
    })
}

/// A listed price (number or decimal string) above zero.
fn price_is_positive(value: &Value) -> bool {
    match value {
        Value::Number(number) => number.as_f64().is_some_and(|price| price > 0.0),
        Value::String(text) => text.trim().parse::<f64>().is_ok_and(|price| price > 0.0),
        _ => false,
    }
}

/// Parse the body of `GET {base}/models`.
///
/// Accepts the OpenAI envelope (`{"data": [...]}`), a `{"models": [...]}`
/// envelope and a bare array. Entries without a usable identifier are
/// skipped; a body with none of these shapes is a protocol error.
pub(crate) fn parse_openai_models(body: &Value) -> Result<Vec<DiscoveredModel>, ConnectorError> {
    let entries = body
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| body.get("models").and_then(Value::as_array))
        .or_else(|| body.as_array())
        .ok_or_else(|| {
            ConnectorError::ProtocolError("model listing is not a list of models".into())
        })?;
    Ok(entries
        .iter()
        .take(MAX_MODELS)
        .filter_map(openai_entry)
        .collect())
}

/// Model names from Ollama's `GET /api/tags`.
pub(crate) fn parse_ollama_tags(body: &Value) -> Result<Vec<String>, ConnectorError> {
    let models = body["models"].as_array().ok_or_else(|| {
        ConnectorError::ProtocolError("Ollama model listing has no models array".into())
    })?;
    Ok(models
        .iter()
        .take(MAX_MODELS)
        .filter_map(|model| {
            model
                .get("name")
                .or_else(|| model.get("model"))
                .and_then(Value::as_str)
        })
        .filter(|name| !name.is_empty() && name.len() <= MAX_MODEL_ID_BYTES)
        .map(str::to_string)
        .collect())
}

/// Read Ollama's `POST /api/show` reply for one model.
///
/// The context window is, in order of preference: the `num_ctx` parameter
/// the model was created with (what the runner will actually use), then the
/// architecture's `*.context_length` from `model_info` (the most the model
/// can take). `capabilities` (`tools`, `vision`, `thinking`) is read where
/// the server reports it.
pub(crate) fn parse_ollama_show(id: &str, body: &Value) -> DiscoveredModel {
    let parameter_num_ctx = body["parameters"].as_str().and_then(|parameters| {
        parameters.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("num_ctx"))
                .then(|| words.next()?.parse::<u32>().ok())
                .flatten()
                .filter(|value| *value > 0)
        })
    });
    let architecture_context = body["model_info"].as_object().and_then(|info| {
        info.iter()
            .filter(|(key, _)| key.ends_with(".context_length"))
            .find_map(|(_, value)| positive_u32(value))
    });
    let capabilities = &body["capabilities"];
    DiscoveredModel {
        id: id.to_string(),
        context_window: parameter_num_ctx
            .or_else(|| body.get("context_length").and_then(positive_u32))
            .or(architecture_context),
        max_output_tokens: None,
        tool_calls: string_list_contains(capabilities, &["tools"]),
        json_schema_output: None,
        vision: string_list_contains(capabilities, &["vision"]),
        reasoning_content: string_list_contains(capabilities, &["thinking"]),
        prompt_caching: None,
        reasoning_effort: None,
    }
}

/// llama.cpp's `GET /props`: the context the server was actually started
/// with, which can be smaller than the model's training window.
pub(crate) fn parse_llamacpp_props(body: &Value) -> Option<u32> {
    first_positive(body, &["/default_generation_settings/n_ctx", "/n_ctx"])
}
