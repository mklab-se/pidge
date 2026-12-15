//! A picture of a mail, known by its content.

/// A picture a page may show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// What the bytes are, whatever they were called.
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

impl Picture {
    /// `bytes` as a picture: PNG, JPEG, GIF or WebP, else `None`.
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        let content_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            "image/gif"
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            "image/webp"
        } else {
            return None;
        };
        Some(Self {
            content_type,
            bytes,
        })
    }
}
