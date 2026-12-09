//! Vision support — send images to vision-capable LLMs.

use crate::connector::{ImagePart, StandardMessage};

/// Encode an image file as a base64 data URL for vision models.
pub fn image_to_data_url(path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Can't read image: {}", e))?;
    let mime = if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".jpg") || path.ends_with(".jpeg") {
        "image/jpeg"
    } else if path.ends_with(".gif") {
        "image/gif"
    } else if path.ends_with(".webp") {
        "image/webp"
    } else {
        "image/png"
    };
    let b64 = base64_encode(&bytes);
    Ok(format!("data:{};base64,{}", mime, b64))
}

/// Create a vision message with text + image.
pub fn vision_message(text: &str, image_path: &str) -> Result<serde_json::Value, String> {
    let data_url = image_to_data_url(image_path)?;
    Ok(serde_json::json!({
        "role": "user",
        "content": [
            {"type": "text", "text": text},
            {"type": "image_url", "image_url": {"url": data_url}}
        ]
    }))
}

/// Create a vision message from raw bytes.
pub fn vision_message_from_bytes(text: &str, bytes: &[u8], mime: &str) -> serde_json::Value {
    let b64 = base64_encode(bytes);
    serde_json::json!({
        "role": "user",
        "content": [
            {"type": "text", "text": text},
            {"type": "image_url", "image_url": {"url": format!("data:{};base64,{}", mime, b64)}}
        ]
    })
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::new();
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        output.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        output.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            output.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

/// Most images sent with one request. Older images are replaced by a note.
pub const MAX_IMAGES_PER_REQUEST: usize = 4;
/// Largest image the store accepts and the connector sends.
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
/// Media types an attachment may have.
pub const IMAGE_MEDIA_TYPES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif"];
/// Prompt tokens the estimate charges for each image a request can carry.
/// Providers bill an image by tiles or patches of its downscaled area, not
/// by its bytes; this is a fixed upper charge above what a full-screen
/// screenshot costs at the high-detail settings of the vision adapters.
pub const IMAGE_PROMPT_TOKENS: u32 = 5_000;

/// Largest image accepted for shrinking when none is configured (64 MiB).
pub const MAX_SOURCE_IMAGE_BYTES: usize = 64 * 1024 * 1024;

/// The operator's image limits (`[media.vision]` of `config.toml`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisionLimits {
    /// How many of the newest images one request re-sends; `0` is all.
    pub replay_images: usize,
    /// Largest image sent to a model.
    pub max_image_bytes: usize,
    /// Downscale an image above `max_image_bytes` instead of refusing it.
    pub auto_shrink: bool,
    /// Largest image accepted for shrinking.
    pub max_source_bytes: usize,
    /// Program that resizes what the built-in PNG downscale cannot: argv
    /// with `{input}`, `{output}` and `{max_bytes}` placeholders. Empty: such
    /// images are refused.
    pub resize_command: Vec<String>,
    /// Longest the resize program may run.
    pub resize_timeout_secs: u64,
    /// How many images a user may attach to one turn; `0` is no limit.
    pub max_images_per_turn: usize,
    /// How often the analysis tools may send the same image in one agent's
    /// lifetime; `0` is no limit.
    pub max_calls_per_image: usize,
}

impl Default for VisionLimits {
    fn default() -> Self {
        Self {
            replay_images: MAX_IMAGES_PER_REQUEST,
            max_image_bytes: MAX_IMAGE_BYTES,
            auto_shrink: true,
            max_source_bytes: MAX_SOURCE_IMAGE_BYTES,
            resize_command: Vec::new(),
            resize_timeout_secs: 60,
            max_images_per_turn: MAX_IMAGES_PER_REQUEST,
            max_calls_per_image: 0,
        }
    }
}

impl VisionLimits {
    /// Whether the image at `position` of `total` (oldest first) is re-sent.
    fn replays(&self, position: usize, total: usize) -> bool {
        self.replay_images == 0 || total - position <= self.replay_images
    }

    /// Largest image accepted at the boundary (before any shrinking).
    pub fn source_cap(&self) -> usize {
        if self.auto_shrink {
            self.max_source_bytes.max(self.max_image_bytes)
        } else {
            self.max_image_bytes
        }
    }
}

static LIMITS: std::sync::RwLock<Option<std::sync::Arc<VisionLimits>>> =
    std::sync::RwLock::new(None);

