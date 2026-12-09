//! Audio values: formats, WAV framing and joining pieces.

/// Synthesized or recorded audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audio {
    /// The encoded bytes.
    pub bytes: Vec<u8>,
    /// `mp3`, `wav`, `opus`, `flac`, `aac` or `pcm`.
    pub format: String,
    /// Media type of `bytes`.
    pub mime: String,
}

impl Audio {
    /// Audio of `format`.
    pub fn new(bytes: Vec<u8>, format: &str) -> Self {
        let format = normalize_format(format);
        Self {
            bytes,
            mime: mime_of(&format).to_string(),
            format,
        }
    }

    /// File extension of the format.
    pub fn extension(&self) -> &'static str {
        extension_of(&self.format)
    }

    /// Length in milliseconds, when the format tells (PCM WAV).
    pub fn duration_ms(&self) -> Option<u64> {
        let wav = Wav::parse(&self.bytes)?;
        let per_second = u64::from(wav.sample_rate) * u64::from(wav.block_align);
        (per_second > 0).then(|| wav.data.len() as u64 * 1000 / per_second)
    }
}

/// The canonical name of a format (`ogg` is `opus`, `mpeg` is `mp3`).
pub fn normalize_format(format: &str) -> String {
    match format
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "ogg" | "oga" | "opus" => "opus",
        "wav" | "wave" => "wav",
        "flac" => "flac",
        "aac" | "m4a" => "aac",
        "pcm" | "raw" => "pcm",
        _ => "mp3",
    }
    .to_string()
}

/// Media type of a format.
pub fn mime_of(format: &str) -> &'static str {
    match format {
        "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "pcm" => "audio/L16",
        _ => "audio/mpeg",
    }
}

/// File extension of a format.
pub fn extension_of(format: &str) -> &'static str {
    match format {
        "opus" => "ogg",
        "wav" => "wav",
        "flac" => "flac",
        "aac" => "aac",
        "pcm" => "pcm",
        _ => "mp3",
    }
}

/// A file name for audio of media type `mime` (what a transcription service
/// reads the format from).
pub fn file_name_for(mime: &str) -> String {
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let extension = match mime.to_ascii_lowercase().as_str() {
        "audio/ogg" | "audio/opus" | "application/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/webm" | "video/webm" => "webm",
        "video/mp4" => "mp4",
        _ => "mp3",
    };
    format!("audio.{extension}")
}

/// Media type guessed from a file name.
pub fn mime_for_name(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "m4a" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "webm" => "audio/webm",
        _ => "audio/mpeg",
    }
}

/// The parts of a PCM WAV file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wav<'a> {
    /// Channels.
    pub channels: u16,
    /// Samples per second.
    pub sample_rate: u32,
    /// Bits per sample.
    pub bits: u16,
    /// Bytes of one sample of every channel.
    pub block_align: u16,
    /// The samples.
    pub data: &'a [u8],
}

