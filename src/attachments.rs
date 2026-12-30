use eframe::egui::{self, Event, RawInput, Rect, Ui};
use image::{
    codecs::png::{CompressionType, FilterType, PngEncoder},
    ImageEncoder, ImageFormat, RgbaImage,
};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(windows)]
mod lark;

thread_local! {
    #[cfg(windows)]
    static SHORTCUT: Cell<bool> = const { Cell::new(false) };
    #[cfg(not(windows))]
    static TEXT_PASTE: Cell<bool> = const { Cell::new(false) };
    static PASTE: Cell<bool> = const { Cell::new(false) };
}

// egui-winit consumes the key press even when there is no text to paste.
#[cfg(windows)]
pub fn paste_hook() -> eframe::EventLoopBuilderHook {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{GetFocus, GetKeyState, VK_CONTROL, VK_INSERT, VK_SHIFT, VK_V},
        WindowsAndMessaging::{MSG, WM_KEYDOWN, WM_MOUSEMOVE},
    };
    use winit::platform::windows::EventLoopBuilderExtWindows;

    Box::new(|builder| {
        builder.with_msg_hook(|ptr| {
            // winit passes a pointer to the current UI thread's MSG.
            unsafe {
                let msg = &*ptr.cast::<MSG>();
                if msg.message == WM_MOUSEMOVE && crate::text_drop::export(msg) {
                    return true;
                }
                if msg.message == WM_KEYDOWN
                    && msg.lParam & (1 << 30) == 0
                    && msg.hwnd == GetFocus()
                {
                    let key = msg.wParam as u16;
                    let ctrl = GetKeyState(VK_CONTROL.into()) < 0;
                    if (key == VK_V && ctrl)
                        || (key == VK_INSERT && !ctrl && GetKeyState(VK_SHIFT.into()) < 0)
                    {
                        SHORTCUT.set(true);
                    }
                }
            }
            false
        });
    })
}

pub fn prepare_paste(raw: &mut RawInput) {
    #[cfg(windows)]
    let requested = SHORTCUT.replace(false);
    #[cfg(not(windows))]
    let requested = {
        // A copied browser image may also produce a text paste on key-down.
        // Only fall back to key-up for image-only clipboard contents.
        let mut requested = false;
        for event in &raw.events {
            match event {
                Event::Paste(_) => {
                    TEXT_PASTE.set(true);
                    requested = true;
                }
                Event::Key {
                    key: eframe::egui::Key::V,
                    pressed: false,
                    modifiers,
                    ..
                } => {
                    requested |= !TEXT_PASTE.replace(false) && modifiers.command;
                }
                Event::WindowFocused(false) => TEXT_PASTE.set(false),
                _ => {}
            }
        }
        requested
    };
    // Expire unclaimed pastes each frame, including when settings have focus.
    PASTE.set(raw.focused && requested);
}

pub fn paste_requested(ui: &Ui) -> bool {
    PASTE.get() || ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Paste(_))))
}

fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

pub fn is_audio(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "mp3"
            | "wav"
            | "m4a"
            | "ogg"
            | "flac"
            | "aac"
            | "opus"
            | "aif"
            | "aiff"
            | "wma"
            | "weba"
            | "amr"
    )
}

pub fn is_video(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "mp4"
            | "webm"
            | "mov"
            | "mkv"
            | "avi"
            | "mpeg"
            | "mpg"
            | "m4v"
            | "wmv"
            | "flv"
            | "3gp"
            | "m2ts"
    )
}

// Codex 0.172 accepts localAudio up to 50 MiB. Other media remain file references.
pub fn codex_audio(path: &Path) -> bool {
    let ext = extension(path);
    if !matches!(ext.as_str(), "mp3" | "wav" | "m4a" | "ogg" | "webm")
        || !path.metadata().is_ok_and(|m| m.len() <= 50 * 1024 * 1024)
    {
        return false;
    }
    if ext != "webm" {
        return true;
    }
    // WebM can contain video. Only send it as audio when the track headers
    // identify an audio codec and no video codec.
    use std::io::Read;
    let mut header = Vec::new();
    if fs::File::open(path)
        .and_then(|file| file.take(64 * 1024).read_to_end(&mut header))
        .is_err()
    {
        return false;
    }
    let has_track = |id: &[u8]| header.windows(id.len()).any(|w| w == id);
    (has_track(b"A_OPUS") || has_track(b"A_VORBIS"))
        && !has_track(b"V_VP8")
        && !has_track(b"V_VP9")
        && !has_track(b"V_AV1")
}

pub fn is_image(path: &Path) -> bool {
    ImageFormat::from_path(path).is_ok_and(|f| f.reading_enabled())
}

// Keep original paths for documents and media. In particular, attaching a
// video should not copy it into memory or duplicate it on disk.
pub(crate) fn import_files(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    paths
        .into_iter()
        .map(|path| {
            if !path.is_file() {
                return Err(format!("无法添加文件 {}", path.display()));
            }
            if is_image(&path) {
                import_image(&path)
            } else {
                Ok(path)
            }
        })
        .collect()
}

pub fn pick_files() -> Result<Vec<PathBuf>, String> {
    let paths = rfd::FileDialog::new()
        .set_title("添加文件")
        .pick_files()
        .unwrap_or_default();
    import_files(paths)
}

