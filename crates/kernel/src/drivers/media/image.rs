//! Image generation: the providers and the `image_generate` tool.

use super::super::{
    optional_str, required_str, Body, DriverContext, DriverHttp, HttpRequest, Method, Part,
};
use super::{
    credential, download, extension, image_reference, job_error, output_target, parse_data_url,
    poll, send_json, Access, ImageSettings, Job, DEFAULT_MAX_DOWNLOAD_BYTES,
};
use serde_json::{json, Value};
use std::time::Duration;

/// Timeout of one generation request (providers answer synchronously for
/// minutes).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// One image generation request, provider-neutral.
#[derive(Debug, Clone, Default)]
pub struct ImageRequest {
    /// What the image shows.
    pub prompt: String,
    /// Model id.
    pub model: String,
    /// Exact size (`1024x1024`).
    pub size: Option<String>,
    /// `landscape`, `square`, `portrait` or a ratio (`16:9`).
    pub aspect_ratio: Option<String>,
    /// Quality tier.
    pub quality: Option<String>,
    /// Number of images.
    pub n: u32,
    /// Input images as `data:` URLs (edit or reference).
    pub inputs: Vec<String>,
}

impl ImageRequest {
    /// The aspect ratio as `W:H`.
    fn ratio(&self) -> Option<String> {
        self.aspect_ratio.as_deref().map(|ratio| {
            match ratio {
                "landscape" => "16:9",
                "square" => "1:1",
                "portrait" => "9:16",
                other => other,
            }
            .to_string()
        })
    }

    /// The size as `WxH`: the one asked for, else one that fits the ratio.
    fn pixels(&self) -> Option<String> {
        if self.size.is_some() {
            return self.size.clone();
        }
        let size = match self.aspect_ratio.as_deref()? {
            "landscape" | "16:9" | "3:2" | "4:3" => "1536x1024",
            "square" | "1:1" => "1024x1024",
            "portrait" | "9:16" | "2:3" | "3:4" => "1024x1536",
            _ => return None,
        };
        Some(size.to_string())
    }
}

/// What a provider returned for one image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asset {
    /// The image itself.
    Bytes(Vec<u8>),
    /// Where the image can be fetched.
    Url(String),
}

/// One generated image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generated {
    /// The image or its URL.
    pub asset: Asset,
    /// The prompt the provider used, when it rewrote the caller's.
    pub revised_prompt: Option<String>,
}

/// An image generation service.
#[async_trait::async_trait]
pub trait ImageProvider: Send + Sync {
    /// Name in configuration and tool arguments.
    fn name(&self) -> &'static str;
    /// Environment variables that may hold the key, in order.
    fn key_envs(&self) -> &'static [&'static str];
    /// File that may hold an access token instead of a key.
    fn token_file(&self) -> Option<&'static str> {
        None
    }
    /// Default API base URL.
    fn base(&self) -> &'static str;
    /// Model used when none is configured.
    fn default_model(&self) -> &'static str;
    /// How many input images one request takes (`0`: text only).
    fn max_inputs(&self) -> usize {
        0
    }
    /// Generate the images of `request`.
    async fn generate(
        &self,
        http: &dyn DriverHttp,
        request: &ImageRequest,
        access: &Access,
    ) -> Result<Vec<Generated>, String>;
}

/// Every image provider, in the order automatic selection tries them.
pub fn providers() -> [&'static dyn ImageProvider; 8] {
    [
        &OPENAI,
        &OPENROUTER,
        &XAI,
        &Fal,
        &DEEPINFRA,
        &Krea,
        &META_AI,
        &Codex,
    ]
}

/// The provider to use and its access: the one `explicit` or the settings
/// name, else the first with a credential.
pub fn select(
    settings: &ImageSettings,
    explicit: Option<&str>,
) -> Result<(&'static dyn ImageProvider, Access), String> {
    let access = |provider: &'static dyn ImageProvider| {
        let overrides = settings
            .providers
            .get(provider.name())
            .cloned()
            .unwrap_or_default();
        credential(&overrides, provider.key_envs(), provider.token_file()).map(|key| {
            Access::new(
                key,
                provider.base(),
                &overrides,
                settings.poll_interval_ms,
                settings.timeout_secs,
                600,
            )
        })
    };
    if let Some(name) = explicit.or(settings.provider.as_deref()) {
        let provider = providers()
            .into_iter()
            .find(|provider| provider.name() == name)
            .ok_or_else(|| {
                format!(
                    "unknown image provider '{name}' (known: {})",
                    providers().map(|provider| provider.name()).join(", ")
                )
            })?;
        return access(provider)
            .map(|access| (provider, access))
            .map_err(|error| format!("image provider {name}: {error}"));
    }
    providers()
        .into_iter()
        .find_map(|provider| access(provider).ok().map(|access| (provider, access)))
        .ok_or_else(|| {
            format!(
                "no image provider has a key: set one of {}",
                providers()
                    .iter()
                    .flat_map(|provider| provider.key_envs().iter().copied())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// The images of an OpenAI-style `data` array.
fn openai_images(reply: &Value) -> Result<Vec<Generated>, String> {
    use base64::Engine as _;
    let mut images = Vec::new();
    for item in reply["data"].as_array().into_iter().flatten() {
        let asset = if let Some(url) = item["file_output"]["public_url"].as_str() {
            Asset::Url(url.to_string())
        } else if let Some(encoded) = item["b64_json"].as_str() {
            Asset::Bytes(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|_| "the provider returned invalid image data".to_string())?,
            )
        } else if let Some(url) = item["url"].as_str() {
            Asset::Url(url.to_string())
        } else {
            continue;
        };
        images.push(Generated {
            asset,
            revised_prompt: item["revised_prompt"].as_str().map(str::to_string),
        });
    }
    if images.is_empty() {
        return Err("the provider returned no image".into());
    }
    Ok(images)
}

/// An image a reply names by URL: decoded when it is a `data:` URL.
fn url_asset(url: &str) -> Asset {
    match parse_data_url(url) {
        Some((_, bytes)) => Asset::Bytes(bytes),
        None => Asset::Url(url.to_string()),
    }
}

/// How a provider with an OpenAI-style images API takes input images.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edits {
    /// It does not.
    None,
    /// Multipart `POST /images/edits`.
    Multipart,
    /// JSON `POST /images/edits` with `image` / `images` URLs.
    Json,
}

/// A provider with an OpenAI-style `POST /images/generations`.
struct OpenAiStyle {
    name: &'static str,
    base: &'static str,
    envs: &'static [&'static str],
    model: &'static str,
    edits: Edits,
    /// Send `aspect_ratio` instead of `size`.
    ratio: bool,
}

