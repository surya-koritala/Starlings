//! Media: image and video generation and analysis.
//!
//! Generation goes to a cloud provider picked by name ([`image::providers`],
//! [`video::providers`]) or, when none is configured, the first one whose
//! API key is in the environment. Analysis sends the image (or a video's
//! sampled frames) to a model through the kernel's connector.

use super::{
    DriverClass, DriverContext, DriverHttp, DriverSettings, DriverTool, Family, HttpRequest,
    HttpResponse,
};
use futures_core::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

pub mod analyze;
pub mod image;
pub mod video;

/// Longest an image tool call may run.
const IMAGE_TOOL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Longest a video tool call may run.
const VIDEO_TOOL_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// Default wait between two polls of an asynchronous job.
const DEFAULT_POLL_INTERVAL_MS: u64 = 3_000;
/// Default bound on a downloaded result (1 GiB).
const DEFAULT_MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;
/// Largest input image or video read for a generation request (64 MiB).
const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;

/// `[media]` table of `config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MediaSettings {
    /// `[media.image]`: image generation.
    #[serde(skip_serializing_if = "ImageSettings::is_default")]
    pub image: ImageSettings,
    /// `[media.video]`: video generation, edit and extend.
    #[serde(skip_serializing_if = "VideoSettings::is_default")]
    pub video: VideoSettings,
    /// `[media.vision]`: image limits and image and video analysis.
    #[serde(skip_serializing_if = "VisionSettings::is_default")]
    pub vision: VisionSettings,
}

impl MediaSettings {
    /// Whether nothing is set (the table is then left out when saving).
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Overrides for one provider (`[media.image.providers.<name>]`,
/// `[media.video.providers.<name>]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderSettings {
    /// Base URL of the provider's API.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Environment variable that holds the API key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    /// Model used with this provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Model used for image-to-video, where it differs from `model`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_model: Option<String>,
    /// JSON file whose `tokens.access_token` (or `access_token`) is the
    /// credential, for a provider that signs in with a token file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_file: Option<String>,
    /// Extra fields merged into the request body.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, Value>,
}

/// `[media.image]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImageSettings {
    /// Provider name; unset picks the first one with a key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Model, for whichever provider is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Default size (`1024x1024`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    /// Default aspect ratio (`16:9`, or `landscape`, `square`, `portrait`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aspect_ratio: Option<String>,
    /// Default quality.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    /// Default number of images.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<u32>,
    /// Directory results are written to when the call names no
    /// `output_path` (a workspace path for an agent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    /// Download URL results and save them. Default on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download: Option<bool>,
    /// Bound on one downloaded result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_download_bytes: Option<u64>,
    /// Wait between two polls of a queued job, in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_interval_ms: Option<u64>,
    /// Longest a queued job is waited for, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Per-provider overrides.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<String, ProviderSettings>,
}

impl ImageSettings {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// `[media.video]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VideoSettings {
    /// Provider name; unset picks the first one with a key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Model, for whichever provider is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Default duration in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<u32>,
    /// Default aspect ratio (`16:9`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aspect_ratio: Option<String>,
    /// Default resolution (`720p`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Directory results are written to when the call names no
    /// `output_path` (a workspace path for an agent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    /// Download the finished video and save it. Default on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download: Option<bool>,
    /// Bound on one downloaded result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_download_bytes: Option<u64>,
    /// Wait between two polls of a job, in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_interval_ms: Option<u64>,
    /// Longest a job is waited for, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Per-provider overrides.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<String, ProviderSettings>,
}

