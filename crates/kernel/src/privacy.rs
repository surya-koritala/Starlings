//! `[privacy]`: e-mail addresses and phone numbers redacted from logs,
//! receipts and messages sent out to chat platforms.
//!
//! Linux analogue: `kptr_restrict` / `dmesg_restrict`, which hide what log
//! readers should not see. Off by default; each redaction and each place it
//! applies is a setting. Secrets (keys, tokens) are always redacted where
//! they are recognised, by the receipt and log code itself.

use std::borrow::Cow;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

/// `[privacy]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrivacySettings {
    /// Replace e-mail addresses with `[redacted email]`.
    pub redact_emails: bool,
    /// Replace phone numbers written with separators (`555-123-4567`,
    /// `(555) 123-4567`, `+1.555.123.4567`) with `[redacted phone]`.
    pub redact_phone_numbers: bool,
    /// Apply to log lines.
    pub logs: bool,
    /// Apply to the text previews kept in signed receipts.
    pub receipts: bool,
    /// Apply to messages the gateway sends to chat platforms.
    pub outbound: bool,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            redact_emails: false,
            redact_phone_numbers: false,
            logs: true,
            receipts: true,
            outbound: true,
        }
    }
}

impl PrivacySettings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    fn any(&self) -> bool {
        self.redact_emails || self.redact_phone_numbers
    }
}

static ACTIVE: RwLock<Option<PrivacySettings>> = RwLock::new(None);

/// Use `settings` for this process (set when a kernel starts from its
/// configuration).
pub fn configure(settings: &PrivacySettings) {
    *ACTIVE.write().unwrap_or_else(|error| error.into_inner()) =
        settings.any().then(|| settings.clone());
}

fn apply<'a>(text: &'a str, place: impl Fn(&PrivacySettings) -> bool) -> Cow<'a, str> {
    let active = ACTIVE.read().unwrap_or_else(|error| error.into_inner());
    apply_with(active.as_ref(), text, place)
}

fn apply_with<'a>(
    settings: Option<&PrivacySettings>,
    text: &'a str,
    place: impl Fn(&PrivacySettings) -> bool,
) -> Cow<'a, str> {
    match settings.filter(|settings| settings.any() && place(settings)) {
        Some(settings) => redact_pii(text, settings.redact_emails, settings.redact_phone_numbers),
        None => Cow::Borrowed(text),
    }
}

/// `text` as a log line may show it.
pub fn for_logs(text: &str) -> Cow<'_, str> {
    apply(text, |settings| settings.logs)
}

/// `text` as a receipt may keep it.
pub fn for_receipts(text: &str) -> Cow<'_, str> {
    apply(text, |settings| settings.receipts)
}

/// `text` as a message to a chat platform may carry it.
pub fn for_outbound(text: &str) -> Cow<'_, str> {
    apply(text, |settings| settings.outbound)
}

/// `text` with e-mail addresses and/or formatted phone numbers replaced.
pub fn redact_pii(text: &str, emails: bool, phones: bool) -> Cow<'_, str> {
    if !emails && !phones {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    for word in text.split_inclusive(char::is_whitespace) {
        let bare = word.trim_end();
        let replacement = if emails && is_email(bare) {
            Some("[redacted email]")
        } else if phones && is_phone(bare) {
            Some("[redacted phone]")
        } else {
            None
        };
        match replacement {
            Some(replacement) => {
                changed = true;
                out.push_str(replacement);
                out.push_str(&word[bare.len()..]);
            }
            None => out.push_str(word),
        }
    }
    if phones {
        // `(555) 123-4567` spans two words.
        let mut joined = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(start) = rest.find('(') {
            let candidate: String = rest[start..].chars().take(14).collect();
            let shaped = candidate.len() == 14
                && candidate.as_bytes()[4] == b')'
                && candidate.as_bytes()[5] == b' '
                && is_phone(&candidate.replacen(") ", ")", 1));
            joined.push_str(&rest[..start]);
            if shaped {
                changed = true;
                joined.push_str("[redacted phone]");
                rest = &rest[start + 14..];
            } else {
                joined.push('(');
                rest = &rest[start + 1..];
            }
        }
        joined.push_str(rest);
        out = joined;
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(text)
    }
}

pub fn is_email(word: &str) -> bool {
    let core = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    core.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && domain
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            && domain.rsplit('.').next().is_some_and(|top| top.len() >= 2)
    })
}

/// A phone number written with separators: `555-123-4567`, `(555)
/// 123-4567`, `555.123.4567`, with an optional `+1`. Plain digit runs,
/// dates, times and addresses are not matched.
pub fn is_phone(word: &str) -> bool {
    let core = word.trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '!' | '?' | '"' | '\''));
    let core = core.strip_suffix('.').unwrap_or(core);
    let core = core
        .strip_prefix("+1-")
        .or_else(|| core.strip_prefix("+1."))
        .unwrap_or(core);
    let digits =
        |part: &str, count: usize| part.len() == count && part.chars().all(|c| c.is_ascii_digit());
    for separator in ['-', '.'] {
        let parts: Vec<&str> = core.split(separator).collect();
        if let [area, exchange, number] = parts.as_slice() {
            let area = area
                .strip_prefix('(')
                .and_then(|area| area.strip_suffix(')'))
                .unwrap_or(area);
            if digits(area, 3) && digits(exchange, 3) && digits(number, 4) {
                return true;
            }
        }
    }
    // `(555)123-4567`
    core.strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .is_some_and(|(area, rest)| {
            digits(area, 3)
                && rest
                    .split_once('-')
                    .is_some_and(|(exchange, number)| digits(exchange, 3) && digits(number, 4))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_and_phone_numbers_are_redacted_only_where_configured() {
        let text =
            "Mail ann@example.com or call (555) 123-4567 / 555.123.4567 on 2024-01-02 at 10:30.";
        assert_eq!(
            redact_pii(text, true, true),
            "Mail [redacted email] or call [redacted phone] / [redacted phone] on 2024-01-02 at 10:30."
        );
        assert_eq!(
            redact_pii(text, true, false).matches("[redacted").count(),
            1
        );
        assert!(matches!(redact_pii(text, false, false), Cow::Borrowed(_)));

        let off = PrivacySettings::default();
        assert_eq!(
            apply_with(Some(&off), text, |s| s.logs),
            text,
            "off by default"
        );
        let on = PrivacySettings {
            redact_emails: true,
            redact_phone_numbers: true,
            receipts: false,
            ..PrivacySettings::default()
        };
        assert!(apply_with(Some(&on), text, |s| s.logs).contains("[redacted email]"));
        assert!(apply_with(Some(&on), text, |s| s.outbound).contains("[redacted phone]"));
        assert_eq!(apply_with(Some(&on), text, |s| s.receipts), text);
        let settings: PrivacySettings =
            toml::from_str("redact_emails = true\noutbound = false\n").unwrap();
        assert!(settings.redact_emails && !settings.outbound && settings.logs);
    }
}