/// Install the operator's limits for this process.
pub fn configure(limits: VisionLimits) {
    *LIMITS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::sync::Arc::new(limits));
}

/// The limits in force: the configured ones, else the defaults.
pub fn limits() -> std::sync::Arc<VisionLimits> {
    LIMITS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

/// `bytes` as a size a person reads.
fn size_label(bytes: usize) -> String {
    const MIB: usize = 1024 * 1024;
    if bytes >= MIB && bytes.is_multiple_of(MIB) {
        format!("{} MiB", bytes / MIB)
    } else {
        format!("{bytes} bytes")
    }
}

/// `bytes` within `limits.max_image_bytes`: unchanged when they fit, else
/// downscaled (PNG by the built-in box filter, other types by the operator's
/// resize program) or refused with the reason.
pub fn fit_image(
    media_type: &str,
    bytes: Vec<u8>,
    limits: &VisionLimits,
) -> Result<Vec<u8>, String> {
    let cap = limits.max_image_bytes;
    if bytes.is_empty() {
        return Err(format!("image is empty or larger than {}", size_label(cap)));
    }
    if bytes.len() <= cap {
        return Ok(bytes);
    }
    if !limits.auto_shrink || bytes.len() > limits.source_cap() {
        return Err(format!(
            "image is empty or larger than {}",
            size_label(limits.source_cap())
        ));
    }
    let shrunk = if media_type == "image/png" && limits.resize_command.is_empty() {
        shrink_png(&bytes, cap)
    } else if limits.resize_command.is_empty() {
        Err(format!(
            "only PNG images are shrunk automatically; set [media.vision] resize_command for {media_type}"
        ))
    } else {
        resize_with_command(media_type, &bytes, limits)
    };
    shrunk.map_err(|reason| {
        format!(
            "image is larger than {} and could not be shrunk: {reason}",
            size_label(cap)
        )
    })
}

/// Downscale a PNG by whole factors (box filter) until it encodes within
/// `cap` bytes. Palette and 16-bit images come out as 8-bit samples.
pub fn shrink_png(bytes: &[u8], cap: usize) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("not a readable PNG ({error})"))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "the PNG is too large to decode".to_string())?;
    let mut pixels = vec![0; size];
    let info = reader
        .next_frame(&mut pixels)
        .map_err(|error| format!("not a readable PNG ({error})"))?;
    let (width, height) = (info.width as usize, info.height as usize);
    let channels = info.color_type.samples();
    // Encoded size falls roughly with the pixel count.
    let mut factor = 2_usize;
    while factor * factor * cap < bytes.len() {
        factor += 1;
    }
    loop {
        let (small_width, small_height) = (width / factor, height / factor);
        if small_width == 0 || small_height == 0 {
            return Err("the PNG does not fit at any size".into());
        }
        let mut small = Vec::with_capacity(small_width * small_height * channels);
        for y in 0..small_height {
            for x in 0..small_width {
                for channel in 0..channels {
                    let mut sum = 0_usize;
                    for row in 0..factor {
                        let start = (y * factor + row) * info.line_size + x * factor * channels;
                        for column in 0..factor {
                            sum += usize::from(pixels[start + column * channels + channel]);
                        }
                    }
                    small.push((sum / (factor * factor)) as u8);
                }
            }
        }
        let mut encoded = Vec::new();
        {
            let mut encoder =
                png::Encoder::new(&mut encoded, small_width as u32, small_height as u32);
            encoder.set_color(info.color_type);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|error| format!("PNG encoding failed ({error})"))?;
            writer
                .write_image_data(&small)
                .map_err(|error| format!("PNG encoding failed ({error})"))?;
        }
        if encoded.len() <= cap {
            return Ok(encoded);
        }
        factor += 1;
    }
}