impl VideoSettings {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// `[media.vision]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VisionSettings {
    /// How many of the newest images each request re-sends. Default 4;
    /// `0` re-sends all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replay_images: Option<u32>,
    /// Largest image sent to a model. Default 5 MiB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_image_bytes: Option<u64>,
    /// Downscale an image above `max_image_bytes` instead of refusing it.
    /// Default on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_shrink: Option<bool>,
    /// Largest image accepted for shrinking. Default 64 MiB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_source_bytes: Option<u64>,
    /// Program that resizes an image the built-in PNG downscale cannot.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resize_command: Vec<String>,
    /// Longest the resize program may run. Default 60.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resize_timeout_secs: Option<u64>,
    /// How many images a user may attach to one turn. Default: the replay
    /// budget; `0` is no limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_images_per_turn: Option<u32>,
    /// How often the analysis tools may send the same image for one agent.
    /// Default `0`: no limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_calls_per_image: Option<u32>,
    /// Registered model provider that answers `vision_analyze`. Unset: the
    /// auxiliary model, then the agent's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Output tokens of one analysis. Default 2000.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    /// Instruction given to the analysing model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Bound on an image fetched from a URL. Default 50 MiB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_download_bytes: Option<u64>,
    /// Timeout of an image or video download. Default 60.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_timeout_secs: Option<u64>,
    /// Chat-completions URL of a model that accepts video input.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_endpoint: Option<String>,
    /// Model sent to `video_endpoint`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_model: Option<String>,
    /// Environment variable with the key for `video_endpoint`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_api_key_env: Option<String>,
    /// Largest video sent whole. Default 50 MiB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_max_bytes: Option<u64>,
    /// Timeout of the video model request. Default 180.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_timeout_secs: Option<u64>,
    /// Send videos whole to `video_endpoint` when a key is set. Default on;
    /// off always samples frames.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_native: Option<bool>,
    /// Frame-sampling program (argv with `{input}`, `{output}`, `{frames}`
    /// and `{interval}` placeholders). Default: `ffmpeg`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ffmpeg_command: Vec<String>,
    /// Frames sampled from a video. Default: the replay budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames: Option<u32>,
    /// Seconds between two sampled frames. Default 2.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_interval_secs: Option<u32>,
}

impl VisionSettings {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The image limits these settings give ([`crate::vision::VisionLimits`]).
    pub fn limits(&self) -> crate::vision::VisionLimits {
        let defaults = crate::vision::VisionLimits::default();
        let bytes = |value: Option<u64>, default: usize| {
            value.map_or(default, |value| {
                usize::try_from(value).unwrap_or(usize::MAX).max(1)
            })
        };
        let replay_images = self
            .replay_images
            .map_or(defaults.replay_images, |count| count as usize);
        crate::vision::VisionLimits {
            replay_images,
            max_image_bytes: bytes(self.max_image_bytes, defaults.max_image_bytes),
            auto_shrink: self.auto_shrink.unwrap_or(defaults.auto_shrink),
            max_source_bytes: bytes(self.max_source_bytes, defaults.max_source_bytes),
            resize_command: self.resize_command.clone(),
            resize_timeout_secs: self
                .resize_timeout_secs
                .unwrap_or(defaults.resize_timeout_secs),
            max_images_per_turn: self
                .max_images_per_turn
                .map_or(replay_images, |count| count as usize),
            max_calls_per_image: self.max_calls_per_image.unwrap_or(0) as usize,
        }
    }
}

/// The family's entry in [`super::FAMILIES`].
pub const FAMILY: Family = Family {
    name: "media",
    tools,
    available,
    call,
};

