//! Video generation: the providers and the `video_generate`, `video_edit`
//! and `video_extend` tools.
//!
//! Every provider runs an asynchronous job: submit, poll until it ends,
//! then download the result (bounded) and save it.

use super::super::{optional_str, required_str, DriverContext, DriverHttp, HttpRequest};
use super::image::fal_run;
use super::{
    credential, download, extension, image_reference, is_remote, job_error, output_target, poll,
    send_json, Access, Job, VideoSettings, DEFAULT_MAX_DOWNLOAD_BYTES,
};
use serde_json::{json, Value};
use std::time::Duration;

/// Longest a job is waited for when nothing is configured (30 minutes).
const DEFAULT_JOB_TIMEOUT_SECS: u64 = 30 * 60;
const SUBMIT_TIMEOUT: Duration = Duration::from_secs(120);

/// What a video tool asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// A new video from a prompt (and optionally a first frame).
    Generate,
    /// Change an existing video.
    Edit,
    /// Continue an existing video.
    Extend,
}

impl Operation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Generate => "generate",
            Self::Edit => "edit",
            Self::Extend => "extend",
        }
    }
}

/// One video request, provider-neutral.
#[derive(Debug, Clone, Default)]
pub struct VideoRequest {
    /// What the video shows, or the change to make.
    pub prompt: String,
    /// Model id.
    pub model: String,
    /// First frame: a `data:` URL or an http(s) URL.
    pub image: Option<String>,
    /// The video to edit or extend (http(s) URL).
    pub video_url: Option<String>,
    /// Seconds.
    pub duration: Option<u32>,
    /// `16:9`, `9:16`, ...
    pub aspect_ratio: Option<String>,
    /// `720p`, ...
    pub resolution: Option<String>,
    /// What to avoid.
    pub negative_prompt: Option<String>,
    /// Seed.
    pub seed: Option<u64>,
    /// Generate sound.
    pub audio: Option<bool>,
}

/// Where the finished video is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Produced {
    /// Download URL.
    pub url: String,
    /// Whether the download needs the provider's key (only ever sent when
    /// the URL is under the provider's base).
    pub authorized: bool,
    /// Provider's job id.
    pub job: Option<String>,
}

/// A video generation service.
#[async_trait::async_trait]
pub trait VideoProvider: Send + Sync {
    /// Name in configuration and tool arguments.
    fn name(&self) -> &'static str;
    /// Environment variables that may hold the key, in order.
    fn key_envs(&self) -> &'static [&'static str];
    /// Default API base URL.
    fn base(&self) -> &'static str;
    /// Model used when none is configured.
    fn default_model(&self) -> &'static str;
    /// Model used for image-to-video when none is configured.
    fn default_image_model(&self) -> Option<&'static str> {
        None
    }
    /// Whether the provider can do `operation` with these options.
    fn supports(&self, operation: Operation, _access: &Access) -> bool {
        operation == Operation::Generate
    }
    /// Run the job.
    async fn run(
        &self,
        http: &dyn DriverHttp,
        operation: Operation,
        request: &VideoRequest,
        access: &Access,
    ) -> Result<Produced, String>;
}

/// Every video provider, in the order automatic selection tries them.
pub fn providers() -> [&'static dyn VideoProvider; 5] {
    [&Xai, &Fal, &OPENROUTER, &DEEPINFRA, &OPENAI]
}