/// Run the operator's resize program on `bytes`. It runs as the kernel's
/// user, outside any agent sandbox, with no shell.
fn resize_with_command(
    media_type: &str,
    bytes: &[u8],
    limits: &VisionLimits,
) -> Result<Vec<u8>, String> {
    let extension = media_type.rsplit('/').next().unwrap_or("img");
    let stem = std::env::temp_dir().join(format!("starlings-resize-{}", uuid::Uuid::new_v4()));
    let input = stem.with_extension(format!("in.{extension}"));
    let output = stem.with_extension(format!("out.{extension}"));
    let cleanup = || {
        let _ = std::fs::remove_file(&input);
        let _ = std::fs::remove_file(&output);
    };
    std::fs::write(&input, bytes).map_err(|_| "the image could not be staged".to_string())?;
    let argv: Vec<String> = limits
        .resize_command
        .iter()
        .map(|argument| {
            argument
                .replace("{input}", &input.to_string_lossy())
                .replace("{output}", &output.to_string_lossy())
                .replace("{max_bytes}", &limits.max_image_bytes.to_string())
        })
        .collect();
    let run = || -> Result<Vec<u8>, String> {
        let mut child = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|error| format!("resize_command '{}' did not start ({error})", argv[0]))?;
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_secs(limits.resize_timeout_secs.max(1));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("resize_command timed out".into());
                }
            }
        };
        if !status.success() {
            return Err(format!("resize_command exited with {status}"));
        }
        let resized =
            std::fs::read(&output).map_err(|_| "resize_command wrote no output".to_string())?;
        if resized.is_empty() || resized.len() > limits.max_image_bytes {
            return Err("resize_command output is empty or still too large".into());
        }
        if sniff(&resized) != Some(media_type) {
            return Err(format!("resize_command output is not {media_type}"));
        }
        Ok(resized)
    };
    let result = run();
    cleanup();
    result
}

/// Prompt tokens the images of `messages` add to a request: the newest
/// [`VisionLimits::replay_images`] at [`IMAGE_PROMPT_TOKENS`] each. Older
/// ones are sent as a short note that the serialised reference already covers.
pub fn prompt_tokens(messages: &[StandardMessage]) -> u32 {
    let images: usize = messages
        .iter()
        .map(|message| message.attachments.len())
        .sum();
    let replay = limits().replay_images;
    u32::try_from(if replay == 0 {
        images
    } else {
        images.min(replay)
    })
    .unwrap_or(u32::MAX)
    .saturating_mul(IMAGE_PROMPT_TOKENS)
}

/// The declared media type whose signature `bytes` start with.
pub(crate) fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// An image a user sent with a turn, checked at the trust boundary: a
/// declared media type, bytes that carry that type's signature, and a size
/// within [`VisionLimits::max_image_bytes`] (a larger image is downscaled
/// when [`VisionLimits::auto_shrink`] is on).
#[derive(Clone, PartialEq, Eq)]
pub struct ImageInput {
    media_type: String,
    bytes: Vec<u8>,
}

impl ImageInput {
    /// Check raw bytes against the limits in force.
    pub fn new(media_type: &str, bytes: Vec<u8>) -> Result<Self, String> {
        Self::with_limits(media_type, bytes, &limits())
    }

    /// Check raw bytes against `limits`.
    pub fn with_limits(
        media_type: &str,
        bytes: Vec<u8>,
        limits: &VisionLimits,
    ) -> Result<Self, String> {
        if !IMAGE_MEDIA_TYPES.contains(&media_type) {
            return Err(format!(
                "image media type '{}' is not one of {}",
                crate::browser::outline::bounded_label(media_type, 60),
                IMAGE_MEDIA_TYPES.join(", ")
            ));
        }
        if bytes.is_empty() || bytes.len() > limits.source_cap() {
            return Err(format!(
                "image is empty or larger than {}",
                size_label(limits.source_cap())
            ));
        }
        if sniff(&bytes) != Some(media_type) {
            return Err(format!("image bytes are not {media_type}"));
        }
        let bytes = fit_image(media_type, bytes, limits)?;
        Ok(Self {
            media_type: media_type.to_string(),
            bytes,
        })
    }