fn tools() -> Vec<DriverTool> {
    let text = |description: &str| json!({"type": "string", "description": description});
    vec![
        DriverTool::new(
            "image_generate",
            DriverClass::Net,
            "Generate images from a text prompt (or edit the given input images) and save them. Returns the saved paths.",
            json!({
                "type": "object",
                "properties": {
                    "prompt": text("what the image shows"),
                    "aspect_ratio": text("landscape, square, portrait, or a ratio such as 16:9"),
                    "size": text("exact size such as 1024x1024, where the provider takes one"),
                    "quality": text("quality tier, where the provider has them"),
                    "n": {"type": "integer", "minimum": 1, "description": "number of images"},
                    "images": {"type": "array", "items": {"type": "string"}, "description": "input images to edit or use as references: workspace paths or URLs"},
                    "model": text("model id; default from configuration"),
                    "provider": text("provider name; default from configuration"),
                    "output_path": text("workspace path to save to")
                },
                "required": ["prompt"]
            }),
        )
        .with_timeout(IMAGE_TOOL_TIMEOUT),
        DriverTool::new(
            "video_generate",
            DriverClass::Net,
            "Generate a video from a text prompt, optionally starting from an image, and save it. Returns the saved path.",
            json!({
                "type": "object",
                "properties": {
                    "prompt": text("what the video shows"),
                    "image": text("first frame for image-to-video: a workspace path or URL"),
                    "duration": {"type": "integer", "minimum": 1, "description": "seconds"},
                    "aspect_ratio": text("such as 16:9, 9:16 or 1:1"),
                    "resolution": text("such as 480p, 720p or 1080p"),
                    "negative_prompt": text("what to avoid, where the provider supports it"),
                    "seed": {"type": "integer", "minimum": 0},
                    "audio": {"type": "boolean", "description": "generate sound, where the provider supports it"},
                    "model": text("model id; default from configuration"),
                    "provider": text("provider name; default from configuration"),
                    "output_path": text("workspace path to save to")
                },
                "required": ["prompt"]
            }),
        )
        .with_timeout(VIDEO_TOOL_TIMEOUT),
        DriverTool::new(
            "video_edit",
            DriverClass::Net,
            "Edit an existing video (given by URL) as the prompt describes and save the result.",
            json!({
                "type": "object",
                "properties": {
                    "prompt": text("the change to make"),
                    "video_url": text("URL of the video to edit"),
                    "model": text("model id; default from configuration"),
                    "provider": text("provider name; default from configuration"),
                    "output_path": text("workspace path to save to")
                },
                "required": ["prompt", "video_url"]
            }),
        )
        .with_timeout(VIDEO_TOOL_TIMEOUT),
        DriverTool::new(
            "video_extend",
            DriverClass::Net,
            "Continue an existing video (given by URL) as the prompt describes and save the result.",
            json!({
                "type": "object",
                "properties": {
                    "prompt": text("what happens next"),
                    "video_url": text("URL of the video to extend"),
                    "duration": {"type": "integer", "minimum": 1, "description": "seconds to add"},
                    "model": text("model id; default from configuration"),
                    "provider": text("provider name; default from configuration"),
                    "output_path": text("workspace path to save to")
                },
                "required": ["prompt", "video_url"]
            }),
        )
        .with_timeout(VIDEO_TOOL_TIMEOUT),
        DriverTool::new(
            "vision_analyze",
            DriverClass::Net,
            "Look at an image (a workspace path or a URL) with a vision model and answer a question about it.",
            json!({
                "type": "object",
                "properties": {
                    "image": text("workspace path or URL of the image"),
                    "question": text("what to find out; default: describe the image")
                },
                "required": ["image"]
            }),
        )
        .with_timeout(IMAGE_TOOL_TIMEOUT),
        DriverTool::new(
            "video_analyze",
            DriverClass::Net,
            "Watch a video (a workspace path or a URL) with a model and answer a question about it. Without a model that takes video, frames are sampled and analysed.",
            json!({
                "type": "object",
                "properties": {
                    "video": text("workspace path or URL of the video"),
                    "question": text("what to find out; default: describe the video"),
                    "frames": {"type": "integer", "minimum": 1, "description": "frames to sample when the video is not sent whole"},
                    "interval_secs": {"type": "integer", "minimum": 1, "description": "seconds between sampled frames"}
                },
                "required": ["video"]
            }),
        )
        .with_timeout(IMAGE_TOOL_TIMEOUT),
    ]
}

fn available(tool: &str, settings: &DriverSettings) -> bool {
    let media = &settings.media;
    match tool {
        "image_generate" => image::select(&media.image, None).is_ok(),
        "video_generate" => video::select(&media.video, None, video::Operation::Generate).is_ok(),
        "video_edit" => video::select(&media.video, None, video::Operation::Edit).is_ok(),
        "video_extend" => video::select(&media.video, None, video::Operation::Extend).is_ok(),
        _ => true,
    }
}

fn call<'a>(
    tool: &'a str,
    arguments: Value,
    context: &'a DriverContext,
) -> BoxFuture<'a, Result<Value, String>> {
    Box::pin(async move {
        match tool {
            "image_generate" => image::generate(&arguments, context).await,
            "video_generate" => video::run(video::Operation::Generate, &arguments, context).await,
            "video_edit" => video::run(video::Operation::Edit, &arguments, context).await,
            "video_extend" => video::run(video::Operation::Extend, &arguments, context).await,
            "vision_analyze" => analyze::image(&arguments, context).await,
            "video_analyze" => analyze::video(&arguments, context).await,
            _ => Err(format!("no driver serves '{tool}'")),
        }
    })
}

