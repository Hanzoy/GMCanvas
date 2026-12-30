use clipboard_win::{is_format_avail, raw, register_format, Clipboard};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Component, Path, PathBuf, Prefix};

const VIDEO_URI: &str = "data-lark-video-uri=\"imkey://";
const MISSING: &str = "找不到飞书视频的本地文件，请先下载视频，再拖入输入框。";

#[derive(Deserialize)]
struct Video {
    key: String,
    name: String,
    path: PathBuf,
}

// Feishu publishes the video IDs in HTML and the local paths in a separate
// Chromium editor fragment. Read both while holding the same clipboard.
pub(super) fn video_paths() -> Result<Vec<PathBuf>, String> {
    let Some(html) = register_format("HTML Format") else {
        return Ok(Vec::new());
    };
    if !is_format_avail(html.get()) {
        return Ok(Vec::new());
    }
    let clipboard = Clipboard::new_attempts(10).map_err(|e| format!("无法读取剪贴板：{e}"))?;
    let mut markup = Vec::new();
    if raw::get_vec(html.get(), &mut markup).is_err() {
        return Ok(Vec::new());
    }
    let markup = String::from_utf8_lossy(&markup);
    if !markup.contains(VIDEO_URI) {
        return Ok(Vec::new());
    }
    let custom = register_format("Chromium Web Custom MIME Data Format").ok_or(MISSING)?;
    let mut data = Vec::new();
    raw::get_vec(custom.get(), &mut data).map_err(|_| MISSING)?;
    drop(clipboard);
    local_videos(&markup, &data).ok_or_else(|| MISSING.to_owned())
}

fn local_videos(markup: &str, data: &[u8]) -> Option<Vec<PathBuf>> {
    let fragment = editor_fragment(data)?;
    let videos: Vec<Video> = fragment["deltas"]
        .as_object()?
        .values()
        .filter_map(|delta| delta["ops"].as_array())
        .flatten()
        .filter_map(|op| {
            let media = op.pointer("/attributes/media")?.as_str()?;
            serde_json::from_str(media).ok()
        })
        .collect();
    let mut paths = Vec::new();
    for tag in markup.split(VIDEO_URI).skip(1) {
        let (key, _) = tag.split_once('"')?;
        let video = videos.iter().find(|v| v.key == key)?;
        let path = &video.path;
        if !local_drive(path)
            || !super::is_video(path)
            || path.file_name()?.to_str()? != video.name
            || !path.is_file()
        {
            return None;
        }
        paths.push(path.clone());
    }
    Some(paths)
}

fn local_drive(path: &Path) -> bool {
    path.is_absolute()
        && matches!(
            path.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))
        )
}

// Chromium Pickle stores a byte count, a pair count, then length-prefixed
// UTF-16 strings aligned to four bytes.
fn editor_fragment(mut data: &[u8]) -> Option<Value> {
    fn word(data: &mut &[u8]) -> Option<usize> {
        let (n, rest) = data.split_first_chunk::<4>()?;
        *data = rest;
        Some(u32::from_le_bytes(*n) as usize)
    }
    let size = word(&mut data)?;
    data = data.get(..size)?;
    let count = word(&mut data)?;
    let mut string = || {
        let len = word(&mut data)?.checked_mul(2)?;
        let (pairs, _) = data.get(..len)?.as_chunks::<2>();
        let units = pairs.iter().copied().map(u16::from_le_bytes);
        data = data.get(len.checked_next_multiple_of(4)?..)?;
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok()
    };
    for _ in 0..count {
        let key = string()?;
        let value = string()?;
        if key == "application/x-editor-kit-fragment" {
            return serde_json::from_str(&value).ok();
        }
    }
    None
}