    /// Check standard (padded) base64 bytes.
    pub fn decode(media_type: &str, data: &str) -> Result<Self, String> {
        use base64::Engine as _;
        let limits = limits();
        if data.len() > limits.source_cap().div_ceil(3).saturating_mul(4) {
            return Err(format!(
                "image is larger than {}",
                size_label(limits.source_cap())
            ));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "image data is not valid base64".to_string())?;
        Self::with_limits(media_type, bytes, &limits)
    }

    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl std::fmt::Debug for ImageInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ImageInput")
            .field("media_type", &self.media_type)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

/// Owner and digest of a stored image.
type BlobKey = (crate::AgentId, String);
/// Media type and bytes of a stored image.
type Blob = (String, std::sync::Arc<Vec<u8>>);

/// Digest-addressed image blobs, kept per agent.
///
/// A message carries `sha256:<hex>` references ([`ImagePart::data_ref`]);
/// the bytes live here — under `<data dir>/attachments/<agent>/<hex>` when
/// the kernel has a data directory, and in memory otherwise — so a persisted
/// conversation stores a reference, not megabytes of base64. A blob belongs
/// to the agent that produced it: [`owns`](Self::owns) is what lets the
/// executor attach a reference a tool result names, and refuses a reference
/// to another agent's image.
///
/// [`put`](Self::put) stores an image as captured (a screenshot's pixels are
/// what the model's coordinates refer to) and refuses one above
/// [`VisionLimits::max_image_bytes`]; [`put_fitted`](Self::put_fitted)
/// downscales such an image first ([`fit_image`]).
pub struct AttachmentStore {
    root: Option<std::path::PathBuf>,
    memory: dashmap::DashMap<BlobKey, Blob>,
    media_types: dashmap::DashMap<String, String>,
}

impl AttachmentStore {
    /// A store that keeps blobs in memory only.
    pub fn in_memory() -> Self {
        Self {
            root: None,
            memory: dashmap::DashMap::new(),
            media_types: dashmap::DashMap::new(),
        }
    }

    /// A store that persists blobs under `root`.
    pub fn at(root: impl Into<std::path::PathBuf>) -> Self {
        Self {
            root: Some(root.into()),
            memory: dashmap::DashMap::new(),
            media_types: dashmap::DashMap::new(),
        }
    }

    fn hex(data_ref: &str) -> Option<&str> {
        let hex = data_ref.strip_prefix("sha256:")?;
        (hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hex)
    }

    fn path(&self, agent: crate::AgentId, hex: &str) -> Option<std::path::PathBuf> {
        Some(self.root.as_ref()?.join(agent.to_string()).join(hex))
    }

    /// Store `bytes` for `agent` and return the reference to attach.
    pub fn put(
        &self,
        agent: crate::AgentId,
        media_type: &str,
        bytes: &[u8],
    ) -> Result<ImagePart, String> {
        if !IMAGE_MEDIA_TYPES.contains(&media_type) {
            return Err("unsupported image media type".into());
        }
        let cap = limits().max_image_bytes;
        if bytes.is_empty() || bytes.len() > cap {
            return Err(format!("image is empty or larger than {}", size_label(cap)));
        }
        let data_ref = crate::resources::opaque_identity(bytes);
        let hex = Self::hex(&data_ref).ok_or_else(|| "image digest is invalid".to_string())?;
        match self.path(agent, hex) {
            Some(path) => {
                let directory = path
                    .parent()
                    .ok_or_else(|| "attachment path is invalid".to_string())?;
                std::fs::create_dir_all(directory)
                    .and_then(|()| std::fs::write(&path, bytes))
                    .map_err(|_| "the image could not be stored".to_string())?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::write(path.with_extension("type"), media_type);
            }
            None => {
                self.memory.insert(
                    (agent, hex.to_string()),
                    (media_type.to_string(), std::sync::Arc::new(bytes.to_vec())),
                );
            }
        }
        self.media_types
            .insert(hex.to_string(), media_type.to_string());
        Ok(ImagePart::reference(media_type, data_ref))
    }

    /// Store `bytes` for `agent`, downscaled first when they are above the
    /// byte limit and `limits` allow it.
    pub fn put_fitted(
        &self,
        agent: crate::AgentId,
        media_type: &str,
        bytes: Vec<u8>,
        limits: &VisionLimits,
    ) -> Result<ImagePart, String> {
        if !IMAGE_MEDIA_TYPES.contains(&media_type) {
            return Err("unsupported image media type".into());
        }
        let bytes = fit_image(media_type, bytes, limits)?;
        self.put(agent, media_type, &bytes)
    }

    /// Whether `agent` owns the blob `data_ref` names.
    pub fn owns(&self, agent: crate::AgentId, data_ref: &str) -> bool {
        let Some(hex) = Self::hex(data_ref) else {
            return false;
        };
        self.memory.contains_key(&(agent, hex.to_string()))
            || self.path(agent, hex).is_some_and(|path| path.is_file())
    }