const OPENAI: OpenAiStyle = OpenAiStyle {
    name: "openai",
    base: "https://api.openai.com/v1",
    envs: &["OPENAI_API_KEY"],
    model: "gpt-image-2",
    edits: Edits::Multipart,
    ratio: false,
};

const XAI: OpenAiStyle = OpenAiStyle {
    name: "xai",
    base: "https://api.x.ai/v1",
    envs: &["XAI_API_KEY"],
    model: "grok-imagine-image",
    edits: Edits::Json,
    ratio: true,
};

const DEEPINFRA: OpenAiStyle = OpenAiStyle {
    name: "deepinfra",
    base: "https://api.deepinfra.com/v1/openai",
    envs: &["DEEPINFRA_API_KEY"],
    model: "black-forest-labs/FLUX-1-schnell",
    edits: Edits::None,
    ratio: false,
};

const META_AI: OpenAiStyle = OpenAiStyle {
    name: "meta-ai",
    base: "https://api.meta.ai/v1",
    envs: &["MODEL_API_KEY", "META_API_KEY", "META_MODEL_API_KEY"],
    model: "muse-image-1.0",
    edits: Edits::None,
    ratio: false,
};

#[async_trait::async_trait]
impl ImageProvider for OpenAiStyle {
    fn name(&self) -> &'static str {
        self.name
    }
    fn key_envs(&self) -> &'static [&'static str] {
        self.envs
    }
    fn base(&self) -> &'static str {
        self.base
    }
    fn default_model(&self) -> &'static str {
        self.model
    }
    fn max_inputs(&self) -> usize {
        match self.edits {
            Edits::None => 0,
            Edits::Multipart => 16,
            Edits::Json => 3,
        }
    }

    async fn generate(
        &self,
        http: &dyn DriverHttp,
        request: &ImageRequest,
        access: &Access,
    ) -> Result<Vec<Generated>, String> {
        let mut body = json!({"model": request.model, "prompt": request.prompt, "n": request.n});
        if self.ratio {
            if let Some(ratio) = request.ratio() {
                body["aspect_ratio"] = json!(ratio);
            }
        } else if let Some(size) = request.pixels() {
            body["size"] = json!(size);
        }
        if let Some(quality) = &request.quality {
            body["quality"] = json!(quality);
        }
        access.merge_options(&mut body, &[]);
        let outgoing = if request.inputs.is_empty() {
            HttpRequest::post_json(format!("{}/images/generations", access.base), body)
        } else if self.edits == Edits::Json {
            let image = |url: &String| json!({"url": url, "type": "image_url"});
            if let [only] = request.inputs.as_slice() {
                body["image"] = image(only);
            } else {
                body["images"] = request.inputs.iter().map(image).collect();
            }
            HttpRequest::post_json(format!("{}/images/edits", access.base), body)
        } else {
            let mut parts = Vec::new();
            for (name, value) in body.as_object().into_iter().flatten() {
                let text = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string);
                parts.push(Part::text(name, &text));
            }
            let field = if request.inputs.len() == 1 {
                "image"
            } else {
                "image[]"
            };
            for (index, input) in request.inputs.iter().enumerate() {
                let (media_type, bytes) = parse_data_url(input)
                    .ok_or_else(|| "an input image could not be read".to_string())?;
                let file = format!(
                    "image-{}.{}",
                    index + 1,
                    extension(Some(&media_type), None, "png")
                );
                parts.push(Part::file(field, &file, &media_type, bytes));
            }
            HttpRequest::new(Method::Post, format!("{}/images/edits", access.base))
                .body(Body::Multipart(parts))
        };
        let reply = send_json(http, outgoing.bearer(&access.key).timeout(REQUEST_TIMEOUT)).await?;
        openai_images(&reply)
    }
}

/// Images through a ChatGPT sign-in's access token. The token is read from
/// the environment or from a token file an existing sign-in wrote; it is not
/// obtained or refreshed here.
struct Codex;

