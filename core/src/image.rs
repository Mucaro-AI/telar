//! Pictures in a conversation. The bytes are files in the session's `images` folder, named
//! by their content, and the log holds only the name: logs stay small, and an older Telar
//! reads one with pictures as if they weren't there. `Session::log` brings the file along
//! when a conversation goes on in another session, `Session::read` finds it again.
// ponytail: a picture goes to the model as it is or not at all, since making it smaller takes
// an image crate. The way out without one is the app's canvas, for pasted screenshots.

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::providers::Msg;

/// Bytes in one picture: 10 MB as base64, the Claude API's limit.
pub const MAX_BYTES: usize = 7_500_000;
/// Pictures in one message, and in one request: past 20 the Claude API wants each one smaller.
pub const MAX_COUNT: usize = 20;
/// Bytes of all pictures in one message, and in one request.
pub const MAX_TOTAL: usize = 20_000_000;
/// Pixels on a side, the Claude API's limit.
const MAX_SIDE: u32 = 8000;
/// What a picture counts for in estimates: a 1920x1080 screenshot on Claude's newer models.
/// The real number depends on the model and the picture's size.
pub const TOKENS: usize = 2700;

/// One picture, as the log has it, with where its file is.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Image {
    /// The file's name in the session's `images` folder.
    pub file: String,
    #[serde(skip)]
    at: PathBuf,
    /// Read once, so every request of a session sends the same bytes.
    #[serde(skip)]
    data: Arc<OnceLock<Option<String>>>,
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Image({})", self.file)
    }
}

/// What the user sends: text, with or without pictures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    pub text: String,
    pub images: Vec<Image>,
}

impl From<String> for Input {
    fn from(text: String) -> Self {
        Self { text, images: vec![] }
    }
}

impl From<&str> for Input {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

/// The format of a picture by its first bytes, as a file extension. Names and claimed
/// types don't count: providers look at the bytes too, and refuse a mismatch.
pub fn kind(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

/// Width and height, from the header.
fn size(b: &[u8]) -> Option<(u32, u32)> {
    let n = |r: std::ops::Range<usize>| b.get(r).map(|s| s.iter().fold(0u32, |n, x| n << 8 | *x as u32));
    let le = |r: std::ops::Range<usize>| b.get(r).map(|s| s.iter().rev().fold(0u32, |n, x| n << 8 | *x as u32));
    match kind(b)? {
        "png" => Some((n(16..20)?, n(20..24)?)),
        "gif" => Some((le(6..8)?, le(8..10)?)),
        "webp" => match b.get(12..16)? {
            b"VP8 " => Some((le(26..28)? & 0x3fff, le(28..30)? & 0x3fff)),
            b"VP8L" => le(21..25).map(|v| ((v & 0x3fff) + 1, (v >> 14 & 0x3fff) + 1)),
            b"VP8X" => Some((le(24..27)? + 1, le(27..30)? + 1)),
            _ => None,
        },
        _ => {
            // JPEG: segments up to the frame header, which has the size.
            let mut i = 2;
            loop {
                let m = *b.get(i + 1).filter(|_| b[i] == 0xff)?;
                match m {
                    0xff => i += 1, // padding
                    0x01 | 0xd0..=0xd8 => i += 2,
                    0xc0..=0xcf if !matches!(m, 0xc4 | 0xc8 | 0xcc) => return Some((n(i + 7..i + 9)?, n(i + 5..i + 7)?)),
                    _ => i += 2 + n(i + 2..i + 4)? as usize,
                }
            }
        }
    }
}

fn mb(n: usize) -> String {
    format!("{:.1} MB", n as f64 / 1e6)
}

/// What a picture is, in words, or why it can't be sent. A provider would refuse it later,
/// and then every request after it, since the conversation keeps it.
pub fn check(b: &[u8]) -> Result<String> {
    let Some(ext) = kind(b) else { bail!("only PNG, JPEG, WebP and GIF images can be sent") };
    if b.len() > MAX_BYTES {
        bail!("the image has {}, and the limit is {}", mb(b.len()), mb(MAX_BYTES));
    }
    match size(b) {
        None | Some((0, _) | (_, 0)) => bail!("the image is damaged"),
        Some((w, h)) if w.max(h) > MAX_SIDE => bail!("the image is {w}x{h} pixels, and the limit is {MAX_SIDE} on a side"),
        Some((w, h)) => Ok(format!("{} image, {w}x{h} pixels, {} KB", ext.to_uppercase().replace("JPG", "JPEG"), b.len().div_ceil(1000))),
    }
}

/// Checks the pictures of one message.
pub fn check_all(all: &[Vec<u8>]) -> Result<()> {
    if all.len() > MAX_COUNT {
        bail!("{} images in one message, and the limit is {MAX_COUNT}", all.len());
    }
    all.iter().try_for_each(|b| check(b).map(|_| ()))?;
    let total = all.iter().map(Vec::len).sum();
    if total > MAX_TOTAL {
        bail!("the images of this message have {} together, and the limit is {}", mb(total), mb(MAX_TOTAL));
    }
    Ok(())
}

/// The checked pictures of one message from base64, with or without `data:…;base64,` before it.
pub fn decode(all: &[String]) -> Result<Vec<Vec<u8>>> {
    let one = |s: &String| STANDARD.decode(s.split_once("base64,").map_or(s.as_str(), |(_, d)| d).trim()).context("an image is not valid base64");
    let all = all.iter().map(one).collect::<Result<Vec<_>>>()?;
    check_all(&all)?;
    Ok(all)
}

/// Puts checked pictures into the session folder `dir`.
pub fn save_all(dir: &Path, all: &[Vec<u8>]) -> Result<Vec<Image>> {
    all.iter().map(|b| Image::save(dir, b)).collect()
}

/// A name `save` gives: the log could say anything, and the name becomes a path.
fn is_name(file: &str) -> bool {
    file.split_once('.').is_some_and(|(n, ext)| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()) && matches!(ext, "png" | "jpg" | "gif" | "webp"))
}

impl Image {
    /// Puts a picture into the session folder `dir`.
    pub fn save(dir: &Path, bytes: &[u8]) -> Result<Self> {
        check(bytes)?;
        let hash: String = Sha256::digest(bytes).iter().take(16).map(|b| format!("{b:02x}")).collect();
        let file = format!("{hash}.{}", kind(bytes).unwrap_or_default());
        let at = dir.join("images").join(&file);
        // Of another length: a write that a crash cut off.
        if std::fs::metadata(&at).map(|m| m.len()).ok() != Some(bytes.len() as u64) {
            std::fs::create_dir_all(dir.join("images"))?;
            std::fs::write(&at, bytes).with_context(|| format!("writing {}", at.display()))?;
        }
        Ok(Self { file, at, ..Default::default() })
    }