    /// The bytes `data_ref` names, whichever agent stored them. Only the
    /// connector calls this, for references the executor already attached.
    pub fn resolve(&self, data_ref: &str) -> Option<Vec<u8>> {
        let hex = Self::hex(data_ref)?;
        if let Some(entry) = self.memory.iter().find(|entry| entry.key().1 == hex) {
            return Some(entry.value().1.as_ref().clone());
        }
        let root = self.root.as_ref()?;
        std::fs::read_dir(root).ok()?.flatten().find_map(|agent| {
            let bytes = std::fs::read(agent.path().join(hex)).ok()?;
            // The name is the digest; a file that no longer matches it is
            // not the image that was attached.
            (crate::resources::opaque_identity(&bytes) == data_ref
                && bytes.len() <= limits().max_image_bytes)
                .then_some(bytes)
        })
    }

    /// Remove every blob `agent` stored.
    pub fn remove_agent(&self, agent: crate::AgentId) {
        self.memory.retain(|key, _| key.0 != agent);
        if let Some(root) = &self.root {
            let _ = std::fs::remove_dir_all(root.join(agent.to_string()));
        }
    }
}

/// Make the attachments of `messages` ready for one request.
///
/// The images of the newest user message are what the user sent with this
/// turn: when the model has no vision, or one has an undeclared media type,
/// the request is refused with the reason and nothing is changed.
///
/// Otherwise, for a model that accepts images, the newest
/// [`VisionLimits::replay_images`] attachments get their bytes from `store`;
/// everything else — older images, missing or oversized blobs, and every
/// tool image when the model has no vision — is removed and named in a text
/// note appended to the message, so the model knows an image existed and was
/// not shown.
pub fn prepare_attachments(
    messages: &mut [StandardMessage],
    vision: bool,
    store: Option<&AttachmentStore>,
) -> Result<(), String> {
    prepare_attachments_with(messages, vision, store, &limits())
}

/// [`prepare_attachments`] with explicit limits.
pub fn prepare_attachments_with(
    messages: &mut [StandardMessage],
    vision: bool,
    store: Option<&AttachmentStore>,
    limits: &VisionLimits,
) -> Result<(), String> {
    if let Some(user) = messages.iter().rev().find(|message| message.role == "user") {
        if !user.attachments.is_empty() && !vision {
            return Err(format!(
                "the model does not accept images ({} sent with the user's message)",
                user.attachments.len()
            ));
        }
        if let Some(part) = user
            .attachments
            .iter()
            .find(|part| !IMAGE_MEDIA_TYPES.contains(&part.media_type.as_str()))
        {
            return Err(format!(
                "image media type '{}' is not one of {}",
                crate::browser::outline::bounded_label(&part.media_type, 60),
                IMAGE_MEDIA_TYPES.join(", ")
            ));
        }
    }
    let total: usize = messages
        .iter()
        .map(|message| message.attachments.len())
        .sum();
    let mut index = 0_usize;
    for message in messages.iter_mut() {
        let mut kept = Vec::new();
        let mut notes = Vec::new();
        for mut part in std::mem::take(&mut message.attachments) {
            let recent = limits.replays(index, total);
            index += 1;
            if !vision {
                notes.push(format!(
                    "[image {} omitted: the model does not accept images]",
                    part.data_ref
                ));
                continue;
            }
            if !recent {
                notes.push(format!(
                    "[image {} omitted: only the latest {} images are sent]",
                    part.data_ref, limits.replay_images
                ));
                continue;
            }
            let bytes = IMAGE_MEDIA_TYPES
                .contains(&part.media_type.as_str())
                .then(|| store.and_then(|store| store.resolve(&part.data_ref)))
                .flatten();
            match bytes {
                Some(bytes) => {
                    part.data = Some(base64_encode(&bytes).into());
                    kept.push(part);
                }
                None => notes.push(format!(
                    "[image {} omitted: it is no longer available]",
                    part.data_ref
                )),
            }
        }
        message.attachments = kept;
        for note in notes {
            if !message.content.is_empty() {
                message.content.push('\n');
            }
            message.content.push_str(&note);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> crate::AgentId {
        uuid::Uuid::new_v4()
    }

    #[test]
    fn blobs_are_digest_addressed_and_owned_by_their_agent() {
        for store in [
            AttachmentStore::in_memory(),
            AttachmentStore::at(
                std::env::temp_dir().join(format!("starlings-attach-{}", uuid::Uuid::new_v4())),
            ),
        ] {
            let (owner, other) = (agent(), agent());
            let part = store.put(owner, "image/png", b"png-bytes").unwrap();
            assert!(part.data_ref.starts_with("sha256:"));
            assert!(part.data.is_none());
            assert!(store.owns(owner, &part.data_ref));
            assert!(!store.owns(other, &part.data_ref));
            assert_eq!(store.resolve(&part.data_ref).unwrap(), b"png-bytes");
            assert!(store.resolve("sha256:../../etc/passwd").is_none());
            assert!(store.put(owner, "text/html", b"x").is_err());
            assert!(store.put(owner, "image/png", b"").is_err());
            store.remove_agent(owner);
            assert!(!store.owns(owner, &part.data_ref));
            if let Some(root) = &store.root {
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }

    #[test]
    fn a_serialised_message_holds_the_reference_not_the_bytes() {
        let store = AttachmentStore::in_memory();
        let part = store.put(agent(), "image/png", &[7_u8; 4096]).unwrap();
        let mut messages = vec![StandardMessage::tool_result("call-1", "{}")];
        messages[0].attachments.push(part.clone());
        prepare_attachments(&mut messages, true, Some(&store)).unwrap();
        assert!(messages[0].attachments[0].data.is_some());
        let stored = serde_json::to_string(&messages[0]).unwrap();
        assert!(stored.contains(&part.data_ref));
        assert!(stored.len() < 400, "{stored}");
        let restored: StandardMessage = serde_json::from_str(&stored).unwrap();
        assert_eq!(restored.attachments, vec![part]);
        // A message without attachments serialises exactly as before.
        let plain = serde_json::to_string(&StandardMessage::user("hi")).unwrap();
        assert!(!plain.contains("attachments"));
    }

    #[test]
    fn images_become_notes_without_vision_and_are_bounded_with_it() {
        let store = AttachmentStore::in_memory();
        let owner = agent();
        let mut messages: Vec<StandardMessage> = (0..6_u8)
            .map(|index| {
                let mut message = StandardMessage::tool_result(format!("c{index}"), "result");
                message
                    .attachments
                    .push(store.put(owner, "image/png", &[index + 1; 16]).unwrap());
                message
            })
            .collect();
        let mut blind = messages.clone();
        prepare_attachments(&mut blind, false, Some(&store)).unwrap();
        assert!(blind.iter().all(|message| message.attachments.is_empty()
            && message.content.contains("the model does not accept images")));

        prepare_attachments(&mut messages, true, Some(&store)).unwrap();
        let sent: usize = messages.iter().map(|m| m.attachments.len()).sum();
        assert_eq!(sent, MAX_IMAGES_PER_REQUEST);
        assert!(messages[0].content.contains("only the latest"));
        assert!(messages[5].attachments[0].data.is_some());

        // A reference to a blob that is gone is a note, not an error.
        let mut missing = vec![StandardMessage::user("look")];
        missing[0].attachments.push(ImagePart::reference(
            "image/png",
            format!("sha256:{}", "0".repeat(64)),
        ));
        prepare_attachments(&mut missing, true, Some(&store)).unwrap();
        assert!(missing[0].attachments.is_empty());
        assert!(missing[0].content.contains("no longer available"));
    }

    #[test]
    fn the_users_images_are_refused_not_dropped() {
        let store = AttachmentStore::in_memory();
        let owner = agent();
        let mut question = StandardMessage::user("what is this?");
        question.attachments.push(
            store
                .put(owner, "image/png", b"\x89PNG\r\n\x1a\nuser")
                .unwrap(),
        );
        let mut screenshot = StandardMessage::tool_result("c1", "shot");
        screenshot.attachments.push(
            store
                .put(owner, "image/png", b"\x89PNG\r\n\x1a\ntool")
                .unwrap(),
        );
        let messages = vec![question, screenshot];

        let mut blind = messages.clone();
        let error = prepare_attachments(&mut blind, false, Some(&store)).unwrap_err();
        assert!(error.contains("does not accept images"), "{error}");
        assert_eq!(blind, messages, "a refused request is left as it was");

        let mut undeclared = messages.clone();
        undeclared[0].attachments[0].media_type = "image/svg+xml".into();
        let error = prepare_attachments(&mut undeclared, true, Some(&store)).unwrap_err();
        assert!(error.contains("image/svg+xml"), "{error}");

        // An older user's image is history: a note, as before.
        let mut later = messages.clone();
        later.push(StandardMessage::user("and now?"));
        prepare_attachments(&mut later, false, Some(&store)).unwrap();
        assert!(later[0]
            .content
            .contains("the model does not accept images"));
        assert!(later[1]
            .content
            .contains("the model does not accept images"));
    }

    #[test]
    fn input_images_are_checked_at_the_boundary() {
        // 13 bytes, so the encoding is padded.
        let png = b"\x89PNG\r\n\x1a\nbody!".to_vec();
        let encoded = base64_encode(&png);
        let image = ImageInput::decode("image/png", &encoded).unwrap();
        assert_eq!((image.media_type(), image.bytes()), ("image/png", &png[..]));
        assert!(!format!("{image:?}").contains("body"));
        for (media_type, bytes) in [
            ("image/jpeg", &[0xFF, 0xD8, 0xFF, 0xE0][..]),
            ("image/gif", b"GIF89a.."),
            ("image/webp", b"RIFF\0\0\0\0WEBPVP8 "),
        ] {
            ImageInput::new(media_type, bytes.to_vec()).unwrap();
        }
        let refused = [
            ImageInput::decode("image/jpeg", &encoded).unwrap_err(),
            ImageInput::decode("image/svg+xml", &encoded).unwrap_err(),
            ImageInput::decode("image/png", "not base64!").unwrap_err(),
            ImageInput::decode("image/png", &encoded.replace('=', "")).unwrap_err(),
            ImageInput::new("image/png", Vec::new()).unwrap_err(),
            ImageInput::new("image/png", [&png[..], &vec![0; MAX_IMAGE_BYTES]].concat())
                .unwrap_err(),
            ImageInput::decode(
                "image/png",
                &"A".repeat((MAX_SOURCE_IMAGE_BYTES / 3 + 2) * 4),
            )
            .unwrap_err(),
        ];
        assert!(refused[0].contains("not image/jpeg"), "{refused:?}");
        assert!(refused[1].contains("is not one of"), "{refused:?}");
        assert!(refused[2..4].iter().all(|error| error.contains("base64")));
        assert!(refused[4..].iter().all(|error| error.contains("MiB")));
    }

    #[test]
    fn the_prompt_estimate_charges_the_images_that_can_be_sent() {
        let mut messages = vec![StandardMessage::user("hi")];
        assert_eq!(prompt_tokens(&messages), 0);
        let part = ImagePart::reference("image/png", format!("sha256:{}", "a".repeat(64)));
        messages[0].attachments.push(part.clone());
        assert_eq!(prompt_tokens(&messages), IMAGE_PROMPT_TOKENS);
        messages[0].attachments = vec![part; MAX_IMAGES_PER_REQUEST + 3];
        assert_eq!(
            prompt_tokens(&messages),
            IMAGE_PROMPT_TOKENS * MAX_IMAGES_PER_REQUEST as u32
        );
    }

    #[test]
    fn conversations_with_and_without_images_survive_persistence() {
        let store = crate::context::SqliteContextManager::in_memory().unwrap();
        let owner = agent();
        // A conversation written before attachments existed.
        let legacy = r#"[{"role":"user","content":"hi"},{"role":"assistant","content":"","tool_calls":[{"id":"c1","name":"read_file","arguments":{"path":"a"}}]},{"role":"tool","content":"text","tool_call_id":"c1"}]"#;
        let old: Vec<StandardMessage> = serde_json::from_str(legacy).unwrap();
        assert!(old.iter().all(|message| message.attachments.is_empty()));
        assert_eq!(serde_json::to_string(&old).unwrap(), legacy);
        store.save_conversation("legacy", owner, &old).unwrap();
        assert_eq!(store.load_conversation("legacy").unwrap(), old);

        let mut with_image = old.clone();
        with_image[0].attachments.push(ImagePart::reference(
            "image/png",
            format!("sha256:{}", "b".repeat(64)),
        ));
        store
            .save_conversation("image", owner, &with_image)
            .unwrap();
        assert_eq!(store.load_conversation("image").unwrap(), with_image);
    }

    #[test]
    fn base64_encode_works() {
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(b"ab"), "YWI=");
    }

    #[test]
    fn image_data_url_format() {
        // Create a tiny test PNG
        let path = std::env::temp_dir().join(format!("test_vision_{}.png", uuid::Uuid::new_v4()));
        let path_text = path.to_string_lossy().into_owned();
        std::fs::write(&path, [0x89, 0x50, 0x4E, 0x47]).unwrap(); // PNG magic bytes
        let url = image_to_data_url(&path_text).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        std::fs::remove_file(&path).ok();
    }
}