impl<'a> Wav<'a> {
    /// Read a RIFF/WAVE file. `None` when it is not one.
    pub fn parse(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return None;
        }
        let u16_at = |at: usize| {
            bytes
                .get(at..at + 2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
        };
        let u32_at = |at: usize| {
            bytes
                .get(at..at + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let mut at = 12;
        let mut format = None;
        while at + 8 <= bytes.len() {
            let size = u32_at(at + 4)? as usize;
            let body = at + 8;
            match &bytes[at..at + 4] {
                b"fmt " => {
                    format = Some((
                        u16_at(body + 2)?,
                        u32_at(body + 4)?,
                        u16_at(body + 12)?,
                        u16_at(body + 14)?,
                    ));
                }
                b"data" => {
                    let (channels, sample_rate, block_align, bits) = format?;
                    // A streamed file may leave the size open (0 or all ones).
                    let end = body.saturating_add(size).min(bytes.len());
                    let end = if size == 0 || size == u32::MAX as usize {
                        bytes.len()
                    } else {
                        end
                    };
                    return Some(Self {
                        channels,
                        sample_rate,
                        bits,
                        block_align: block_align.max(1),
                        data: &bytes[body..end],
                    });
                }
                _ => {}
            }
            at = body.saturating_add(size).saturating_add(size & 1);
        }
        None
    }

    /// The same framing around other samples.
    pub fn with_data(&self, data: &[u8]) -> Vec<u8> {
        wav_from_pcm(data, self.sample_rate, self.channels, self.bits)
    }

    /// Pieces of at most `seconds` each, every one a whole WAV file.
    pub fn split(&self, seconds: u64) -> Vec<Vec<u8>> {
        let align = usize::from(self.block_align);
        let piece = (self.sample_rate as usize)
            .saturating_mul(align)
            .saturating_mul(seconds.max(1) as usize);
        if piece == 0 || self.data.len() <= piece {
            return vec![self.with_data(self.data)];
        }
        self.data
            .chunks(piece)
            .map(|chunk| self.with_data(chunk))
            .collect()
    }
}

/// A WAV file around signed little-endian PCM samples.
pub fn wav_from_pcm(pcm: &[u8], sample_rate: u32, channels: u16, bits: u16) -> Vec<u8> {
    let block_align = channels * (bits / 8);
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * u32::from(block_align)).to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

/// Whether pieces of `format` can be joined into one file.
pub fn joinable(format: &str) -> bool {
    matches!(format, "mp3" | "wav" | "pcm")
}

/// Join pieces of one format: MP3 frames and raw PCM follow each other; WAV
/// files are merged under one header.
pub fn join(pieces: Vec<Audio>) -> Option<Audio> {
    let format = pieces.first()?.format.clone();
    if pieces.len() == 1 {
        return pieces.into_iter().next();
    }
    if format == "wav" {
        let first = Wav::parse(&pieces[0].bytes)?;
        let (rate, channels, bits) = (first.sample_rate, first.channels, first.bits);
        let mut samples = Vec::new();
        for piece in &pieces {
            samples.extend_from_slice(Wav::parse(&piece.bytes)?.data);
        }
        return Some(Audio::new(
            wav_from_pcm(&samples, rate, channels, bits),
            "wav",
        ));
    }
    let bytes = pieces.into_iter().flat_map(|piece| piece.bytes).collect();
    Some(Audio::new(bytes, &format))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_is_framed_measured_split_and_joined() {
        let pcm = vec![0u8; 16000 * 2 * 3];
        let wav = Audio::new(wav_from_pcm(&pcm, 16000, 1, 16), "wav");
        assert_eq!(wav.duration_ms(), Some(3000));
        assert_eq!((wav.mime.as_str(), wav.extension()), ("audio/wav", "wav"));
        let parsed = Wav::parse(&wav.bytes).unwrap();
        assert_eq!(
            (parsed.channels, parsed.sample_rate, parsed.bits),
            (1, 16000, 16)
        );
        let pieces = parsed.split(1);
        assert_eq!(pieces.len(), 3);
        let joined = join(pieces.into_iter().map(|p| Audio::new(p, "wav")).collect()).unwrap();
        assert_eq!(joined.bytes, wav.bytes);
        assert_eq!(Audio::new(vec![1, 2, 3], "mp3").duration_ms(), None);
        assert!(Wav::parse(b"RIFFxxxxWAVE").is_none());
    }

    #[test]
    fn formats_have_one_name_a_media_type_and_an_extension() {
        assert_eq!(normalize_format(".OGG"), "opus");
        assert_eq!(normalize_format("unknown"), "mp3");
        assert_eq!(Audio::new(Vec::new(), "ogg").mime, "audio/ogg");
        assert_eq!(extension_of("opus"), "ogg");
        assert_eq!(file_name_for("audio/ogg; codecs=opus"), "audio.ogg");
        assert_eq!(mime_for_name("note.M4A"), "audio/mp4");
        let joined = join(vec![Audio::new(vec![1], "mp3"), Audio::new(vec![2], "mp3")]).unwrap();
        assert_eq!(joined.bytes, vec![1, 2]);
        assert!(joinable("mp3") && !joinable("opus"));
    }
}