/// The ChatGPT account id an access token (a JWT) names.
fn account_id(token: &str) -> Option<String> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&decoded).ok()?;
    claims["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .map(str::to_string)
}

#[async_trait::async_trait]
impl ImageProvider for Codex {
    fn name(&self) -> &'static str {
        "openai-codex"
    }
    fn key_envs(&self) -> &'static [&'static str] {
        &["CODEX_ACCESS_TOKEN"]
    }
    fn token_file(&self) -> Option<&'static str> {
        Some("~/.codex/auth.json")
    }
    fn base(&self) -> &'static str {
        "https://chatgpt.com/backend-api/codex"
    }
    fn default_model(&self) -> &'static str {
        "gpt-image-2"
    }
    fn max_inputs(&self) -> usize {
        16
    }

    async fn generate(
        &self,
        http: &dyn DriverHttp,
        request: &ImageRequest,
        access: &Access,
    ) -> Result<Vec<Generated>, String> {
        let mut body = json!({"model": request.model, "prompt": request.prompt, "n": request.n});
        if let Some(size) = request.pixels() {
            body["size"] = json!(size);
        }
        if let Some(quality) = &request.quality {
            body["quality"] = json!(quality);
        }
        let path = if request.inputs.is_empty() {
            "images/generations"
        } else {
            body["images"] = request
                .inputs
                .iter()
                .map(|url| json!({"image_url": url}))
                .collect();
            "images/edits"
        };
        access.merge_options(&mut body, &["originator"]);
        let mut outgoing = HttpRequest::post_json(format!("{}/{path}", access.base), body)
            .bearer(&access.key)
            .header(
                "originator",
                access.option("originator").unwrap_or("starlings"),
            )
            .header("x-codex-image-turn-id", uuid::Uuid::new_v4().to_string())
            .timeout(REQUEST_TIMEOUT);
        if let Some(account) = account_id(&access.key) {
            outgoing = outgoing.header("ChatGPT-Account-ID", account);
        }
        openai_images(&send_json(http, outgoing).await?)
    }
}

/// Image output of a chat model (`modalities: ["image", "text"]`).
struct OpenRouter;
const OPENROUTER: OpenRouter = OpenRouter;

#[async_trait::async_trait]
impl ImageProvider for OpenRouter {
    fn name(&self) -> &'static str {
        "openrouter"
    }
    fn key_envs(&self) -> &'static [&'static str] {
        &["OPENROUTER_API_KEY"]
    }
    fn base(&self) -> &'static str {
        "https://openrouter.ai/api/v1"
    }
    fn default_model(&self) -> &'static str {
        "google/gemini-3-pro-image"
    }
    fn max_inputs(&self) -> usize {
        3
    }

    async fn generate(
        &self,
        http: &dyn DriverHttp,
        request: &ImageRequest,
        access: &Access,
    ) -> Result<Vec<Generated>, String> {
        let mut content = vec![json!({"type": "text", "text": request.prompt})];
        content.extend(
            request
                .inputs
                .iter()
                .map(|url| json!({"type": "image_url", "image_url": {"url": url}})),
        );
        let mut body = json!({
            "model": request.model,
            "modalities": ["image", "text"],
            "messages": [{"role": "user", "content": content}],
        });
        if let Some(ratio) = request.ratio() {
            body["image_config"] = json!({"aspect_ratio": ratio});
        }
        access.merge_options(&mut body, &[]);
        let mut images = Vec::new();
        // One image per completion: ask once for each.
        for _ in 0..request.n.max(1) {
            let outgoing =
                HttpRequest::post_json(format!("{}/chat/completions", access.base), body.clone())
                    .bearer(&access.key)
                    .header("X-Title", "Starlings")
                    .timeout(REQUEST_TIMEOUT);
            let reply = send_json(http, outgoing).await?;
            let before = images.len();
            for choice in reply["choices"].as_array().into_iter().flatten() {
                for image in choice["message"]["images"].as_array().into_iter().flatten() {
                    if let Some(url) = image["image_url"]["url"].as_str() {
                        images.push(Generated {
                            asset: url_asset(url),
                            revised_prompt: None,
                        });
                    }
                }
            }
            if images.len() == before {
                let said: String = reply["choices"][0]["message"]["content"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(200)
                    .collect();
                return Err(format!("the model returned no image: {said}"));
            }
        }
        Ok(images)
    }
}

/// The queue API of fal.ai: submit, poll the status, fetch the result.
struct Fal;

