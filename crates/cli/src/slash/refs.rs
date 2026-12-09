//! `@path` and `@url` in a message: the file's or the page's text is added
//! to what the model receives, and an image file becomes an attachment.
//! The reference is read by the client as the person's own action, like a
//! paste; a word that names no file and is no URL (`@alice`) is left alone.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Attachment;

/// A message with its references resolved.
#[derive(Default)]
pub struct Expanded {
    /// The message, followed by a block for each reference.
    pub text: String,
    /// Image files that were referenced.
    pub images: Vec<Attachment>,
    /// What was added or could not be, to show the person.
    pub notes: Vec<String>,
}

/// `path` as the person means it: `~` is their home, a relative path is in
/// the workspace.
pub fn resolve(path: &str, workspace: Option<&Path>) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    let path = PathBuf::from(path);
    match workspace {
        Some(workspace) if path.is_relative() => workspace.join(path),
        _ => path,
    }
}

fn cut(mut text: String, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

/// The text of an HTML page: tags dropped, scripts and styles with them.
pub fn html_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let tag = &rest[open..];
        let lower = tag.get(..8).unwrap_or(tag).to_ascii_lowercase();
        let skip_to = if lower.starts_with("<script") {
            Some("</script")
        } else if lower.starts_with("<style") {
            Some("</style")
        } else {
            None
        };
        let after = match skip_to {
            Some(close) => tag
                .to_ascii_lowercase()
                .find(close)
                .map_or(tag.len(), |at| at + close.len()),
            None => 0,
        };
        let tag = &tag[after.min(tag.len())..];
        match tag.find('>') {
            Some(close) => {
                out.push(' ');
                rest = &tag[close + 1..];
            }
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    let text = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() || lines.last().is_some_and(|last| !last.is_empty()) {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_string()
}

async fn fetch(url: &str, max: usize) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("starlings/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("the server answered {}", response.status()));
    }
    let html = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|kind| kind.contains("html"));
    // A page many times the limit is not read to its end.
    let mut body = Vec::new();
    let mut response = response;
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() > max.saturating_mul(8).max(1 << 20) {
            break;
        }
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    Ok(if html { html_text(&text) } else { text })
}

/// Resolve the references of `input`. At most `max_bytes` of each one's
/// text is added.
pub async fn expand(input: &str, workspace: Option<&Path>, max_bytes: usize) -> Expanded {
    let mut expanded = Expanded {
        text: input.to_string(),
        ..Expanded::default()
    };
    let mut seen: Vec<&str> = Vec::new();
    for word in input.split_whitespace() {
        let Some(reference) = word.strip_prefix('@') else {
            continue;
        };
        let reference = reference.trim_end_matches([',', ';', ')', ']', '!', '?']);
        let reference = match reference.strip_suffix('.') {
            Some(shorter) if !resolve(reference, workspace).exists() => shorter,
            _ => reference,
        };
        if reference.is_empty() || seen.contains(&reference) {
            continue;
        }
        seen.push(reference);
        if reference.starts_with("http://") || reference.starts_with("https://") {
            match fetch(reference, max_bytes).await {
                Ok(text) => {
                    let (text, was_cut) = cut(text, max_bytes);
                    expanded.notes.push(format!(
                        "added {reference} ({} bytes{})",
                        text.len(),
                        if was_cut { ", cut" } else { "" }
                    ));
                    expanded.text.push_str(&format!(
                        "\n\n<reference url=\"{reference}\"{}>\n{text}\n</reference>",
                        if was_cut { " truncated=\"true\"" } else { "" }
                    ));
                }
                Err(error) => expanded
                    .notes
                    .push(format!("could not read {reference}: {error}")),
            }
            continue;
        }
        let path = resolve(reference, workspace);
        if path.is_dir() {
            let mut names: Vec<String> = std::fs::read_dir(&path)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if entry.path().is_dir() {
                        format!("{name}/")
                    } else {
                        name
                    }
                })
                .collect();
            names.sort();
            expanded.notes.push(format!(
                "added the listing of {reference} ({} entries)",
                names.len()
            ));
            expanded.text.push_str(&format!(
                "\n\n<reference directory=\"{reference}\">\n{}\n</reference>",
                names.join("\n")
            ));
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                expanded
                    .notes
                    .push(format!("could not read {reference}: {error}"));
                continue;
            }
        };
        if let Some(media_type) = super::host::image_type(&bytes) {
            if bytes.len() > kernel::vision::MAX_IMAGE_BYTES {
                expanded.notes.push(format!(
                    "{reference} is larger than {} MiB and was not attached",
                    kernel::vision::MAX_IMAGE_BYTES / (1024 * 1024)
                ));
            } else {
                expanded.notes.push(format!("attached {reference}"));
                expanded.images.push(Attachment {
                    name: reference.to_string(),
                    media_type: media_type.to_string(),
                    bytes: std::sync::Arc::new(bytes),
                });
            }
            continue;
        }
        match String::from_utf8(bytes) {
            Ok(text) => {
                let (text, was_cut) = cut(text, max_bytes);
                expanded.notes.push(format!(
                    "added {reference} ({} bytes{})",
                    text.len(),
                    if was_cut { ", cut" } else { "" }
                ));
                expanded.text.push_str(&format!(
                    "\n\n<reference file=\"{reference}\"{}>\n{text}\n</reference>",
                    if was_cut { " truncated=\"true\"" } else { "" }
                ));
            }
            Err(_) => expanded
                .notes
                .push(format!("{reference} is not text and was not added")),
        }
    }
    expanded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn files_directories_and_images_are_added_and_mentions_are_left() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::write(root.join("notes.txt"), "remember the milk").unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(root.join("shot.png"), b"\x89PNG\r\n\x1a\nrest").unwrap();
        std::fs::write(root.join("blob.bin"), [0xff, 0xfe, 0x00]).unwrap();
        let expanded = expand(
            "see @notes.txt, @src and @shot.png then ask @alice about @blob.bin and @notes.txt.",
            Some(root),
            1 << 20,
        )
        .await;
        assert!(expanded.text.starts_with("see @notes.txt, @src and"));
        assert!(expanded
            .text
            .contains("<reference file=\"notes.txt\">\nremember the milk\n</reference>"));
        assert_eq!(
            expanded
                .text
                .matches("<reference file=\"notes.txt\"")
                .count(),
            1
        );
        assert!(expanded
            .text
            .contains("<reference directory=\"src\">\nmain.rs\n</reference>"));
        assert!(!expanded.text.contains("alice\""));
        assert_eq!(expanded.images.len(), 1);
        assert_eq!(expanded.images[0].media_type, "image/png");
        assert!(expanded
            .notes
            .iter()
            .any(|note| note == "blob.bin is not text and was not added"));
        // A long file is cut at the limit.
        let cut = expand("@notes.txt", Some(root), 8).await;
        assert!(
            cut.text.contains("truncated=\"true\">\nremember\n"),
            "{}",
            cut.text
        );
    }

    #[test]
    fn a_page_becomes_its_text() {
        let html = "<html><head><style>p{color:red}</style><script>alert(1)</script></head>\
                    <body><h1>Title</h1>\n<p>One &amp; two</p>\n\n\n<p>Three</p></body></html>";
        assert_eq!(html_text(html), "Title\nOne & two\n\nThree");
    }
}
