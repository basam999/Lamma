use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Photo,
    Movie,
}

impl Format {
    pub fn from_name(name: &str, jpg: bool, mp4: bool) -> Option<Self> {
        let (_, ext) = name.rsplit_once('.')?;
        match ext.to_ascii_lowercase().as_str() {
            "heic" | "heif" if jpg => Some(Self::Photo),
            "mov" if mp4 => Some(Self::Movie),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Photo => "JPG",
            Self::Movie => "MP4",
        }
    }

    // Only files in a private staging area may be replaced during conversion.
    pub fn write(self, source: &Path, target: &Path, stop: &AtomicBool) -> Result<()> {
        match self {
            Self::Photo => jpeg(source, target)?,
            Self::Movie => movie(source, target, stop)?,
        }
        let output = File::options().write(true).open(target)?;
        output.sync_all()?;
        ensure!(output.metadata()?.len() > 0, "Empty conversion output");
        Ok(())
    }
}

fn jpeg(source: &Path, target: &Path) -> Result<()> {
    ensure!(
        source.metadata()?.len() <= 256 * 1024 * 1024,
        "Image too large"
    );
    let opts = heic_rs::DecodeOptions {
        max_pixels: Some(72_000_000),
        apply_transforms: true,
        decode_alpha: false,
        ..Default::default()
    };
    let input = fs::read(source)?;
    let pixels = heic_rs::decode(&input, &opts).context("Could not decode HEIC")?;
    let destination = File::create(target)?;
    jpeg_encoder::Encoder::new(destination, 95).encode(
        &pixels.data,
        pixels.width.try_into()?,
        pixels.height.try_into()?,
        jpeg_encoder::ColorType::Rgb,
    )?;
    Ok(())
}

fn ffmpeg() -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("ffmpeg.exe"))
        .find(|bin| bin.is_file())
        .context("FFmpeg is missing. Install it or turn off MOV conversion.")
}

fn movie(source: &Path, target: &Path, stop: &AtomicBool) -> Result<()> {
    let bin = ffmpeg()?;
    // Preserve the original streams whenever MP4 accepts them.
    for streams in [
        &["-c", "copy"][..],
        &[
            "-c:v", "libx264", "-crf", "18", "-preset", "veryfast", "-c:a", "aac",
        ][..],
    ] {
        let mut job = Command::new(&bin)
            .creation_flags(0x08000000)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-y",
                "-xerror",
                "-protocol_whitelist",
                "file",
                "-f",
                "mov",
                "-i",
            ])
            .arg(source)
            .args(["-map", "0:V:0", "-map", "0:a?", "-map_metadata", "0"])
            .args(streams)
            .args(["-movflags", "+faststart", "-f", "mp4"])
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        loop {
            if stop.load(Ordering::Relaxed) {
                let _ = job.kill();
                let _ = job.wait();
                bail!("Cancelled");
            }
            if let Some(status) = job.try_wait()? {
                if status.success() {
                    let mut head = [0; 12];
                    File::open(target)?.read_exact(&mut head)?;
                    ensure!(
                        &head[4..8] == b"ftyp" && &head[8..12] != b"qt  ",
                        "Invalid MP4"
                    );
                    return Ok(());
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    bail!("Could not convert MOV to MP4")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_formats_only() {
        assert_eq!(
            Format::from_name("a.HeIc", true, false),
            Some(Format::Photo)
        );
        assert_eq!(Format::from_name("a.MOV", false, true), Some(Format::Movie));
        assert_eq!(Format::from_name("a.mov", true, false), None);
        assert_eq!(Format::from_name("b.jpg", true, true), None);
    }

    #[test]
    fn invalid_heic_is_not_a_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("broken.heic");
        fs::write(&bad, b"wrong format").unwrap();
        let dest = dir.path().join("broken.jpg");
        assert!(jpeg(&bad, &dest).is_err());
        assert!(!dest.exists());
    }
}