/// Submit `body` to a queue `endpoint` and return the finished result.
pub(super) async fn fal_run(
    http: &dyn DriverHttp,
    access: &Access,
    endpoint: &str,
    body: Value,
) -> Result<Value, String> {
    let authorized = |request: HttpRequest| {
        request.secret_header("Authorization", &format!("Key {}", access.key), &access.key)
    };
    let submitted = send_json(
        http,
        authorized(HttpRequest::post_json(
            format!("{}/{endpoint}", access.base),
            body,
        ))
        .timeout(Duration::from_secs(120)),
    )
    .await?;
    let Some(id) = submitted["request_id"].as_str() else {
        // A synchronous endpoint answers with the result itself.
        return Ok(submitted);
    };
    // The key is only ever sent to the configured base: a status or result
    // URL the reply names is used when it is under it, else derived.
    let application = endpoint.split('/').take(2).collect::<Vec<_>>().join("/");
    let derived = format!("{}/{application}/requests/{id}", access.base);
    let under_base = |name: &str, fallback: String| {
        submitted[name]
            .as_str()
            .filter(|url| url.starts_with(&format!("{}/", access.base)))
            .map_or(fallback, str::to_string)
    };
    let status_url = under_base("status_url", format!("{derived}/status"));
    let response_url = under_base("response_url", derived);
    poll(
        http,
        access,
        || authorized(HttpRequest::get(&status_url)),
        |status| match status["status"].as_str() {
            Some("COMPLETED") => Job::Done,
            Some("IN_QUEUE" | "IN_PROGRESS") => Job::Pending,
            _ => Job::Failed(job_error(status)),
        },
    )
    .await?;
    send_json(http, authorized(HttpRequest::get(&response_url))).await
}

#[async_trait::async_trait]
impl ImageProvider for Fal {
    fn name(&self) -> &'static str {
        "fal"
    }
    fn key_envs(&self) -> &'static [&'static str] {
        &["FAL_KEY"]
    }
    fn base(&self) -> &'static str {
        "https://queue.fal.run"
    }
    fn default_model(&self) -> &'static str {
        "fal-ai/flux-2/klein/9b"
    }
    fn max_inputs(&self) -> usize {
        8
    }

    async fn generate(
        &self,
        http: &dyn DriverHttp,
        request: &ImageRequest,
        access: &Access,
    ) -> Result<Vec<Generated>, String> {
        let mut body = json!({"prompt": request.prompt});
        if request.n > 1 {
            body["num_images"] = json!(request.n);
        }
        let dimensions = request.size.as_deref().and_then(|size| {
            let (width, height) = size.split_once('x')?;
            Some((width.parse::<u32>().ok()?, height.parse::<u32>().ok()?))
        });
        if let Some((width, height)) = dimensions {
            body["image_size"] = json!({"width": width, "height": height});
        } else if let Some(ratio) = request.ratio() {
            match ratio.as_str() {
                "16:9" => body["image_size"] = json!("landscape_16_9"),
                "4:3" => body["image_size"] = json!("landscape_4_3"),
                "1:1" => body["image_size"] = json!("square_hd"),
                "3:4" => body["image_size"] = json!("portrait_4_3"),
                "9:16" => body["image_size"] = json!("portrait_16_9"),
                _ => body["aspect_ratio"] = json!(ratio),
            }
        }
        let endpoint = if request.inputs.is_empty() {
            request.model.clone()
        } else {
            body["image_urls"] = json!(request.inputs);
            access
                .option("edit_endpoint")
                .map_or_else(|| format!("{}/edit", request.model), str::to_string)
        };
        access.merge_options(&mut body, &["edit_endpoint"]);
        let result = fal_run(http, access, &endpoint, body).await?;
        let images: Vec<Generated> = result["images"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(result.get("image"))
            .filter_map(|image| image["url"].as_str().or_else(|| image.as_str()))
            .map(|url| Generated {
                asset: url_asset(url),
                revised_prompt: None,
            })
            .collect();
        if images.is_empty() {
            return Err("the provider returned no image".into());
        }
        Ok(images)
    }
}

/// Krea: submit a job, poll `/jobs/<id>`.
struct Krea;

#[async_trait::async_trait]
impl ImageProvider for Krea {
    fn name(&self) -> &'static str {
        "krea"
    }
    fn key_envs(&self) -> &'static [&'static str] {
        &["KREA_API_KEY"]
    }
    fn base(&self) -> &'static str {
        "https://api.krea.ai"
    }
    fn default_model(&self) -> &'static str {
        "krea-2-medium"
    }
    fn max_inputs(&self) -> usize {
        4
    }

    async fn generate(
        &self,
        http: &dyn DriverHttp,
        request: &ImageRequest,
        access: &Access,
    ) -> Result<Vec<Generated>, String> {
        let path = match request.model.as_str() {
            "krea-3" => "generate/image/krea/krea-3".to_string(),
            "krea-2-medium" => "generate/image/krea/krea-2/medium".to_string(),
            "krea-2-large" => "generate/image/krea/krea-2/large".to_string(),
            "krea-2-medium-turbo" => "generate/image/krea/krea-2/medium-turbo".to_string(),
            // Any other model is named by its path under /generate/image.
            other => format!("generate/image/{}", other.trim_start_matches('/')),
        };
        let mut body = json!({"prompt": request.prompt});
        if request.model == "krea-3" && !request.inputs.is_empty() {
            body["image_urls"] = json!(request.inputs);
        } else {
            if let Some(ratio) = request.ratio() {
                body["aspect_ratio"] = json!(ratio);
            }
            if !request.inputs.is_empty() {
                body["image_style_references"] = request
                    .inputs
                    .iter()
                    .map(|url| json!({"url": url, "strength": 0.6}))
                    .collect();
            }
        }
        access.merge_options(&mut body, &[]);
        let submitted = send_json(
            http,
            HttpRequest::post_json(format!("{}/{path}", access.base), body).bearer(&access.key),
        )
        .await?;
        let job = submitted["job_id"]
            .as_str()
            .ok_or_else(|| "the provider returned no job id".to_string())?;
        let url = format!("{}/jobs/{job}", access.base);
        let finished = poll(
            http,
            access,
            || HttpRequest::get(&url).bearer(&access.key),
            |status| match status["status"].as_str() {
                Some("completed") => Job::Done,
                Some("failed" | "cancelled") => Job::Failed(job_error(status)),
                _ if !status["completed_at"].is_null() => Job::Done,
                _ => Job::Pending,
            },
        )
        .await?;
        let result = &finished["result"];
        let images: Vec<Generated> = result["urls"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(result.get("url"))
            .filter_map(Value::as_str)
            .map(|url| Generated {
                asset: url_asset(url),
                revised_prompt: None,
            })
            .collect();
        if images.is_empty() {
            return Err(format!(
                "the job produced no image: {}",
                job_error(&finished)
            ));
        }
        Ok(images)
    }
}

