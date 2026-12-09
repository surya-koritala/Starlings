//! Inline images in terminals that draw them: the iTerm2 image protocol
//! (iTerm2, WezTerm, VS Code, mintty) and the kitty graphics protocol
//! (kitty, Ghostty). The bytes are an image the person attached; they are
//! sent base64-encoded inside the protocol's own escape sequence.

use base64::Engine as _;

/// How a terminal takes an inline image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Iterm,
    Kitty,
}

impl Protocol {
    /// The protocol `setting` asks for: `iterm`, `kitty`, `off`, or `auto`
    /// (anything else), which reads the terminal from the environment
    /// through `var`.
    pub fn choose(setting: &str, var: impl Fn(&str) -> Option<String>) -> Option<Self> {
        match setting {
            "off" | "false" => return None,
            "iterm" => return Some(Self::Iterm),
            "kitty" => return Some(Self::Kitty),
            _ => {}
        }
        let term = var("TERM").unwrap_or_default();
        let program = var("TERM_PROGRAM").unwrap_or_default();
        if var("KITTY_WINDOW_ID").is_some() || term.contains("kitty") || program == "ghostty" {
            Some(Self::Kitty)
        } else if matches!(
            program.as_str(),
            "iTerm.app" | "WezTerm" | "vscode" | "mintty"
        ) || var("WEZTERM_EXECUTABLE").is_some()
        {
            Some(Self::Iterm)
        } else {
            None
        }
    }

    /// The escape sequence that draws `bytes` (an image of `media_type`)
    /// `rows` rows tall. `None` where the protocol cannot take the type:
    /// kitty draws PNG only.
    pub fn draw(self, media_type: &str, bytes: &[u8], rows: usize) -> Option<Vec<u8>> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        let rows = rows.clamp(1, 40);
        let mut out = Vec::with_capacity(encoded.len() + 128);
        match self {
            Self::Iterm => {
                out.extend_from_slice(
                    format!(
                        "\x1b]1337;File=inline=1;size={};height={rows};preserveAspectRatio=1:",
                        bytes.len()
                    )
                    .as_bytes(),
                );
                out.extend_from_slice(encoded.as_bytes());
                out.push(0x07);
            }
            Self::Kitty => {
                if media_type != "image/png" {
                    return None;
                }
                let chunks: Vec<&[u8]> = encoded.as_bytes().chunks(4096).collect();
                for (index, chunk) in chunks.iter().enumerate() {
                    let more = u8::from(index + 1 < chunks.len());
                    if index == 0 {
                        out.extend_from_slice(
                            format!("\x1b_Ga=T,f=100,r={rows},m={more};").as_bytes(),
                        );
                    } else {
                        out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
                    }
                    out.extend_from_slice(chunk);
                    out.extend_from_slice(b"\x1b\\");
                }
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn the_protocol_follows_the_setting_then_the_terminal() {
        assert_eq!(
            Protocol::choose("off", env(&[("TERM", "xterm-kitty")])),
            None
        );
        assert_eq!(Protocol::choose("iterm", env(&[])), Some(Protocol::Iterm));
        assert_eq!(
            Protocol::choose("auto", env(&[("TERM", "xterm-kitty")])),
            Some(Protocol::Kitty)
        );
        assert_eq!(
            Protocol::choose("auto", env(&[("TERM_PROGRAM", "iTerm.app")])),
            Some(Protocol::Iterm)
        );
        assert_eq!(
            Protocol::choose("auto", env(&[("TERM", "xterm-256color")])),
            None
        );
    }

    #[test]
    fn an_image_is_base64_inside_one_escape_sequence() {
        let bytes = vec![7u8; 5000];
        let iterm = Protocol::Iterm.draw("image/jpeg", &bytes, 8).unwrap();
        let text = String::from_utf8(iterm).unwrap();
        assert!(text.starts_with("\x1b]1337;File=inline=1;size=5000;height=8;"));
        assert!(text.ends_with('\x07'));
        // Nothing but base64 between the header and the terminator.
        let body = &text[text.find(':').unwrap() + 1..text.len() - 1];
        assert!(body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)));

        let kitty =
            String::from_utf8(Protocol::Kitty.draw("image/png", &bytes, 8).unwrap()).unwrap();
        assert!(kitty.starts_with("\x1b_Ga=T,f=100,r=8,m=1;"));
        assert_eq!(kitty.matches("\x1b_G").count(), 2);
        assert!(kitty.contains("\x1b_Gm=0;"));
        assert_eq!(Protocol::Kitty.draw("image/jpeg", &bytes, 8), None);
    }
}