/// What a provider call may use: the key, the API base and the job timing.
#[derive(Debug, Clone)]
pub struct Access {
    /// API key or token.
    pub key: String,
    /// Base URL without a trailing slash.
    pub base: String,
    /// Extra request-body fields from configuration.
    pub options: BTreeMap<String, Value>,
    /// Wait between two polls.
    pub poll_interval: Duration,
    /// Longest a job is waited for.
    pub deadline: Duration,
}

impl Access {
    fn new(
        key: String,
        default_base: &str,
        provider: &ProviderSettings,
        poll_interval_ms: Option<u64>,
        timeout_secs: Option<u64>,
        default_timeout_secs: u64,
    ) -> Self {
        Self {
            key,
            base: provider
                .endpoint
                .as_deref()
                .unwrap_or(default_base)
                .trim_end_matches('/')
                .to_string(),
            options: provider.options.clone(),
            poll_interval: Duration::from_millis(
                poll_interval_ms.unwrap_or(DEFAULT_POLL_INTERVAL_MS),
            ),
            deadline: Duration::from_secs(timeout_secs.unwrap_or(default_timeout_secs)),
        }
    }

    /// A string option.
    fn option(&self, name: &str) -> Option<&str> {
        self.options.get(name).and_then(Value::as_str)
    }

    /// Merge the configured options into `body`, except the ones in
    /// `reserved` (they steer the client, not the provider).
    fn merge_options(&self, body: &mut Value, reserved: &[&str]) {
        if let Some(object) = body.as_object_mut() {
            for (name, value) in &self.options {
                if !reserved.contains(&name.as_str()) {
                    object.insert(name.clone(), value.clone());
                }
            }
        }
    }
}

/// The credential of `provider`: the key from its environment variable, or
/// the access token in its token file.
fn credential(
    provider: &ProviderSettings,
    default_envs: &[&str],
    default_token_file: Option<&str>,
) -> Result<String, String> {
    let from_env = super::api_key(provider.api_key_env.as_deref(), default_envs);
    let Some(file) = provider.token_file.as_deref().or(default_token_file) else {
        return from_env;
    };
    if let Ok(key) = from_env {
        return Ok(key);
    }
    let path = match file.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(|home| std::path::PathBuf::from(home).join(rest))
            .ok_or_else(|| "no home directory for the token file".to_string())?,
        None => std::path::PathBuf::from(file),
    };
    let missing = || {
        format!(
            "no credential: set {} or sign in so that {} holds an access token",
            provider
                .api_key_env
                .as_deref()
                .map_or_else(|| default_envs.join(" or "), str::to_string),
            path.display()
        )
    };
    let text = std::fs::read_to_string(&path).map_err(|_| missing())?;
    let document: Value = serde_json::from_str(&text).map_err(|_| missing())?;
    document["tokens"]["access_token"]
        .as_str()
        .or_else(|| document["access_token"].as_str())
        .filter(|token| !token.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(missing)
}

/// The message of a provider's error body, or the start of the body.
fn error_message(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let parsed = serde_json::from_slice::<Value>(body).ok();
    let message = parsed.as_ref().and_then(|value| {
        value["error"]["message"]
            .as_str()
            .or_else(|| value["error"].as_str())
            .or_else(|| value["message"].as_str())
            .or_else(|| value["detail"].as_str())
    });
    message.unwrap_or(&text).chars().take(500).collect()
}

/// Send `request` and return the response when it is 2xx; otherwise an error
/// with the status and the provider's message, without the request's secrets.
async fn send(http: &dyn DriverHttp, request: HttpRequest) -> Result<HttpResponse, String> {
    let mut redactor = HttpRequest::get("");
    redactor.secrets.clone_from(&request.secrets);
    let response = http.send(request).await?;
    if response.ok() {
        return Ok(response);
    }
    Err(redactor.redact(&format!(
        "the provider returned status {}: {}",
        response.status,
        error_message(&response.body).trim()
    )))
}

