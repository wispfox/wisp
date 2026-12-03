//! Files to attach to a message, and Discord's limits on them.

use std::path::{Path, PathBuf};

use crate::text::clean;
use crate::{Error, Result};

/// Files one message can carry.
pub const MAX_FILES: usize = 10;

const MB: u64 = 1024 * 1024;

/// A file to send with a message. It's read from disk while uploading, not
/// kept in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    pub path: PathBuf,
    /// The name Discord shows: the file's own name, without any folders.
    pub filename: String,
    /// In bytes.
    pub size: u64,
}

impl Upload {
    /// Looks the file up on disk. Fails for folders and unreadable paths.
    pub fn from_path(path: &Path) -> Result<Self> {
        let metadata = std::fs::metadata(path)
            .map_err(|e| Error::Upload(format!("can't read {}: {e}", path.display())))?;
        if !metadata.is_file() {
            return Err(Error::Upload(format!("{} isn't a file", path.display())));
        }
        Ok(Self {
            path: path.to_owned(),
            filename: filename(path),
            size: metadata.len(),
        })
    }

    /// Whether this looks like an image, for showing a preview before
    /// sending.
    pub fn is_image(&self) -> bool {
        self.content_type().starts_with("image/")
    }

    /// The MIME type sent with the file, from its extension. Discord uses it
    /// to decide whether to show the file as an image, video or audio
    /// player.
    pub fn content_type(&self) -> &'static str {
        let extension = Path::new(&self.filename)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        match extension.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "mp4" => "video/mp4",
            "webm" => "video/webm",
            "mov" => "video/quicktime",
            "mp3" => "audio/mpeg",
            "ogg" => "audio/ogg",
            "wav" => "audio/wav",
            "flac" => "audio/flac",
            "txt" | "log" | "md" => "text/plain",
            "pdf" => "application/pdf",
            "zip" => "application/zip",
            _ => "application/octet-stream",
        }
    }
}

/// The last part of the path, cleaned of control characters. Falls back to
/// "file" for paths without a usable name.
fn filename(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = clean(name.trim()).into_owned();
    if name.is_empty() {
        "file".to_owned()
    } else {
        name
    }
}

/// The biggest file the user may upload, in bytes, by Nitro tier (the
/// user's `premium_type`). Servers with boosts allow more; Discord rejects
/// anything over the real limit anyway.
pub fn max_file_size(premium_type: Option<u8>) -> u64 {
    match premium_type {
        // Nitro.
        Some(2) => 500 * MB,
        // Nitro Classic and Nitro Basic.
        Some(1 | 3) => 50 * MB,
        _ => 10 * MB,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_follow_the_nitro_tier() {
        assert_eq!(max_file_size(None), 10 * MB);
        assert_eq!(max_file_size(Some(0)), 10 * MB);
        assert_eq!(max_file_size(Some(3)), 50 * MB);
        assert_eq!(max_file_size(Some(2)), 500 * MB);
    }

    #[test]
    fn only_the_file_name_is_sent() {
        assert_eq!(filename(Path::new("dir/sub/cat.png")), "cat.png");
        assert_eq!(filename(Path::new("evil\u{202e}gnp.exe")), "evilgnp.exe");
        assert_eq!(filename(Path::new("/")), "file");
    }

    #[test]
    fn reads_files_and_refuses_folders() {
        let dir = std::env::temp_dir().join(format!("wisp-upload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        std::fs::write(&file, b"hello").unwrap();

        let upload = Upload::from_path(&file).unwrap();
        assert_eq!(upload.filename, "note.txt");
        assert_eq!(upload.size, 5);
        assert!(!upload.is_image());
        assert_eq!(upload.content_type(), "text/plain");
        let photo = Upload {
            filename: "Photo.JPG".into(),
            ..upload.clone()
        };
        assert!(photo.is_image());
        assert!(Upload::from_path(&dir).is_err());
        assert!(Upload::from_path(&dir.join("missing")).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