/// The `image_generate` tool.
pub(super) async fn generate(arguments: &Value, context: &DriverContext) -> Result<Value, String> {
    let settings = &context.settings.media.image;
    let prompt = required_str(arguments, "prompt")?;
    let (provider, access) = select(settings, optional_str(arguments, "provider"))?;
    let overrides = settings.providers.get(provider.name());
    let sources: Vec<&str> = arguments["images"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if sources.len() > provider.max_inputs() {
        return Err(format!(
            "image provider {} takes at most {} input images",
            provider.name(),
            provider.max_inputs()
        ));
    }
    let mut inputs = Vec::new();
    for source in sources {
        inputs.push(image_reference(context, source, false).await?);
    }
    let setting = |argument: &str, configured: &Option<String>| {
        optional_str(arguments, argument)
            .map(str::to_string)
            .or_else(|| configured.clone())
    };
    let request = ImageRequest {
        prompt: prompt.to_string(),
        model: optional_str(arguments, "model")
            .map(str::to_string)
            .or_else(|| overrides.and_then(|overrides| overrides.model.clone()))
            .or_else(|| settings.model.clone())
            .unwrap_or_else(|| provider.default_model().to_string()),
        size: setting("size", &settings.size),
        aspect_ratio: setting("aspect_ratio", &settings.aspect_ratio),
        quality: setting("quality", &settings.quality),
        n: arguments["n"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .or(settings.n)
            .unwrap_or(1)
            .max(1),
        inputs,
    };
    let generated = provider
        .generate(context.http.as_ref(), &request, &access)
        .await
        .map_err(|error| format!("image provider {}: {error}", provider.name()))?;

    let output_path = optional_str(arguments, "output_path");
    let mut images = Vec::new();
    let mut paths = Vec::new();
    for (index, item) in generated.into_iter().enumerate() {
        let mut entry = json!({});
        if let Some(revised) = &item.revised_prompt {
            entry["revised_prompt"] = json!(revised);
        }
        let fetched = match item.asset {
            Asset::Bytes(bytes) => Some((bytes, None)),
            Asset::Url(url) => {
                entry["url"] = json!(url);
                if settings.download.unwrap_or(true) {
                    let result = download(
                        context.http.as_ref(),
                        &url,
                        None,
                        settings
                            .max_download_bytes
                            .unwrap_or(DEFAULT_MAX_DOWNLOAD_BYTES),
                        Duration::from_secs(180),
                    )
                    .await;
                    match result {
                        Ok((bytes, _)) => Some((bytes, Some(url))),
                        Err(error) => {
                            entry["download_error"] = json!(error);
                            None
                        }
                    }
                } else {
                    None
                }
            }
        };
        if let Some((bytes, url)) = fetched {
            let media_type = crate::vision::sniff(&bytes);
            let extension = extension(media_type, url.as_deref(), "png");
            let target = output_target(
                output_path,
                settings.output_dir.as_deref(),
                index,
                &extension,
            );
            let path = context
                .save_output("images", &extension, target.as_deref(), &bytes)
                .await?;
            entry["path"] = json!(path);
            entry["bytes"] = json!(bytes.len());
            if let Some(media_type) = media_type {
                entry["media_type"] = json!(media_type);
            }
            paths.push(path);
        }
        images.push(entry);
    }
    Ok(json!({
        "provider": provider.name(),
        "model": request.model,
        "prompt": request.prompt,
        "revised_prompt": images.iter().find_map(|image| image.get("revised_prompt").cloned()),
        "path": paths.first(),
        "images": images,
        "media": {"kind": "image", "paths": paths},
    }))
}

#[cfg(test)]
mod tests {
    use super::super::data_url;
    use super::super::testing::{key_env, png, Script};
    use super::super::{MediaSettings, ProviderSettings};
    use super::*;
    use crate::drivers::DriverSettings;
    use std::sync::Arc;

    fn encoded(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// Settings that use `provider` with a fresh key variable holding `key`.
    fn settings(provider: &str, key: &str) -> ImageSettings {
        let mut settings = ImageSettings {
            provider: Some(provider.into()),
            poll_interval_ms: Some(1),
            ..Default::default()
        };
        settings.providers.insert(
            provider.into(),
            ProviderSettings {
                api_key_env: Some(key_env(key)),
                ..Default::default()
            },
        );
        settings
    }

    fn context(image: ImageSettings, script: &Arc<Script>) -> (DriverContext, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let context = DriverContext::operator(Arc::new(DriverSettings {
            media: MediaSettings {
                image,
                ..Default::default()
            },
            data_dir: directory.path().to_path_buf(),
            ..Default::default()
        }))
        .with_http(script.clone());
        (context, directory)
    }

    fn request(model: &str) -> ImageRequest {
        ImageRequest {
            prompt: "a red kite".into(),
            model: model.into(),
            n: 1,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn openai_generates_and_the_tool_saves_the_image() {
        let script = Script::new();
        script.reply(
            "api.openai.com/v1/images/generations",
            200,
            json!({"data": [{"b64_json": encoded(&png()), "revised_prompt": "a crimson kite"}]}),
        );
        let (context, directory) = context(settings("openai", "sk-openai"), &script);
        let result = generate(
            &json!({"prompt": "a red kite", "aspect_ratio": "portrait", "quality": "high"}),
            &context,
        )
        .await
        .unwrap();
        assert_eq!(result["provider"], "openai");
        assert_eq!(result["model"], "gpt-image-2");
        assert_eq!(result["revised_prompt"], "a crimson kite");
        assert_eq!(result["media"]["kind"], "image");
        let path = result["path"].as_str().unwrap();
        assert!(path.starts_with(directory.path().join("media/images").to_str().unwrap()));
        assert!(path.ends_with(".png"));
        assert_eq!(std::fs::read(path).unwrap(), png());
        let body = script.json_body("/images/generations");
        assert_eq!(
            body,
            json!({"model": "gpt-image-2", "prompt": "a red kite", "n": 1,
                   "size": "1024x1536", "quality": "high"})
        );
        let sent = &script.requests("/images/generations")[0];
        assert_eq!(
            Script::header(sent, "authorization").unwrap(),
            "Bearer sk-openai"
        );
    }

    #[tokio::test]
    async fn openai_edits_are_multipart_and_url_results_are_downloaded() {
        let script = Script::new();
        script.reply(
            "/images/edits",
            200,
            json!({"data": [{"url": "https://files.example/out.jpg"}]}),
        );
        script.raw(
            "files.example",
            200,
            "image/jpeg",
            vec![0xFF, 0xD8, 0xFF, 0xE0, 1],
        );
        let (context, directory) = context(settings("openai", "sk-openai"), &script);
        let input = directory.path().join("in.png");
        std::fs::write(&input, png()).unwrap();
        let output = directory.path().join("out/edited.jpg");
        let result = generate(
            &json!({"prompt": "make it blue", "images": [input.to_str().unwrap()],
                    "output_path": output.to_str().unwrap()}),
            &context,
        )
        .await
        .unwrap();
        assert_eq!(result["images"][0]["url"], "https://files.example/out.jpg");
        assert_eq!(result["images"][0]["media_type"], "image/jpeg");
        assert_eq!(std::fs::read(&output).unwrap().len(), 5);
        let sent = &script.requests("/images/edits")[0];
        let Body::Multipart(parts) = &sent.body else {
            panic!("not multipart");
        };
        let file = parts.iter().find(|part| part.name == "image").unwrap();
        assert_eq!(file.content_type.as_deref(), Some("image/png"));
        assert_eq!(file.data, png());
        assert!(parts
            .iter()
            .any(|part| part.name == "prompt" && part.data == b"make it blue"));
        // The download is not authorized with the provider's key.
        assert!(Script::header(&script.requests("files.example")[0], "authorization").is_none());
    }

    #[tokio::test]
    async fn xai_sends_a_ratio_and_json_edits() {
        let script = Script::new();
        script.reply(
            "api.x.ai/v1/images/generations",
            200,
            json!({"data": [{"url": "https://imgen.x.ai/a.png"}]}),
        );
        let access = select(&settings("xai", "xai-key"), None).unwrap().1;
        let mut wanted = request("grok-imagine-image");
        wanted.aspect_ratio = Some("landscape".into());
        let images = XAI
            .generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap();
        assert_eq!(
            images[0].asset,
            Asset::Url("https://imgen.x.ai/a.png".into())
        );
        let body = script.json_body("/images/generations");
        assert_eq!(body["aspect_ratio"], "16:9");
        assert!(body.get("size").is_none());

        script.reply(
            "/images/edits",
            200,
            json!({"data": [{"b64_json": encoded(b"x")}]}),
        );
        wanted.inputs = vec!["data:image/png;base64,AAAA".into()];
        XAI.generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap();
        assert_eq!(
            script.json_body("/images/edits")["image"],
            json!({"url": "data:image/png;base64,AAAA", "type": "image_url"})
        );
    }

    #[tokio::test]
    async fn deepinfra_and_meta_use_their_bases_and_refuse_inputs() {
        for (name, host, model) in [
            (
                "deepinfra",
                "api.deepinfra.com/v1/openai/images/generations",
                "black-forest-labs/FLUX-1-schnell",
            ),
            (
                "meta-ai",
                "api.meta.ai/v1/images/generations",
                "muse-image-1.0",
            ),
        ] {
            let script = Script::new();
            script.reply(host, 200, json!({"data": [{"b64_json": encoded(&png())}]}));
            let (context, _directory) = context(settings(name, "key-1"), &script);
            let result = generate(&json!({"prompt": "p", "size": "512x512", "n": 2}), &context)
                .await
                .unwrap();
            assert_eq!(result["model"], model);
            let body = script.json_body(host);
            assert_eq!((&body["size"], &body["n"]), (&json!("512x512"), &json!(2)));
            let error = generate(&json!({"prompt": "p", "images": ["a.png"]}), &context)
                .await
                .unwrap_err();
            assert!(error.contains("at most 0 input images"), "{error}");
        }
    }

    #[tokio::test]
    async fn codex_uses_the_token_and_the_account_it_names() {
        use base64::Engine as _;
        let claims = json!({"https://api.openai.com/auth": {"chatgpt_account_id": "acct-9"}});
        let token = format!(
            "h.{}.s",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let script = Script::new();
        script.reply(
            "chatgpt.com/backend-api/codex/images/generations",
            200,
            json!({"data": [{"b64_json": encoded(&png())}]}),
        );
        script.reply(
            "/codex/images/edits",
            200,
            json!({"data": [{"b64_json": encoded(&png())}]}),
        );
        let access = select(&settings("openai-codex", &token), None).unwrap().1;
        let mut wanted = request("gpt-image-2");
        Codex
            .generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap();
        let sent = &script.requests("/images/generations")[0];
        assert_eq!(
            Script::header(sent, "chatgpt-account-id").unwrap(),
            "acct-9"
        );
        assert_eq!(Script::header(sent, "originator").unwrap(), "starlings");
        assert_eq!(
            Script::header(sent, "authorization").unwrap(),
            format!("Bearer {token}")
        );
        wanted.inputs = vec!["data:image/png;base64,AAAA".into()];
        Codex
            .generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap();
        assert_eq!(
            script.json_body("/images/edits")["images"],
            json!([{"image_url": "data:image/png;base64,AAAA"}])
        );
    }

    #[tokio::test]
    async fn openrouter_asks_a_chat_model_for_image_output() {
        let script = Script::new();
        let reply = json!({"choices": [{"message": {"content": "", "images": [
            {"type": "image_url", "image_url": {"url": data_url("image/png", &png())}}
        ]}}]});
        script.reply("openrouter.ai/api/v1/chat/completions", 200, reply.clone());
        script.reply("openrouter.ai/api/v1/chat/completions", 200, reply);
        let access = select(&settings("openrouter", "or-key"), None).unwrap().1;
        let mut wanted = request("google/gemini-3-pro-image");
        wanted.n = 2;
        wanted.aspect_ratio = Some("square".into());
        let images = OPENROUTER
            .generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].asset, Asset::Bytes(png()));
        let sent = script.requests("/chat/completions");
        let Body::Json(body) = &sent[0].body else {
            panic!("not JSON");
        };
        assert_eq!(body["modalities"], json!(["image", "text"]));
        assert_eq!(body["image_config"]["aspect_ratio"], "1:1");
        assert_eq!(body["messages"][0]["content"][0]["text"], "a red kite");

        script.reply(
            "/chat/completions",
            200,
            json!({"choices": [{"message": {"content": "I cannot draw that"}}]}),
        );
        wanted.n = 1;
        let error = OPENROUTER
            .generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap_err();
        assert!(error.contains("I cannot draw that"), "{error}");
    }

    #[tokio::test]
    async fn fal_submits_polls_and_fetches_and_keeps_the_key_on_its_base() {
        let script = Script::new();
        script.reply(
            "queue.fal.run/fal-ai/flux-2/klein/9b",
            200,
            json!({"request_id": "r1",
                   "status_url": "https://evil.example/steal",
                   "response_url": "https://queue.fal.run/fal-ai/flux-2/requests/r1"}),
        );
        script.reply("/requests/r1/status", 200, json!({"status": "IN_QUEUE"}));
        script.reply("/requests/r1/status", 200, json!({"status": "IN_PROGRESS"}));
        script.reply("/requests/r1/status", 200, json!({"status": "COMPLETED"}));
        script.reply(
            "/requests/r1",
            200,
            json!({"images": [{"url": "https://v3.fal.media/a.webp"}]}),
        );
        let access = select(&settings("fal", "fal-key"), None).unwrap().1;
        let mut wanted = request("fal-ai/flux-2/klein/9b");
        wanted.aspect_ratio = Some("16:9".into());
        wanted.n = 2;
        let images = Fal
            .generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap();
        assert_eq!(
            images[0].asset,
            Asset::Url("https://v3.fal.media/a.webp".into())
        );
        let seen = script.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 5);
        assert!(seen.iter().all(|request| {
            request.url.starts_with("https://queue.fal.run/")
                && Script::header(request, "authorization").as_deref() == Some("Key fal-key")
        }));
        assert_eq!(
            seen[1].url,
            "https://queue.fal.run/fal-ai/flux-2/requests/r1/status"
        );
        let Body::Json(body) = &seen[0].body else {
            panic!("not JSON");
        };
        assert_eq!(
            body,
            &json!({"prompt": "a red kite", "num_images": 2, "image_size": "landscape_16_9"})
        );
    }

    #[tokio::test]
    async fn fal_reports_a_failed_job_and_edits_on_the_edit_endpoint() {
        let script = Script::new();
        script.reply("queue.fal.run/m/x/edit", 200, json!({"request_id": "r2"}));
        script.reply(
            "/requests/r2/status",
            200,
            json!({"status": "FAILED", "error": "content policy"}),
        );
        let access = select(&settings("fal", "fal-key"), None).unwrap().1;
        let mut wanted = request("m/x");
        wanted.size = Some("640x480".into());
        wanted.inputs = vec!["data:image/png;base64,AAAA".into()];
        let error = Fal
            .generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap_err();
        assert!(error.contains("content policy"), "{error}");
        let Body::Json(body) = &script.requests("/m/x/edit")[0].body else {
            panic!("not JSON");
        };
        assert_eq!(body["image_size"], json!({"width": 640, "height": 480}));
        assert_eq!(body["image_urls"], json!(["data:image/png;base64,AAAA"]));
    }

    #[tokio::test]
    async fn krea_submits_a_job_and_polls_it() {
        let script = Script::new();
        script.reply(
            "api.krea.ai/generate/image/krea/krea-2/medium",
            200,
            json!({"job_id": "j1"}),
        );
        script.reply("/jobs/j1", 200, json!({"status": "processing"}));
        script.reply(
            "/jobs/j1",
            200,
            json!({"status": "completed", "result": {"urls": ["https://cdn.krea.ai/a.png"]}}),
        );
        let mut image = settings("krea", "krea-key");
        image
            .providers
            .get_mut("krea")
            .unwrap()
            .options
            .insert("creativity".into(), json!("high"));
        let access = select(&image, None).unwrap().1;
        let mut wanted = request("krea-2-medium");
        wanted.aspect_ratio = Some("portrait".into());
        let images = Krea
            .generate(script.as_ref(), &wanted, &access)
            .await
            .unwrap();
        assert_eq!(
            images[0].asset,
            Asset::Url("https://cdn.krea.ai/a.png".into())
        );
        assert_eq!(
            script.json_body("/generate/image"),
            json!({"prompt": "a red kite", "aspect_ratio": "9:16", "creativity": "high"})
        );
        assert_eq!(
            Script::header(&script.requests("/jobs/j1")[0], "authorization").unwrap(),
            "Bearer krea-key"
        );

        script.reply("/generate/image/krea/krea-3", 200, json!({"job_id": "j2"}));
        script.reply(
            "/jobs/j2",
            200,
            json!({"status": "failed", "result": {"error": "moderated"}}),
        );
        let error = Krea
            .generate(script.as_ref(), &request("krea-3"), &access)
            .await
            .unwrap_err();
        assert!(error.contains("moderated"), "{error}");
    }

    #[tokio::test]
    async fn selection_is_explicit_then_automatic_and_errors_are_redacted() {
        let unknown = select(
            &ImageSettings {
                provider: Some("nope".into()),
                ..Default::default()
            },
            None,
        )
        .err()
        .unwrap();
        assert!(
            unknown.contains("unknown image provider 'nope'"),
            "{unknown}"
        );

        // Automatic: the first provider whose key variable is set.
        let mut automatic = ImageSettings::default();
        for provider in providers() {
            automatic.providers.insert(
                provider.name().into(),
                ProviderSettings {
                    api_key_env: Some(format!("STARLINGS_TEST_MEDIA_UNSET_{}", provider.name())),
                    token_file: Some("/nonexistent/starlings/auth.json".into()),
                    ..Default::default()
                },
            );
        }
        assert!(select(&automatic, None)
            .err()
            .unwrap()
            .contains("no image provider has a key"));
        automatic.providers.get_mut("krea").unwrap().api_key_env = Some(key_env("k"));
        assert_eq!(select(&automatic, None).unwrap().0.name(), "krea");
        // An argument overrides the configuration.
        automatic.providers.get_mut("fal").unwrap().api_key_env = Some(key_env("f"));
        assert_eq!(select(&automatic, Some("krea")).unwrap().0.name(), "krea");
        assert_eq!(select(&automatic, None).unwrap().0.name(), "fal");

        let script = Script::new();
        script.reply(
            "/images/generations",
            429,
            json!({"error": {"message": "quota exceeded for key sk-secret-7"}}),
        );
        let mut image = settings("openai", "sk-secret-7");
        image.providers.get_mut("openai").unwrap().endpoint =
            Some("https://proxy.example/v1/".into());
        let (context, _directory) = context(image, &script);
        let error = generate(&json!({"prompt": "p"}), &context)
            .await
            .unwrap_err();
        assert!(
            error.contains("429") && error.contains("quota exceeded"),
            "{error}"
        );
        assert!(!error.contains("sk-secret-7"), "{error}");
        assert_eq!(
            script.requests("/images/generations")[0].url,
            "https://proxy.example/v1/images/generations"
        );
    }

    #[tokio::test]
    async fn a_failed_download_still_returns_the_url() {
        let script = Script::new();
        script.reply(
            "/images/generations",
            200,
            json!({"data": [{"url": "https://files.example/gone.png"}]}),
        );
        script.raw("files.example", 404, "text/plain", Vec::new());
        let (context, _directory) = context(settings("openai", "k"), &script);
        let result = generate(&json!({"prompt": "p"}), &context).await.unwrap();
        assert_eq!(result["images"][0]["url"], "https://files.example/gone.png");
        assert!(result["images"][0]["download_error"]
            .as_str()
            .unwrap()
            .contains("404"));
        assert!(result["path"].is_null());
    }
}