    /// The picture `file` of the session folder `dir`.
    pub fn open(dir: &Path, file: &str) -> Self {
        let at = if is_name(file) { dir.join("images").join(file) } else { PathBuf::new() };
        Self { file: file.into(), at, ..Default::default() }
    }

    /// Makes sure `dir` has the file too. One that is gone stays gone: the conversation goes
    /// on without it.
    pub(crate) fn keep(&self, dir: &Path) -> Result<()> {
        let to = dir.join("images").join(&self.file);
        if self.at == to || !is_name(&self.file) || !self.at.is_file() || to.exists() {
            return Ok(());
        }
        std::fs::create_dir_all(dir.join("images"))?;
        std::fs::hard_link(&self.at, &to).or_else(|_| std::fs::copy(&self.at, &to).map(|_| ())).with_context(|| format!("copying {}", self.at.display()))
    }

    pub fn path(&self) -> &Path {
        &self.at
    }

    pub fn mime(&self) -> &'static str {
        match self.file.rsplit('.').next() {
            Some("jpg") => "image/jpeg",
            Some("gif") => "image/gif",
            Some("webp") => "image/webp",
            _ => "image/png",
        }
    }

    /// The bytes as base64. None: the file is gone.
    pub fn data(&self) -> Option<&str> {
        self.data.get_or_init(|| std::fs::read(&self.at).ok().map(|b| STANDARD.encode(b))).as_deref()
    }

    pub fn data_url(&self) -> Option<String> {
        Some(format!("data:{};base64,{}", self.mime(), self.data()?))
    }
}

fn of(m: &Msg) -> &[Image] {
    match m {
        Msg::User(_, i) | Msg::ToolResult { images: i, .. } => i,
        Msg::Assistant { .. } => &[],
    }
}

pub fn any(msgs: &[Msg]) -> bool {
    msgs.iter().any(|m| !of(m).is_empty())
}

pub fn count(m: &Msg) -> usize {
    of(m).len()
}

/// Says in a transcript of the conversation that there were pictures.
pub fn mention(images: &[Image]) -> String {
    match images.len() {
        0 => String::new(),
        1 => "\n[1 image, not shown here]".into(),
        n => format!("\n[{n} images, not shown here]"),
    }
}

/// Takes the pictures that `gone` picks out of a message and says so in its text.
fn leave_out(m: &mut Msg, why: &str, gone: impl Fn(&Image) -> bool) {
    let (Msg::User(text, images) | Msg::ToolResult { content: text, images, .. }) = m else { return };
    let before = images.len();
    images.retain(|i| !gone(i));
    match before - images.len() {
        0 => {}
        1 => text.push_str(&format!("\n[1 image left out: {why}]")),
        n => text.push_str(&format!("\n[{n} images left out: {why}]")),
    }
}

/// What can go to a model: no pictures if it is `blind`, none whose file is gone, and not
/// more than fit.
pub(crate) fn sendable(msgs: &[Msg], blind: bool) -> Cow<'_, [Msg]> {
    if !any(msgs) {
        return Cow::Borrowed(msgs);
    }
    let mut msgs = msgs.to_vec();
    for m in &mut msgs {
        if blind {
            leave_out(m, "you can't see images", |_| true);
        } else {
            leave_out(m, "the file is gone", |i| i.data().is_none());
        }
    }
    fit(&mut msgs);
    msgs.into()
}