/// The provider to use for `operation` and its access: the one `explicit`
/// or the settings name, else the first with a credential that can do it.
pub fn select(
    settings: &VideoSettings,
    explicit: Option<&str>,
    operation: Operation,
) -> Result<(&'static dyn VideoProvider, Access), String> {
    let access = |provider: &'static dyn VideoProvider| {
        let overrides = settings
            .providers
            .get(provider.name())
            .cloned()
            .unwrap_or_default();
        credential(&overrides, provider.key_envs(), None).map(|key| {
            Access::new(
                key,
                provider.base(),
                &overrides,
                settings.poll_interval_ms,
                settings.timeout_secs,
                DEFAULT_JOB_TIMEOUT_SECS,
            )
        })
    };
    if let Some(name) = explicit.or(settings.provider.as_deref()) {
        let provider = providers()
            .into_iter()
            .find(|provider| provider.name() == name)
            .ok_or_else(|| {
                format!(
                    "unknown video provider '{name}' (known: {})",
                    providers().map(|provider| provider.name()).join(", ")
                )
            })?;
        let access = access(provider).map_err(|error| format!("video provider {name}: {error}"))?;
        if !provider.supports(operation, &access) {
            return Err(format!(
                "video provider {name} cannot {} a video",
                operation.as_str()
            ));
        }
        return Ok((provider, access));
    }
    providers()
        .into_iter()
        .find_map(|provider| {
            access(provider)
                .ok()
                .filter(|access| provider.supports(operation, access))
                .map(|access| (provider, access))
        })
        .ok_or_else(|| {
            let able: Vec<&str> = providers()
                .into_iter()
                .filter(|provider| operation == Operation::Generate || provider.name() == "xai")
                .flat_map(|provider| provider.key_envs().iter().copied())
                .collect();
            format!(
                "no video provider that can {} a video has a key: set one of {}",
                operation.as_str(),
                able.join(", ")
            )
        })
}

/// xAI: `/videos/generations`, `/videos/edits`, `/videos/extensions`, then
/// poll `/videos/<request_id>`.
struct Xai;

#[async_trait::async_trait]
impl VideoProvider for Xai {
    fn name(&self) -> &'static str {
        "xai"
    }
    fn key_envs(&self) -> &'static [&'static str] {
        &["XAI_API_KEY"]
    }
    fn base(&self) -> &'static str {
        "https://api.x.ai/v1"
    }
    fn default_model(&self) -> &'static str {
        "grok-imagine-video"
    }
    fn default_image_model(&self) -> Option<&'static str> {
        Some("grok-imagine-video-1.5")
    }
    fn supports(&self, _operation: Operation, _access: &Access) -> bool {
        true
    }

    async fn run(
        &self,
        http: &dyn DriverHttp,
        operation: Operation,
        request: &VideoRequest,
        access: &Access,
    ) -> Result<Produced, String> {
        let mut body = json!({"model": request.model, "prompt": request.prompt});
        let endpoint = match operation {
            Operation::Generate => {
                body["aspect_ratio"] = json!(request.aspect_ratio.as_deref().unwrap_or("16:9"));
                body["resolution"] = json!(request.resolution.as_deref().unwrap_or("720p"));
                body["duration"] = json!(request.duration.unwrap_or(8));
                if let Some(image) = &request.image {
                    body["image"] = json!({"url": image});
                }
                "generations"
            }
            Operation::Edit | Operation::Extend => {
                let url = request.video_url.as_deref().unwrap_or_default();
                body["video"] = json!({"url": url});
                if operation == Operation::Extend {
                    body["duration"] = json!(request.duration.unwrap_or(6));
                    "extensions"
                } else {
                    "edits"
                }
            }
        };
        access.merge_options(&mut body, &[]);
        let submitted = send_json(
            http,
            HttpRequest::post_json(format!("{}/videos/{endpoint}", access.base), body)
                .bearer(&access.key)
                .header("x-idempotency-key", uuid::Uuid::new_v4().to_string())
                .timeout(SUBMIT_TIMEOUT),
        )
        .await?;
        let id = submitted["request_id"]
            .as_str()
            .ok_or("the provider returned no request id")?
            .to_string();
        let status_url = format!("{}/videos/{id}", access.base);
        let done = poll(
            http,
            access,
            || HttpRequest::get(&status_url).bearer(&access.key),
            |status| match status["status"]
                .as_str()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("done") => Job::Done,
                Some("failed" | "error" | "expired" | "cancelled") => {
                    Job::Failed(job_error(status))
                }
                _ => Job::Pending,
            },
        )
        .await?;
        let video = &done["video"];
        let url = video["file_output"]["public_url"]
            .as_str()
            .or_else(|| video["url"].as_str())
            .or_else(|| video.as_str())
            .ok_or("the finished job has no video URL")?;
        Ok(Produced {
            url: url.to_string(),
            authorized: false,
            job: Some(id),
        })
    }
}

