//! Zero-dependency host audio output sink (live speaker pipe or WAV file recording).
//!
//! Supports:
//! - [`AudioSinkMode::None`]: Silent (default for headless CI).
//! - [`AudioSinkMode::Live`]: Pipes signed 16-bit little-endian mono PCM to `pw-cat`, `paplay`,
//!   or `aplay` if available on `$PATH`, so the user can actually hear simulated RX/TX/CW/FSK audio.
//! - [`AudioSinkMode::WavFile`]: Writes a valid RIFF/WAVE PCM16 file with header size finalized on drop.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};

#[derive(Clone, Debug)]
pub enum AudioSinkMode {
    None,
    Live,
    WavFile(PathBuf),
}

impl AudioSinkMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "none" | "off" => Self::None,
            "live" | "speaker" | "out" => Self::Live,
            _ => Self::WavFile(PathBuf::from(s)),
        }
    }
}

pub struct AudioSink {
    mode: AudioSinkMode,
    sample_rate_hz: u32,
    live_child: Option<Child>,
    live_stdin: Option<ChildStdin>,
    live_backend: &'static str,
    wav_file: Option<File>,
    data_bytes: u32,
}

impl AudioSink {
    pub fn open(mode: AudioSinkMode, sample_rate_hz: u32) -> Self {
        let mut sink = Self {
            mode: mode.clone(),
            sample_rate_hz,
            live_child: None,
            live_stdin: None,
            live_backend: "none",
            wav_file: None,
            data_bytes: 0,
        };
        match mode {
            AudioSinkMode::None => {}
            AudioSinkMode::Live => {
                sink.try_spawn_live(sample_rate_hz);
            }
            AudioSinkMode::WavFile(ref path) => {
                if let Ok(mut f) = File::create(path) {
                    let hdr = build_wav_header(sample_rate_hz, 0);
                    if f.write_all(&hdr).is_ok() {
                        sink.wav_file = Some(f);
                        sink.live_backend = "wav";
                    }
                }
            }
        }
        sink
    }

    fn try_spawn_live(&mut self, rate: u32) {
        let rate_str = rate.to_string();
        let candidates: [(&str, Vec<String>); 3] = [
            (
                "pw-cat",
                vec![
                    "--playback".to_string(),
                    "--format".to_string(),
                    "s16".to_string(),
                    "--rate".to_string(),
                    rate_str.clone(),
                    "--channels".to_string(),
                    "1".to_string(),
                    "-".to_string(),
                ],
            ),
            (
                "paplay",
                vec![
                    "--raw".to_string(),
                    "--format=s16le".to_string(),
                    format!("--rate={rate_str}"),
                    "--channels=1".to_string(),
                ],
            ),
            (
                "aplay",
                vec![
                    "-q".to_string(),
                    "-f".to_string(),
                    "S16_LE".to_string(),
                    "-r".to_string(),
                    rate_str,
                    "-c".to_string(),
                    "1".to_string(),
                    "-t".to_string(),
                    "raw".to_string(),
                ],
            ),
        ];

        for (bin, args) in candidates {
            if let Ok(mut child) = Command::new(bin)
                .args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                self.live_stdin = child.stdin.take();
                self.live_child = Some(child);
                self.live_backend = bin;
                return;
            }
        }
        self.live_backend = "unavailable";
    }

    pub fn write_pcm(&mut self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        if let Some(ref mut stdin) = self.live_stdin {
            if stdin.write_all(&bytes).is_err() {
                self.live_stdin = None;
                self.live_backend = "closed";
            }
        }
        if let Some(ref mut f) = self.wav_file {
            if f.write_all(&bytes).is_ok() {
                self.data_bytes = self.data_bytes.saturating_add(bytes.len() as u32);
            }
        }
    }

    pub fn describe(&self) -> String {
        match &self.mode {
            AudioSinkMode::None => "none".to_string(),
            AudioSinkMode::Live => format!("live:{}", self.live_backend),
            AudioSinkMode::WavFile(p) => format!("wav:{}", p.display()),
        }
    }
}

impl Drop for AudioSink {
    fn drop(&mut self) {
        self.live_stdin.take();
        if let Some(mut c) = self.live_child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(ref mut f) = self.wav_file {
            let hdr = build_wav_header(self.sample_rate_hz, self.data_bytes);
            if f.seek(SeekFrom::Start(0)).is_ok() {
                let _ = f.write_all(&hdr);
            }
            let _ = f.flush();
        }
    }
}

fn build_wav_header(sample_rate_hz: u32, data_bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    let riff_size = data_bytes.saturating_add(36);
    let byte_rate = sample_rate_hz * 2;
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&riff_size.to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    h[20..22].copy_from_slice(&1u16.to_le_bytes());  // PCM format
    h[22..24].copy_from_slice(&1u16.to_le_bytes());  // Mono
    h[24..28].copy_from_slice(&sample_rate_hz.to_le_bytes());
    h[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());  // Block align
    h[34..36].copy_from_slice(&16u16.to_le_bytes()); // Bits per sample
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_sink_writes_valid_riff_header_and_samples() {
        let path = std::env::temp_dir().join("farad_emu_audio_test.wav");
        {
            let mut sink = AudioSink::open(AudioSinkMode::WavFile(path.clone()), 12_000);
            sink.write_pcm(&[0, 1000, -1000, 2000]);
        }
        let raw = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&raw[0..4], b"RIFF");
        assert_eq!(&raw[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(raw[24..28].try_into().unwrap()), 12_000);
        assert_eq!(u32::from_le_bytes(raw[40..44].try_into().unwrap()), 8);
        assert_eq!(raw.len(), 44 + 8);
    }
}