/// Keeps a request under what providers take. When a picture doesn't fit any more, all
/// before it go at once: the start of the request then stays the same, and cached, for as
/// many pictures again.
fn fit(msgs: &mut [Msg]) {
    let (mut n, mut bytes, mut from) = (0, 0, 0);
    for (i, m) in msgs.iter().enumerate().filter(|(_, m)| count(m) > 0) {
        let (more, size) = (count(m), of(m).iter().map(|i| i.data().map_or(0, |d| d.len() / 4 * 3)).sum::<usize>());
        if n + more > MAX_COUNT || bytes + size > MAX_TOTAL {
            (n, bytes, from) = (0, 0, i);
        }
        (n, bytes) = (n + more, bytes + size);
    }
    msgs[..from].iter_mut().for_each(|m| leave_out(m, "too many in one conversation", |_| true));
}

/// A PNG that is whole as far as `check` looks, for tests.
#[doc(hidden)]
pub fn sample(side: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    b.extend(side.to_be_bytes().iter().chain(&side.to_be_bytes()).chain(&[8, 2, 0, 0, 0]));
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_say_what_a_picture_is() {
        assert_eq!(check(&sample(40)).unwrap(), "PNG image, 40x40 pixels, 1 KB");
        let gif = b"GIF89a\x03\0\x05\0rest";
        // A comment segment, padding, then a progressive frame header.
        let jpg = b"\xff\xd8\xff\xfe\0\x04hi\xff\xff\xc2\0\x11\x08\0\x05\0\x03\x03";
        let mut vp8 = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a".to_vec();
        vp8.extend([3, 0, 5, 0]);
        let vp8l = b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f\x02\x00\x01\x00";
        let vp8x = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0\x02\0\0\x04\0\0";
        for (b, ext) in [(&gif[..], "gif"), (&jpg[..], "jpg"), (&vp8[..], "webp"), (&vp8l[..], "webp"), (&vp8x[..], "webp")] {
            assert_eq!((kind(b), size(b)), (Some(ext), Some((3, 5))), "{b:?}");
        }
        for not in [&b"<svg xmlns=\"x\"/>"[..], b"%PDF-1.7", b"", b"RIFF\0\0\0\0WAVEfmt "] {
            assert!(check(not).unwrap_err().to_string().starts_with("only PNG"), "{not:?}");
        }
        for cut in [&sample(40)[..18], &jpg[..12], b"\xff\xd8\xff", b"RIFF\0\0\0\0WEBPVP8X"] {
            assert_eq!(check(cut).unwrap_err().to_string(), "the image is damaged", "{cut:?}");
        }
    }

    #[test]
    fn limits_say_what_is_too_much() {
        let of = |len: usize| [sample(9), vec![0; len - sample(9).len()]].concat();
        let e = |r: Result<()>| r.unwrap_err().to_string();
        assert!(check(&of(MAX_BYTES)).is_ok());
        assert_eq!(e(check_all(&[of(MAX_BYTES + 100_000)])), "the image has 7.6 MB, and the limit is 7.5 MB");
        assert_eq!(e(check_all(&[sample(8001)])), "the image is 8001x8001 pixels, and the limit is 8000 on a side");
        assert_eq!(e(check_all(&vec![sample(9); 21])), "21 images in one message, and the limit is 20");
        assert_eq!(e(check_all(&vec![of(7_000_000); 3])), "the images of this message have 21.0 MB together, and the limit is 20.0 MB");
        let url = format!("data:image/gif;base64,{}", STANDARD.encode(sample(9)));
        assert_eq!(decode(&[url]).unwrap(), [sample(9)], "the claimed type doesn't count");
        assert!(decode(&["data:image/png;base64,???".into()]).is_err());
    }

    #[test]
    fn a_log_cannot_point_outside_its_folder() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("secret.png"), sample(9)).unwrap();
        for bad in ["../secret.png", "../../etc/passwd", "", "0123456789abcdef0123456789abcdef.txt"] {
            assert!(Image::open(d.path(), bad).data().is_none(), "{bad}");
        }
        let i = Image::save(d.path(), &sample(9)).unwrap();
        assert_eq!(Image::open(d.path(), &i.file).data(), i.data());
    }

    #[test]
    fn a_long_conversation_keeps_its_newest_pictures_and_a_steady_start() {
        let d = tempfile::tempdir().unwrap();
        let i = Image::save(d.path(), &sample(9)).unwrap();
        let sent = |n: usize| {
            let mut v = vec![Msg::User("look".into(), vec![i.clone()]); n];
            fit(&mut v);
            v.iter().map(count).collect::<Vec<_>>()
        };
        assert_eq!(sent(20), [1; 20]);
        assert_eq!(sent(21), [vec![0; 20], vec![1]].concat());
        assert_eq!(sent(40), [[0; 20], [1; 20]].concat(), "the same 20 stay out until it is full again");
    }
}