/// fal.ai queue: the model id is the endpoint; image-to-video uses
/// `image_model`. Edit and extend work when `edit_endpoint` /
/// `extend_endpoint` options name a video-to-video endpoint.
struct Fal;

#[async_trait::async_trait]
impl VideoProvider for Fal {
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
        "fal-ai/pixverse/v6/text-to-video"
    }
    fn default_image_model(&self) -> Option<&'static str> {
        Some("fal-ai/pixverse/v6/image-to-video")
    }
    fn supports(&self, operation: Operation, access: &Access) -> bool {
        match operation {
            Operation::Generate => true,
            Operation::Edit => access.option("edit_endpoint").is_some(),
            Operation::Extend => access.option("extend_endpoint").is_some(),
        }
    }

    async fn run(
        &self,
        http: &dyn DriverHttp,
        operation: Operation,
        request: &VideoRequest,
        access: &Access,
    ) -> Result<Produced, String> {
        let mut body = json!({"prompt": request.prompt});
        let set = |body: &mut Value, name: &str, value: Option<Value>| {
            if let Some(value) = value {
                body[name] = value;
            }
        };
        set(
            &mut body,
            "duration",
            request.duration.map(|secs| json!(secs.to_string())),
        );
        set(
            &mut body,
            "aspect_ratio",
            request.aspect_ratio.clone().map(Value::from),
        );
        set(
            &mut body,
            "resolution",
            request.resolution.clone().map(Value::from),
        );
        set(
            &mut body,
            "negative_prompt",
            request.negative_prompt.clone().map(Value::from),
        );
        set(&mut body, "seed", request.seed.map(Value::from));
        set(&mut body, "generate_audio", request.audio.map(Value::from));
        let endpoint = match operation {
            Operation::Generate => {
                if let Some(image) = &request.image {
                    let key = access.option("image_param").unwrap_or("image_url");
                    body[key] = json!(image);
                }
                request.model.clone()
            }
            Operation::Edit | Operation::Extend => {
                body["video_url"] = json!(request.video_url);
                let option = if operation == Operation::Edit {
                    "edit_endpoint"
                } else {
                    "extend_endpoint"
                };
                access
                    .option(option)
                    .ok_or_else(|| format!("set [media.video.providers.fal] options.{option}"))?
                    .to_string()
            }
        };
        access.merge_options(
            &mut body,
            &["edit_endpoint", "extend_endpoint", "image_param"],
        );
        let result = fal_run(http, access, &endpoint, body).await?;
        let url = result["video"]["url"]
            .as_str()
            .or_else(|| result["video"].as_str())
            .or_else(|| result["videos"][0]["url"].as_str())
            .ok_or("the provider returned no video")?;
        Ok(Produced {
            url: url.to_string(),
            authorized: false,
            job: None,
        })
    }
}

/// The OpenAI-style video job API (`POST /videos`, `GET /videos/<id>`,
/// `GET /videos/<id>/content`), shared by OpenAI, DeepInfra and OpenRouter.
struct JobApi {
    name: &'static str,
    key_envs: &'static [&'static str],
    base: &'static str,
    model: &'static str,
    /// OpenRouter's body shape (`duration`, `frame_images`) instead of
    /// OpenAI's (`seconds`, `size`, `input_reference`).
    openrouter: bool,
}

const OPENAI: JobApi = JobApi {
    name: "openai",
    key_envs: &["OPENAI_API_KEY"],
    base: "https://api.openai.com/v1",
    model: "sora-2",
    openrouter: false,
};

const DEEPINFRA: JobApi = JobApi {
    name: "deepinfra",
    key_envs: &["DEEPINFRA_API_KEY"],
    base: "https://api.deepinfra.com/v1/openai",
    model: "Wan-AI/Wan2.2-T2V-A14B",
    openrouter: false,
};

const OPENROUTER: JobApi = JobApi {
    name: "openrouter",
    key_envs: &["OPENROUTER_API_KEY"],
    base: "https://openrouter.ai/api/v1",
    model: "google/veo-3.1",
    openrouter: true,
};

