use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

const MARKER_NAME: &str = "project.gmcanvas";
const MARKER_CONTENT: &[u8] = b"GMCanvas 1\n";

pub fn open_folder(path: &Path, create: bool) -> Result<PathBuf, String> {
    let folder = path
        .canonicalize()
        .map_err(|err| format!("无法打开目录「{}」：{err}", path.display()))?;
    if !folder.is_dir() {
        return Err("请选择一个目录。".into());
    }

    let marker = folder.join(MARKER_NAME);
    match read_marker(&marker) {
        Ok(()) => return Ok(folder),
        Err(err) if err.kind() == ErrorKind::NotFound && create => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(format!(
                "项目标记 {MARKER_NAME} 已丢失，请重新选择项目目录。"
            ));
        }
        Err(err) => return Err(format!("无法打开项目：{err}")),
    }

    let mut pending =
        NamedTempFile::new_in(&folder).map_err(|err| format!("无法在所选文件夹创建项目：{err}"))?;
    pending
        .write_all(MARKER_CONTENT)
        .and_then(|()| pending.as_file().sync_all())
        .map_err(|err| format!("无法写入项目标记：{err}"))?;
    match pending.persist_noclobber(&marker) {
        Ok(_) => {}
        Err(err) if err.error.kind() == ErrorKind::AlreadyExists => {
            read_marker(&marker).map_err(|err| format!("无法打开项目：{err}"))?;
        }
        Err(err) => return Err(format!("无法在所选目录创建 {MARKER_NAME}：{err}")),
    }
    Ok(folder)
}

fn read_marker(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("同名的 {MARKER_NAME} 不是普通文件。"),
        ));
    }
    let mut contents = Vec::new();
    File::open(path)?
        .take(MARKER_CONTENT.len() as u64 + 1)
        .read_to_end(&mut contents)?;
    if contents != MARKER_CONTENT {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("{MARKER_NAME} 的内容与当前项目格式不符。"),
        ));
    }
    Ok(())
}