pub fn drop_position(ui: &Ui, rect: Rect) -> Option<egui::Pos2> {
    if !ui.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty()) {
        return None;
    }
    // Use the OLE event position even when the pointer has moved since release.
    #[cfg(windows)]
    let pointer =
        crate::text_drop::file_position(ui.ctx()).or_else(|| ui.input(|i| i.pointer.hover_pos()));
    #[cfg(not(windows))]
    let pointer = ui.input(|i| i.pointer.hover_pos());
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(16));
    pointer.filter(|&p| {
        let transform = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default();
        (transform * rect.intersect(ui.clip_rect())).contains(p)
            && ui.ctx().layer_id_at(p) == Some(ui.layer_id())
    })
}

pub fn dropped_paths(ui: &Ui) -> Result<Vec<PathBuf>, String> {
    let files = ui.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
    files
        .into_iter()
        .map(|f| f.path.ok_or_else(|| "拖入的文件没有本地路径".to_owned()))
        .collect()
}

pub fn dropped_files(ui: &Ui) -> Result<Vec<PathBuf>, String> {
    import_files(dropped_paths(ui)?)
}

pub enum CanvasPaste {
    Files(Vec<PathBuf>),
    Image(PathBuf),
    Selection(String),
    Text,
}

pub fn canvas_paste(ui: &Ui) -> Result<CanvasPaste, String> {
    if !PASTE.replace(false) {
        return Ok(CanvasPaste::Text);
    }
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("无法打开剪贴板：{e}"))?;
    let files = clipboard.get().file_list().unwrap_or_default();
    let content = if !files.is_empty() {
        // File handlers see the original names, including extensions.
        CanvasPaste::Files(files)
    } else if let Some(path) = clipboard_images(&mut clipboard, files, 1)?.pop() {
        // A bitmap already has a stored PNG. Don't decode and encode it again.
        CanvasPaste::Image(path)
    } else {
        return Ok(CanvasPaste::Text);
    };
    ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Paste(_))));
    Ok(content)
}

pub fn paste(ui: &Ui, from_menu: bool) -> Result<Vec<PathBuf>, String> {
    if !PASTE.replace(false) && !from_menu {
        return Ok(Vec::new());
    }
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("无法打开剪贴板：{e}"))?;
    let paths = clipboard_attachments(&mut clipboard);
    if !matches!(&paths, Ok(files) if files.is_empty()) {
        // Media may also publish a text placeholder, even if the file is missing.
        ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Paste(_))));
    } else if from_menu {
        if let Ok(text) = clipboard.get_text() {
            ui.input_mut(|i| i.events.push(Event::Paste(text.replace("\r\n", "\n"))));
        }
    }
    paths
}

fn clipboard_attachments(clipboard: &mut arboard::Clipboard) -> Result<Vec<PathBuf>, String> {
    let files = clipboard.get().file_list().unwrap_or_default();
    if !files.is_empty() {
        return import_files(files);
    }
    #[cfg(windows)]
    {
        let videos = lark::video_paths()?;
        if !videos.is_empty() {
            return Ok(videos);
        }
    }
    clipboard_images(clipboard, files, usize::MAX)
}

pub fn pick_image() -> Result<Option<PathBuf>, String> {
    rfd::FileDialog::new()
        .set_title("选择图片")
        .add_filter("图片", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
        .pick_file()
        .as_deref()
        .map(import_image)
        .transpose()
}

pub fn paste_image(ui: &Ui, from_menu: bool) -> Result<Option<PathBuf>, String> {
    if !PASTE.replace(false) && !from_menu {
        return Ok(None);
    }
    ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Paste(_))));
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("无法打开剪贴板：{e}"))?;
    let files = clipboard.get().file_list().unwrap_or_default();
    let path = clipboard_images(&mut clipboard, files, 1)?
        .pop()
        .ok_or("剪贴板中没有可粘贴的图片")?;
    Ok(Some(path))
}

pub fn import_image(path: &Path) -> Result<PathBuf, String> {
    let image = image::open(path).map_err(|e| format!("无法读取图片 {}：{e}", path.display()))?;
    save(image.into_rgba8())
}

pub(crate) fn import_generated(data: &str) -> Result<PathBuf, String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let data = data.split_once(";base64,").map_or(data, |(_, bytes)| bytes);
    let bytes = STANDARD.decode(data).map_err(|_| "生成图片数据不完整")?;
    let image = image::load_from_memory(&bytes).map_err(|_| "无法读取生成的图片")?;
    save(image.into_rgba8())
}

fn clipboard_images(
    clipboard: &mut arboard::Clipboard,
    files: Vec<PathBuf>,
    limit: usize,
) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for path in files {
        if is_image(&path) && path.is_file() {
            paths.push(import_image(&path)?);
            if paths.len() == limit {
                break;
            }
        }
    }
    if paths.is_empty() {
        let image = match clipboard.get_image() {
            Ok(image) => image,
            Err(arboard::Error::ContentNotAvailable) => return Ok(paths),
            Err(e) => return Err(format!("无法读取剪贴板图片：{e}")),
        };
        let pixels = RgbaImage::from_raw(
            image.width as u32,
            image.height as u32,
            image.bytes.into_owned(),
        )
        .ok_or("无法读取剪贴板像素")?;
        paths.push(save(pixels)?);
    }
    Ok(paths)
}

fn save(image: RgbaImage) -> Result<PathBuf, String> {
    let dir = eframe::storage_dir("GMCanvas")
        .ok_or("无法定位 GMCanvas 的数据目录")?
        .join("attachments");
    store(&dir, &image).map_err(|e| format!("无法保存图片：{e}"))
}

fn store(dir: &Path, image: &RgbaImage) -> image::ImageResult<PathBuf> {
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter)
        .write_image(
            image,
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )?;
    let path = dir.join(format!("{:x}.png", Sha256::digest(&png)));
    if !path.is_file() {
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&png)?;
        temp.persist(&path).map_err(|e| e.error)?;
    }
    Ok(path)
}