/// [`send`], with the body parsed as JSON.
async fn send_json(http: &dyn DriverHttp, request: HttpRequest) -> Result<Value, String> {
    send(http, request).await?.json()
}

/// State of an asynchronous job.
enum Job {
    /// Still running.
    Pending,
    /// Finished.
    Done,
    /// Ended without a result.
    Failed(String),
}

/// Poll with `request` until `state` reports the job finished, the job
/// fails, or `access.deadline` passes. Returns the last status document.
async fn poll(
    http: &dyn DriverHttp,
    access: &Access,
    request: impl Fn() -> HttpRequest,
    state: impl Fn(&Value) -> Job,
) -> Result<Value, String> {
    let started = std::time::Instant::now();
    loop {
        let status = send_json(http, request()).await?;
        match state(&status) {
            Job::Done => return Ok(status),
            Job::Failed(reason) => return Err(format!("the job failed: {reason}")),
            Job::Pending => {}
        }
        if started.elapsed() >= access.deadline {
            return Err(format!(
                "the job did not finish within {} seconds",
                access.deadline.as_secs()
            ));
        }
        tokio::time::sleep(access.poll_interval).await;
    }
}

/// The failure reason a status document carries.
fn job_error(status: &Value) -> String {
    let error = &status["error"];
    error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .or_else(|| status["message"].as_str())
        .or_else(|| status["result"]["error"].as_str())
        .map_or_else(
            || {
                status["status"]
                    .as_str()
                    .unwrap_or("no reason given")
                    .to_string()
            },
            |reason| reason.chars().take(500).collect(),
        )
}

/// GET `url` through the transport, following up to five redirects (each hop
/// is checked like any other request). `bearer` is sent to the first host
/// only. Returns the bytes and the content type.
async fn download(
    http: &dyn DriverHttp,
    url: &str,
    bearer: Option<&str>,
    max_bytes: u64,
    timeout: Duration,
) -> Result<(Vec<u8>, Option<String>), String> {
    let mut url = url.to_string();
    for hop in 0..=5 {
        let mut request = HttpRequest::get(&url).timeout(timeout);
        request.max_bytes = Some(usize::try_from(max_bytes).unwrap_or(usize::MAX));
        if let (Some(key), 0) = (bearer, hop) {
            request = request.bearer(key);
        }
        let response = http.send(request).await?;
        if (300..400).contains(&response.status) {
            let location = response
                .header("location")
                .ok_or_else(|| "the download redirected without a location".to_string())?;
            url = reqwest::Url::parse(&url)
                .and_then(|base| base.join(location))
                .map_err(|_| "the download redirected to an invalid location".to_string())?
                .to_string();
            continue;
        }
        if !response.ok() {
            return Err(format!("the download returned status {}", response.status));
        }
        let content_type = response.header("content-type").map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or(value)
                .trim()
                .to_ascii_lowercase()
        });
        return Ok((response.body, content_type));
    }
    Err("the download redirected too many times".into())
}