/// `WxH` for a resolution and aspect ratio (OpenAI's `size`).
fn size_of(resolution: Option<&str>, ratio: Option<&str>) -> Option<String> {
    let short = match resolution? {
        "480p" => 480,
        "720p" => 720,
        "1080p" => 1080,
        other => return Some(other.to_string()),
    };
    let long = short * 16 / 9;
    Some(match ratio.unwrap_or("16:9") {
        "9:16" => format!("{short}x{long}"),
        "1:1" => format!("{short}x{short}"),
        _ => format!("{long}x{short}"),
    })
}

#[async_trait::async_trait]
impl VideoProvider for JobApi {
    fn name(&self) -> &'static str {
        self.name
    }
    fn key_envs(&self) -> &'static [&'static str] {
        self.key_envs
    }
    fn base(&self) -> &'static str {
        self.base
    }
    fn default_model(&self) -> &'static str {
        self.model
    }

    async fn run(
        &self,
        http: &dyn DriverHttp,
        _operation: Operation,
        request: &VideoRequest,
        access: &Access,
    ) -> Result<Produced, String> {
        let mut body = json!({"model": request.model, "prompt": request.prompt});
        if self.openrouter {
            if let Some(duration) = request.duration {
                body["duration"] = json!(duration);
            }
            if let Some(ratio) = &request.aspect_ratio {
                body["aspect_ratio"] = json!(ratio);
            }
            if let Some(resolution) = &request.resolution {
                body["resolution"] = json!(resolution);
            }
            if let Some(audio) = request.audio {
                body["generate_audio"] = json!(audio);
            }
            if let Some(image) = &request.image {
                body["frame_images"] = json!([{
                    "type": "image_url",
                    "image_url": {"url": image},
                    "frame_type": "first_frame"
                }]);
            }
        } else {
            if let Some(duration) = request.duration {
                body["seconds"] = json!(duration.to_string());
            }
            if let Some(size) = size_of(
                request.resolution.as_deref(),
                request.aspect_ratio.as_deref(),
            ) {
                body["size"] = json!(size);
            }
            if let Some(image) = &request.image {
                body["input_reference"] = json!({"image_url": image});
            }
        }
        if let Some(negative) = &request.negative_prompt {
            body["negative_prompt"] = json!(negative);
        }
        if let Some(seed) = request.seed {
            body["seed"] = json!(seed);
        }
        access.merge_options(&mut body, &[]);
        let submitted = send_json(
            http,
            HttpRequest::post_json(format!("{}/videos", access.base), body)
                .bearer(&access.key)
                .timeout(SUBMIT_TIMEOUT),
        )
        .await?;
        let id = submitted["id"]
            .as_str()
            .ok_or("the provider returned no job id")?
            .to_string();
        let status_url = format!("{}/videos/{id}", access.base);
        let done = poll(
            http,
            access,
            || HttpRequest::get(&status_url).bearer(&access.key),
            |status| match status["status"]
                .as_str()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("completed" | "succeeded" | "success") => Job::Done,
                Some("failed" | "error" | "cancelled" | "canceled" | "expired") => {
                    Job::Failed(job_error(status))
                }
                _ => Job::Pending,
            },
        )
        .await?;
        // Results are fetched from the configured base only; a URL the job
        // names elsewhere is used without the key.
        let named = done["url"]
            .as_str()
            .or_else(|| done["video_url"].as_str())
            .filter(|url| !url.starts_with(&format!("{}/", access.base)));
        Ok(match named {
            Some(url) => Produced {
                url: url.to_string(),
                authorized: false,
                job: Some(id),
            },
            None => Produced {
                url: format!("{status_url}/content"),
                authorized: true,
                job: Some(id),
            },
        })
    }
}

