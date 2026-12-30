use crate::{agents, composer::Node, ProjectCanvas, CANVASES};
use eframe::{egui::Context, Storage};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

const QUIET: Duration = Duration::from_millis(350);
const MAX_DELAY: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(3);

type Canvases = HashMap<PathBuf, ProjectCanvas>;
const UNREADABLE: &str = "无法读取旧版画布，已保留原始记录。请检查 GMCanvas 数据目录中的 app.ron。";

enum Migration {
    None,
    Pending,
    Unreadable,
}

pub(crate) struct CanvasStore {
    dir: PathBuf,
    pending: HashMap<PathBuf, (Instant, Instant)>,
    writer: Option<JoinHandle<Vec<(PathBuf, String)>>>,
    migration: Migration,
}

impl CanvasStore {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            pending: HashMap::new(),
            writer: None,
            migration: Migration::None,
        }
    }

    // During an interrupted migration, a project file may already contain newer edits.
    pub fn migrate(
        &mut self,
        storage: &dyn Storage,
        settings: &agents::Settings,
    ) -> (Canvases, Option<String>) {
        let Some(mut canvases) = ProjectCanvas::load(storage, settings) else {
            self.migration = Migration::Unreadable;
            return (Canvases::new(), Some(UNREADABLE.into()));
        };
        if !canvases.is_empty() {
            self.migration = Migration::Pending;
        }
        let mut error = None;
        canvases.retain(|root, _| match self.read(root) {
            Ok(None) => {
                self.mark(root);
                true
            }
            Ok(Some(_)) => false,
            Err(message) => {
                self.migration = Migration::None;
                error = Some(message);
                false
            }
        });
        (canvases, error)
    }

    pub fn retire_legacy(&mut self, storage: &mut dyn Storage) {
        if matches!(self.migration, Migration::Pending)
            && self.writer.is_none()
            && self.pending.is_empty()
        {
            // eframe keeps old keys in app.ron even if App::save stops writing them.
            storage.set_string("project_conversations", "{}".into());
            storage.set_string(CANVASES, "{}".into());
            self.migration = Migration::None;
        }
    }

    fn read(&self, root: &Path) -> Result<Option<ProjectCanvas>, String> {
        let path = file_path(&self.dir, root);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("无法读取画布 {}：{e}", path.display())),
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("无法打开画布 {}：{e}", path.display()))
    }

    pub fn open(&mut self, canvases: &mut Canvases, root: &Path) -> Result<(), String> {
        if !canvases.contains_key(root) {
            let canvas = match self.read(root)? {
                Some(canvas) => canvas,
                None if matches!(self.migration, Migration::Unreadable) => {
                    return Err(UNREADABLE.into())
                }
                None => ProjectCanvas::default(),
            };
            canvases.insert(root.to_owned(), canvas);
        }
        Ok(())
    }

    pub fn mark(&mut self, root: &Path) {
        let now = Instant::now();
        if let Some((first, due)) = self.pending.get_mut(root) {
            *due = (now + QUIET).min(*first + MAX_DELAY);
        } else {
            self.pending.insert(root.to_owned(), (now, now + QUIET));
        }
    }

    // One writer preserves ordering. Edits made during a write stay pending for
    // the next batch, without a queue of increasingly stale snapshots.
    pub fn update(&mut self, ctx: &Context, canvases: &Canvases) -> Option<String> {
        if self.writer.as_ref().is_some_and(|w| !w.is_finished()) {
            ctx.request_repaint_after(Duration::from_millis(100));
            return None;
        }
        let error = self.collect(canvases);
        let now = Instant::now();
        let mut batch = Vec::new();
        self.pending.retain(|root, (_, due)| {
            if *due > now {
                ctx.request_repaint_after(*due - now);
                return true;
            }
            batch.push((root.clone(), canvases[root].snapshot()));
            false
        });
        if !batch.is_empty() {
            let dir = self.dir.clone();
            self.writer = Some(thread::spawn(move || {
                batch
                    .into_iter()
                    .filter_map(|(root, canvas)| {
                        write(&dir, &root, &canvas).err().map(|e| (root, e))
                    })
                    .collect()
            }));
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        error
    }

    fn collect(&mut self, canvases: &Canvases) -> Option<String> {
        let writer = self.writer.take()?;
        let failures = writer.join().unwrap_or_else(|_| {
            canvases
                .keys()
                .map(|root| (root.clone(), "画布保存线程已中断".into()))
                .collect()
        });
        let now = Instant::now();
        let mut error = None;
        for (root, message) in failures {
            self.pending.entry(root).or_insert((now, now + RETRY));
            error = Some(message);
        }
        error
    }

    // Called on exit, including an automatic restart. No further edits can race this write.
    pub fn finish(&mut self, canvases: &Canvases) -> Result<(), String> {
        self.collect(canvases);
        let mut result = Ok(());
        self.pending.retain(|root, _| {
            if let Err(error) = write(&self.dir, root, &canvases[root]) {
                result = Err(error);
                return true;
            }
            false
        });
        result
    }
}

impl ProjectCanvas {
    fn snapshot(&self) -> Self {
        Self {
            view: self.view,
            nodes: self.nodes.iter().map(Node::snapshot).collect(),
            cards: self.cards.clone(),
            ..Default::default()
        }
    }
}

fn file_path(dir: &Path, root: &Path) -> PathBuf {
    let key = Sha256::digest(root.as_os_str().as_encoded_bytes());
    dir.join(format!("{key:x}.json"))
}

fn write(dir: &Path, root: &Path, canvas: &ProjectCanvas) -> Result<(), String> {
    let save = || -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(&serde_json::to_vec(canvas)?)?;
        temp.as_file().sync_all()?;
        temp.persist(file_path(dir, root))?;
        Ok(())
    };
    save().map_err(|e| format!("无法保存画布「{}」：{e}", root.display()))
}