/// `data:<media type>;base64,<bytes>`.
fn data_url(media_type: &str, bytes: &[u8]) -> String {
    use base64::Engine as _;
    format!(
        "data:{media_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// The media type and bytes of a base64 `data:` URL.
fn parse_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    use base64::Engine as _;
    let (header, data) = url.strip_prefix("data:")?.split_once(',')?;
    let media_type = header.strip_suffix(";base64")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .ok()?;
    Some((media_type.to_string(), bytes))
}

fn is_remote(source: &str) -> bool {
    source.starts_with("http://") || source.starts_with("https://")
}

/// A file the caller named: a workspace path, a URL or a `data:` URL.
struct Source {
    bytes: Vec<u8>,
    /// Whether the bytes came from the network.
    remote: bool,
    /// Declared content type, when the source carried one.
    content_type: Option<String>,
}

async fn load_source(
    context: &DriverContext,
    source: &str,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Source, String> {
    if source.starts_with("data:") {
        let (content_type, bytes) =
            parse_data_url(source).ok_or_else(|| "the data: URL is not base64".to_string())?;
        if bytes.len() > max_bytes {
            return Err(format!("the data: URL is larger than {max_bytes} bytes"));
        }
        return Ok(Source {
            bytes,
            remote: false,
            content_type: Some(content_type),
        });
    }
    if is_remote(source) {
        let (bytes, content_type) = download(
            context.http.as_ref(),
            source,
            None,
            max_bytes as u64,
            timeout,
        )
        .await?;
        return Ok(Source {
            bytes,
            remote: true,
            content_type,
        });
    }
    let path = source.strip_prefix("file://").unwrap_or(source);
    Ok(Source {
        bytes: context.read_file(path, max_bytes).await?,
        remote: false,
        content_type: None,
    })
}

/// An input image as a `data:` URL, or its own URL when `keep_remote`.
async fn image_reference(
    context: &DriverContext,
    source: &str,
    keep_remote: bool,
) -> Result<String, String> {
    if keep_remote && is_remote(source) {
        return Ok(source.to_string());
    }
    let loaded = load_source(context, source, MAX_INPUT_BYTES, Duration::from_secs(60)).await?;
    let media_type = crate::vision::sniff(&loaded.bytes)
        .ok_or_else(|| format!("{source} is not a PNG, JPEG, WebP or GIF image"))?;
    Ok(data_url(media_type, &loaded.bytes))
}

/// File extension for a media type or, failing that, for the URL's path.
fn extension(content_type: Option<&str>, url: Option<&str>, fallback: &'static str) -> String {
    let by_type = match content_type.unwrap_or("") {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        "video/mp4" => Some("mp4"),
        "video/webm" => Some("webm"),
        "video/quicktime" => Some("mov"),
        "video/x-matroska" => Some("mkv"),
        _ => None,
    };
    if let Some(extension) = by_type {
        return extension.to_string();
    }
    url.and_then(|url| reqwest::Url::parse(url).ok())
        .and_then(|url| {
            let path = url.path().to_ascii_lowercase();
            let extension = path.rsplit_once('.')?.1.to_string();
            [
                "png", "jpg", "jpeg", "webp", "gif", "mp4", "webm", "mov", "mkv",
            ]
            .contains(&extension.as_str())
            .then_some(extension)
        })
        .unwrap_or_else(|| fallback.to_string())
}

/// Where the `index`-th result goes: the caller's `output_path` (numbered
/// after the first), else a new file in the configured `output_dir`, else
/// `None` for the kernel's media directory.
fn output_target(
    output_path: Option<&str>,
    output_dir: Option<&str>,
    index: usize,
    extension: &str,
) -> Option<String> {
    if let Some(path) = output_path {
        if index == 0 {
            return Some(path.to_string());
        }
        let number = index + 1;
        return Some(match path.rsplit_once('.') {
            Some((stem, ext)) if !ext.contains('/') => format!("{stem}-{number}.{ext}"),
            _ => format!("{path}-{number}"),
        });
    }
    output_dir.map(|directory| {
        format!(
            "{}/{}.{extension}",
            directory.trim_end_matches('/'),
            uuid::Uuid::new_v4().simple()
        )
    })
}

#[cfg(test)]
pub(crate) mod testing {
    //! A scripted transport for provider tests.
    use super::super::{DriverHttp, HttpRequest, HttpResponse};
    use serde_json::Value;
    use std::sync::Mutex;

    /// Answers each request with the first unused reply whose URL fragment
    /// the request URL contains, and records every request.
    #[derive(Default)]
    pub(crate) struct Script {
        replies: Mutex<Vec<(String, HttpResponse)>>,
        pub(crate) seen: Mutex<Vec<HttpRequest>>,
    }

    impl Script {
        pub(crate) fn new() -> std::sync::Arc<Self> {
            std::sync::Arc::new(Self::default())
        }

        pub(crate) fn reply(&self, fragment: &str, status: u16, body: Value) {
            self.raw(
                fragment,
                status,
                "application/json",
                body.to_string().into_bytes(),
            );
        }

        pub(crate) fn raw(&self, fragment: &str, status: u16, content_type: &str, body: Vec<u8>) {
            self.replies.lock().unwrap().push((
                fragment.to_string(),
                HttpResponse {
                    status,
                    headers: vec![("content-type".into(), content_type.into())],
                    body,
                },
            ));
        }

        pub(crate) fn redirect(&self, fragment: &str, location: &str) {
            self.replies.lock().unwrap().push((
                fragment.to_string(),
                HttpResponse {
                    status: 302,
                    headers: vec![("location".into(), location.into())],
                    body: Vec::new(),
                },
            ));
        }

        /// The recorded requests whose URL contains `fragment`.
        pub(crate) fn requests(&self, fragment: &str) -> Vec<HttpRequest> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .filter(|request| request.url.contains(fragment))
                .cloned()
                .collect()
        }

        /// The JSON body of the only request whose URL contains `fragment`.
        pub(crate) fn json_body(&self, fragment: &str) -> Value {
            let requests = self.requests(fragment);
            assert_eq!(requests.len(), 1, "requests to {fragment}");
            match &requests[0].body {
                super::super::Body::Json(body) => body.clone(),
                other => panic!("not a JSON body: {other:?}"),
            }
        }

        pub(crate) fn header(request: &HttpRequest, name: &str) -> Option<String> {
            request
                .headers
                .iter()
                .find(|(header, _)| header.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        }
    }

    #[async_trait::async_trait]
    impl DriverHttp for Script {
        async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
            self.seen.lock().unwrap().push(request.clone());
            let mut replies = self.replies.lock().unwrap();
            let index = replies
                .iter()
                .position(|(fragment, _)| request.url.contains(fragment.as_str()))
                .ok_or_else(|| format!("no scripted reply for {}", request.url))?;
            Ok(replies.remove(index).1)
        }
    }

    /// A name for an environment variable no other test uses, set to `value`.
    pub(crate) fn key_env(value: &str) -> String {
        let name = format!("STARLINGS_TEST_MEDIA_{}", uuid::Uuid::new_v4().simple());
        std::env::set_var(&name, value);
        name
    }

    /// A 1x1 PNG.
    pub(crate) fn png() -> Vec<u8> {
        let mut encoded = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut encoded, 1, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[10, 20, 30]).unwrap();
        }
        encoded
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Script;
    use super::*;

    #[test]
    fn settings_round_trip_and_defaults_are_permissive() {
        let settings: MediaSettings = toml::from_str(
            r#"
            [image]
            provider = "fal"
            size = "1024x1024"
            [image.providers.fal]
            endpoint = "http://127.0.0.1:9/"
            api_key_env = "MY_FAL"
            options = { num_inference_steps = 4 }
            [video]
            duration_secs = 6
            poll_interval_ms = 10
            [vision]
            replay_images = 8
            max_image_bytes = 1048576
            auto_shrink = false
            max_calls_per_image = 2
            "#,
        )
        .unwrap();
        assert_eq!(
            settings.image.providers["fal"].options["num_inference_steps"],
            4
        );
        let limits = settings.vision.limits();
        assert_eq!(
            (
                limits.replay_images,
                limits.max_image_bytes,
                limits.auto_shrink
            ),
            (8, 1_048_576, false)
        );
        assert_eq!(
            (limits.max_images_per_turn, limits.max_calls_per_image),
            (8, 2)
        );
        let text = toml::to_string(&settings).unwrap();
        assert_eq!(toml::from_str::<MediaSettings>(&text).unwrap(), settings);
        assert!(toml::from_str::<MediaSettings>("[image]\nunknown = 1").is_err());

        let defaults = MediaSettings::default();
        assert!(defaults.is_default());
        assert_eq!(toml::to_string(&defaults).unwrap().trim(), "");
        assert_eq!(
            defaults.vision.limits(),
            crate::vision::VisionLimits::default()
        );
        assert!(crate::vision::VisionLimits::default().auto_shrink);
    }

    #[test]
    fn data_urls_and_targets() {
        let url = data_url("image/png", b"abc");
        assert_eq!(
            parse_data_url(&url).unwrap(),
            ("image/png".into(), b"abc".to_vec())
        );
        assert!(parse_data_url("data:text/plain,abc").is_none());
        assert_eq!(extension(Some("video/quicktime"), None, "mp4"), "mov");
        assert_eq!(
            extension(None, Some("https://cdn.example/a/b.WEBP?x=1"), "png"),
            "webp"
        );
        assert_eq!(
            extension(Some("application/octet-stream"), None, "png"),
            "png"
        );
        assert_eq!(
            output_target(Some("out/a.png"), None, 0, "png").unwrap(),
            "out/a.png"
        );
        assert_eq!(
            output_target(Some("out/a.png"), None, 2, "png").unwrap(),
            "out/a-3.png"
        );
        assert!(output_target(None, Some("gen/"), 0, "jpg")
            .unwrap()
            .starts_with("gen/"));
        assert!(output_target(None, None, 0, "png").is_none());
    }

    #[tokio::test]
    async fn errors_name_the_status_and_never_the_key() {
        let script = Script::new();
        script.reply(
            "/fail",
            401,
            json!({"error": {"message": "bad key sk-live-1"}}),
        );
        let error = send_json(
            script.as_ref(),
            HttpRequest::post_json("https://api.example/fail", json!({})).bearer("sk-live-1"),
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("401") && error.contains("bad key"),
            "{error}"
        );
        assert!(!error.contains("sk-live-1"), "{error}");
    }

    #[tokio::test]
    async fn downloads_follow_redirects_without_forwarding_the_key() {
        let script = Script::new();
        script.redirect("/content", "https://cdn.example/file.mp4");
        script.raw(
            "cdn.example",
            200,
            "video/mp4; codecs=avc1",
            b"movie".to_vec(),
        );
        let (bytes, content_type) = download(
            script.as_ref(),
            "https://api.example/content",
            Some("sk-1"),
            1024,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(
            (bytes.as_slice(), content_type.as_deref()),
            (&b"movie"[..], Some("video/mp4"))
        );
        let seen = script.seen.lock().unwrap();
        assert!(Script::header(&seen[0], "authorization").is_some());
        assert!(Script::header(&seen[1], "authorization").is_none());
    }

    #[tokio::test]
    async fn polling_stops_on_done_failure_and_deadline() {
        let access = Access {
            key: "k".into(),
            base: "https://api.example".into(),
            options: BTreeMap::new(),
            poll_interval: Duration::from_millis(1),
            deadline: Duration::from_millis(30),
        };
        let state = |status: &Value| match status["status"].as_str() {
            Some("done") => Job::Done,
            Some("failed") => Job::Failed(job_error(status)),
            _ => Job::Pending,
        };
        let request = || HttpRequest::get("https://api.example/job");

        let script = Script::new();
        script.reply("/job", 200, json!({"status": "queued"}));
        script.reply("/job", 200, json!({"status": "done", "url": "u"}));
        let done = poll(script.as_ref(), &access, request, state)
            .await
            .unwrap();
        assert_eq!(done["url"], "u");

        let script = Script::new();
        script.reply(
            "/job",
            200,
            json!({"status": "failed", "error": {"message": "nsfw"}}),
        );
        let error = poll(script.as_ref(), &access, request, state)
            .await
            .err()
            .unwrap();
        assert!(error.contains("nsfw"), "{error}");

        let script = Script::new();
        for _ in 0..200 {
            script.reply("/job", 200, json!({"status": "queued"}));
        }
        let error = poll(script.as_ref(), &access, request, state)
            .await
            .err()
            .unwrap();
        assert!(error.contains("did not finish"), "{error}");
    }

    #[test]
    fn a_token_file_is_a_credential() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("auth.json");
        std::fs::write(&file, r#"{"tokens":{"access_token":"tok-1"}}"#).unwrap();
        let provider = ProviderSettings {
            api_key_env: Some("STARLINGS_TEST_MEDIA_UNSET_TOKEN".into()),
            token_file: Some(file.to_string_lossy().into_owned()),
            ..Default::default()
        };
        assert_eq!(credential(&provider, &[], None).unwrap(), "tok-1");
        std::fs::write(&file, "{}").unwrap();
        let error = credential(&provider, &[], None).unwrap_err();
        assert!(
            error.contains("STARLINGS_TEST_MEDIA_UNSET_TOKEN"),
            "{error}"
        );
    }
}