/// A video tool: `video_generate`, `video_edit` or `video_extend`.
pub(super) async fn run(
    operation: Operation,
    arguments: &Value,
    context: &DriverContext,
) -> Result<Value, String> {
    let settings = &context.settings.media.video;
    let prompt = required_str(arguments, "prompt")?;
    let (provider, access) = select(settings, optional_str(arguments, "provider"), operation)?;
    let video_url = match operation {
        Operation::Generate => None,
        Operation::Edit | Operation::Extend => {
            let url = required_str(arguments, "video_url")?;
            if !is_remote(url) {
                return Err("`video_url` must be an http(s) URL the provider can fetch".into());
            }
            Some(url.to_string())
        }
    };
    let image = match optional_str(arguments, "image") {
        Some(source) => Some(image_reference(context, source, true).await?),
        None => None,
    };
    let overrides = settings.providers.get(provider.name());
    let model = optional_str(arguments, "model")
        .map(str::to_string)
        .or_else(|| {
            image.as_ref().and_then(|_| {
                overrides
                    .and_then(|overrides| overrides.image_model.clone())
                    .or_else(|| provider.default_image_model().map(str::to_string))
            })
        })
        .or_else(|| overrides.and_then(|overrides| overrides.model.clone()))
        .or_else(|| settings.model.clone())
        .unwrap_or_else(|| provider.default_model().to_string());
    let text = |argument: &str, configured: &Option<String>| {
        optional_str(arguments, argument)
            .map(str::to_string)
            .or_else(|| configured.clone())
    };
    let request = VideoRequest {
        prompt: prompt.to_string(),
        model,
        image,
        video_url,
        duration: arguments["duration"]
            .as_u64()
            .and_then(|secs| u32::try_from(secs).ok())
            .or(if operation == Operation::Generate {
                settings.duration_secs
            } else {
                None
            }),
        aspect_ratio: text("aspect_ratio", &settings.aspect_ratio),
        resolution: text("resolution", &settings.resolution),
        negative_prompt: optional_str(arguments, "negative_prompt").map(str::to_string),
        seed: arguments["seed"].as_u64(),
        audio: arguments["audio"].as_bool(),
    };
    let produced = provider
        .run(context.http.as_ref(), operation, &request, &access)
        .await
        .map_err(|error| format!("video provider {}: {error}", provider.name()))?;

    let mut result = json!({
        "provider": provider.name(),
        "model": request.model,
        "operation": operation.as_str(),
        "prompt": request.prompt,
        "job": produced.job,
    });
    if !produced.authorized {
        result["url"] = json!(produced.url);
    }
    if !settings.download.unwrap_or(true) {
        result["media"] = json!({"kind": "video", "paths": []});
        return Ok(result);
    }
    let bearer = (produced.authorized && produced.url.starts_with(&format!("{}/", access.base)))
        .then_some(access.key.as_str());
    let fetched = download(
        context.http.as_ref(),
        &produced.url,
        bearer,
        settings
            .max_download_bytes
            .unwrap_or(DEFAULT_MAX_DOWNLOAD_BYTES),
        Duration::from_secs(600),
    )
    .await;
    let (bytes, content_type) = match fetched {
        Ok(fetched) => fetched,
        Err(error) => {
            result["download_error"] = json!(error);
            result["media"] = json!({"kind": "video", "paths": []});
            return Ok(result);
        }
    };
    let extension = extension(
        content_type.as_deref(),
        (!produced.authorized).then_some(produced.url.as_str()),
        "mp4",
    );
    let target = output_target(
        optional_str(arguments, "output_path"),
        settings.output_dir.as_deref(),
        0,
        &extension,
    );
    let path = context
        .save_output("videos", &extension, target.as_deref(), &bytes)
        .await?;
    result["path"] = json!(path);
    result["bytes"] = json!(bytes.len());
    result["media"] = json!({"kind": "video", "paths": [path]});
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{key_env, png, Script};
    use super::super::{MediaSettings, ProviderSettings};
    use super::*;
    use crate::drivers::DriverSettings;
    use std::sync::Arc;

    /// The JSON body of the first request whose URL contains `fragment`.
    fn first_body(script: &Script, fragment: &str) -> Value {
        match &script.requests(fragment)[0].body {
            crate::drivers::Body::Json(body) => body.clone(),
            other => panic!("not a JSON body: {other:?}"),
        }
    }

    fn settings(provider: &str, key: &str) -> VideoSettings {
        let mut settings = VideoSettings {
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

    fn context(video: VideoSettings, script: &Arc<Script>) -> (DriverContext, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let context = DriverContext::operator(Arc::new(DriverSettings {
            media: MediaSettings {
                video,
                ..Default::default()
            },
            data_dir: directory.path().to_path_buf(),
            ..Default::default()
        }))
        .with_http(script.clone());
        (context, directory)
    }

    #[tokio::test]
    async fn xai_generates_from_an_image_polls_and_saves() {
        let script = Script::new();
        script.reply(
            "api.x.ai/v1/videos/generations",
            200,
            json!({"request_id": "r1"}),
        );
        script.reply("api.x.ai/v1/videos/r1", 200, json!({"status": "pending"}));
        script.reply(
            "api.x.ai/v1/videos/r1",
            200,
            json!({"status": "done", "video": {"url": "https://cdn.x.ai/v.mp4"}}),
        );
        script.raw("cdn.x.ai", 200, "video/mp4", b"mp4data".to_vec());
        let (context, directory) = context(settings("xai", "xk-1"), &script);
        let image = directory.path().join("first.png");
        std::fs::write(&image, png()).unwrap();
        let output = directory.path().join("out.mp4");
        let result = run(
            Operation::Generate,
            &json!({"prompt": "a kite", "image": image.to_string_lossy(), "duration": 5,
                    "output_path": output.to_string_lossy()}),
            &context,
        )
        .await
        .unwrap();
        assert_eq!(result["model"], "grok-imagine-video-1.5");
        assert_eq!(std::fs::read(&output).unwrap(), b"mp4data");
        let body = script.json_body("videos/generations");
        assert_eq!(
            (body["duration"].as_u64(), body["resolution"].as_str()),
            (Some(5), Some("720p"))
        );
        assert!(body["image"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
        let cdn = &script.requests("cdn.x.ai")[0];
        assert!(Script::header(cdn, "authorization").is_none());
    }

    #[tokio::test]
    async fn xai_edits_and_extends_a_url() {
        for (operation, endpoint) in [
            (Operation::Edit, "videos/edits"),
            (Operation::Extend, "videos/extensions"),
        ] {
            let script = Script::new();
            script.reply(endpoint, 200, json!({"request_id": "r2"}));
            script.reply(
                "videos/r2",
                200,
                json!({"status": "done", "video": {"url": "https://cdn.x.ai/e.mp4"}}),
            );
            script.raw("cdn.x.ai", 200, "video/mp4", b"e".to_vec());
            let (context, _directory) = context(settings("xai", "xk-2"), &script);
            let result = run(
                operation,
                &json!({"prompt": "make it night", "video_url": "https://cdn.x.ai/in.mp4"}),
                &context,
            )
            .await
            .unwrap();
            assert_eq!(result["operation"], operation.as_str());
            let body = script.json_body(endpoint);
            assert_eq!(body["video"]["url"], "https://cdn.x.ai/in.mp4");
            assert_eq!(
                body.get("duration").is_some(),
                operation == Operation::Extend
            );
        }
        let script = Script::new();
        let (context, _directory) = context(settings("xai", "xk-3"), &script);
        let error = run(
            Operation::Edit,
            &json!({"prompt": "x", "video_url": "local.mp4"}),
            &context,
        )
        .await
        .unwrap_err();
        assert!(error.contains("http(s)"), "{error}");
    }

    #[tokio::test]
    async fn fal_runs_the_queue_and_needs_an_endpoint_to_edit() {
        let script = Script::new();
        script.reply(
            "queue.fal.run/fal-ai/pixverse/v6/text-to-video",
            200,
            json!({"request_id": "f1"}),
        );
        script.reply("requests/f1/status", 200, json!({"status": "COMPLETED"}));
        script.reply(
            "requests/f1",
            200,
            json!({"video": {"url": "https://v3.fal.media/f.mp4"}}),
        );
        script.raw("fal.media", 200, "video/mp4", b"f".to_vec());
        let (context, _directory) = context(settings("fal", "fk-1"), &script);
        let result = run(
            Operation::Generate,
            &json!({"prompt": "waves", "duration": 5, "negative_prompt": "blur", "seed": 7}),
            &context,
        )
        .await
        .unwrap();
        assert_eq!(result["url"], "https://v3.fal.media/f.mp4");
        let submit = &script.requests("text-to-video")[0];
        assert_eq!(
            Script::header(submit, "authorization").as_deref(),
            Some("Key fk-1")
        );
        let body = script.json_body("pixverse/v6/text-to-video");
        assert_eq!(
            (body["duration"].as_str(), body["seed"].as_u64()),
            (Some("5"), Some(7))
        );

        let error = select(&settings("fal", "fk-2"), None, Operation::Edit)
            .err()
            .unwrap();
        assert!(error.contains("cannot edit"), "{error}");
        let mut with_edit = settings("fal", "fk-3");
        with_edit
            .providers
            .get_mut("fal")
            .unwrap()
            .options
            .insert("edit_endpoint".into(), json!("fal-ai/v2v/edit"));
        assert!(select(&with_edit, None, Operation::Edit).is_ok());
    }

    #[tokio::test]
    async fn openrouter_sends_frames_and_downloads_content_with_the_key() {
        let script = Script::new();
        script.reply("openrouter.ai/api/v1/videos", 200, json!({"id": "o1"}));
        script.reply("videos/o1", 200, json!({"status": "in_progress"}));
        script.reply("videos/o1", 200, json!({"status": "completed"}));
        script.raw("videos/o1/content", 200, "video/mp4", b"o".to_vec());
        let (context, _directory) = context(settings("openrouter", "ok-1"), &script);
        let result = run(
            Operation::Generate,
            &json!({"prompt": "city", "image": "https://img.example/a.png", "aspect_ratio": "9:16"}),
            &context,
        )
        .await
        .unwrap();
        assert!(result.get("url").is_none());
        assert_eq!(result["bytes"], 1);
        let body = first_body(&script, "api/v1/videos");
        assert_eq!(
            body["frame_images"][0]["image_url"]["url"],
            "https://img.example/a.png"
        );
        assert_eq!(body["aspect_ratio"], "9:16");
        let content = &script.requests("/content")[0];
        assert_eq!(
            Script::header(content, "authorization").as_deref(),
            Some("Bearer ok-1")
        );
    }

    #[tokio::test]
    async fn deepinfra_and_openai_use_seconds_and_size() {
        for (name, base) in [
            ("deepinfra", "api.deepinfra.com/v1/openai"),
            ("openai", "api.openai.com/v1"),
        ] {
            let script = Script::new();
            script.reply(&format!("{base}/videos"), 200, json!({"id": "d1"}));
            script.reply(
                "videos/d1",
                200,
                json!({"status": "failed", "error": {"message": "policy"}}),
            );
            let (context, _directory) = context(settings(name, "dk"), &script);
            let error = run(
                Operation::Generate,
                &json!({"prompt": "x", "duration": 4, "resolution": "720p", "aspect_ratio": "9:16"}),
                &context,
            )
            .await
            .unwrap_err();
            assert!(error.contains("policy") && error.contains(name), "{error}");
            let body = first_body(&script, &format!("{base}/videos"));
            assert_eq!(
                (body["seconds"].as_str(), body["size"].as_str()),
                (Some("4"), Some("720x1280"))
            );
        }
    }

    #[tokio::test]
    async fn selection_is_explicit_then_automatic() {
        let error = select(
            &VideoSettings {
                provider: Some("nope".into()),
                ..Default::default()
            },
            None,
            Operation::Generate,
        )
        .err()
        .unwrap();
        assert!(error.contains("unknown video provider"), "{error}");
        let mut configured = settings("deepinfra", "dk-9");
        configured.provider = None;
        // Another provider's key may be in the environment; an explicit
        // name always wins.
        let (provider, access) =
            select(&configured, Some("deepinfra"), Operation::Generate).unwrap();
        assert_eq!(
            (provider.name(), access.key.as_str()),
            ("deepinfra", "dk-9")
        );
        assert!(select(&configured, Some("deepinfra"), Operation::Extend).is_err());
    }

    #[test]
    fn sizes_follow_resolution_and_ratio() {
        assert_eq!(size_of(Some("720p"), None).unwrap(), "1280x720");
        assert_eq!(size_of(Some("1080p"), Some("1:1")).unwrap(), "1080x1080");
        assert_eq!(size_of(Some("1024x576"), None).unwrap(), "1024x576");
        assert!(size_of(None, Some("16:9")).is_none());
    }
}
