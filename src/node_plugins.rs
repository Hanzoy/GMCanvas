mod registry;
pub(crate) use registry::Registry;

use crate::settings::controls::Symbol;
use eframe::egui;
use rhai::{Dynamic, Engine, Scope, AST};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    hash::{Hash, Hasher},
    io::Read,
    path::Path,
    sync::{Arc, OnceLock},
};

const MAX_FILE: usize = 1024 * 1024;

// Scripts only receive the current node or an explicitly imported file. No
// module loader, filesystem, command runner or agent settings are registered.
fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut engine = Engine::new();
        engine
            .disable_symbol("eval")
            .set_max_operations(100_000)
            .set_max_call_levels(16)
            .set_max_expr_depths(48, 24)
            .set_max_variables(128)
            .set_max_functions(32)
            .set_max_string_size(MAX_FILE * 2)
            .set_max_array_size(8192)
            .set_max_map_size(512)
            .on_print(|_| {})
            .on_debug(|_, _, _| {});
        engine
    })
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Source {
    Line(String),
    Lines(Vec<String>),
}

#[derive(Clone, Deserialize)]
#[serde(try_from = "Source")]
struct Script {
    ast: AST,
    hash: u64,
}

impl TryFrom<Source> for Script {
    type Error = String;

    fn try_from(source: Source) -> Result<Self, String> {
        let code = match source {
            Source::Line(line) => line,
            Source::Lines(lines) => lines.join("\n"),
        };
        Ok(Self {
            ast: engine().compile(&code).map_err(|e| e.to_string())?,
            hash: egui::util::hash(&code),
        })
    }
}

impl Hash for Script {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash.hash(state);
    }
}

#[derive(Deserialize)]
pub(crate) struct Package {
    pub id: String,
    pub name: String,
    pub nodes: Vec<Definition>,
}

impl Package {
    fn parse(raw: &str) -> Result<Self, String> {
        let package: Self =
            serde_json::from_str(raw).map_err(|e| format!("无法读取画布插件：{e}"))?;
        if package.id.trim().is_empty()
            || package.nodes.is_empty()
            || package.nodes.iter().any(|n| n.id.trim().is_empty())
        {
            return Err("画布插件需要插件 ID 和至少一个带 ID 的节点。".into());
        }
        Ok(package)
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct Definition {
    pub id: String,
    #[serde(default)]
    pub files: Vec<String>,
    pub default_text: Option<String>,
    pub title: Option<String>,
    menu: Option<String>,
    icon: Option<String>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    parse: Option<Script>,
    render: Option<Render>,
}

#[derive(Clone, Deserialize)]
#[serde(try_from = "Source")]
enum Render {
    Native,
    Script(Arc<Script>),
}

impl TryFrom<Source> for Render {
    type Error = String;
    fn try_from(source: Source) -> Result<Self, String> {
        match source {
            Source::Line(code) if code == "native" => Ok(Self::Native),
            code => Ok(Self::Script(Arc::new(Script::try_from(code)?))),
        }
    }
}

impl Definition {
    // Apply only supplied fields, so a small visual override keeps the parser
    // and behavior registered by the plugin underneath.
    fn inherit(&mut self, base: &Self) {
        self.title = self.title.take().or_else(|| base.title.clone());
        self.menu = self.menu.take().or_else(|| base.menu.clone());
        self.icon = self.icon.take().or_else(|| base.icon.clone());
        self.width = self.width.or(base.width);
        self.height = self.height.or(base.height);
        self.default_text = self
            .default_text
            .take()
            .or_else(|| base.default_text.clone());
        self.parse = self.parse.take().or_else(|| base.parse.clone());
        self.render = self.render.take().or_else(|| base.render.clone());
    }

    pub fn initial_text(&self) -> String {
        self.default_text.clone().unwrap_or_default()
    }

    pub fn menu(&self) -> &str {
        self.menu
            .as_deref()
            .or(self.title.as_deref())
            .unwrap_or(match self.id.as_str() {
                "chat" => "新建 Agent 会话",
                "text" => "文字节点",
                "image" => "图片节点",
                id => id,
            })
    }

    pub fn icon(&self) -> Symbol {
        match self.icon.as_deref().unwrap_or(&self.id) {
            "text" => Symbol::Text,
            "image" => Symbol::Image,
            "plus" | "chat" => Symbol::Plus,
            "check" => Symbol::Check,
            "edit" => Symbol::Edit,
            "bolt" => Symbol::Bolt,
            "plug" => Symbol::Plug,
            _ => Symbol::Package,
        }
    }

    pub fn custom_view(&self) -> bool {
        matches!(self.render, Some(Render::Script(_)))
    }

    pub fn read_file(&self, path: &Path) -> Result<String, String> {
        let mut data = Vec::new();
        let file = File::open(path).map_err(|e| e.to_string())?;
        file.take(MAX_FILE as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() > MAX_FILE {
            return Err("节点文件超过 1 MiB，请使用较小的文件。".into());
        }
        let bytes = data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&data);
        let Some(script) = &self.parse else {
            return std::str::from_utf8(bytes)
                .map(|s| s.replace("\r\n", "\n"))
                .map_err(|_| "文件不是 UTF-8 文本，需要插件提供解析脚本。".into());
        };
        let mut file = rhai::Map::new();
        file.insert(
            "name".into(),
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
                .into(),
        );
        file.insert(
            "text".into(),
            String::from_utf8_lossy(bytes).into_owned().into(),
        );
        file.insert("bytes".into(), Dynamic::from_blob(data));
        let mut scope = Scope::new();
        scope.push("file", file);
        engine()
            .eval_ast_with_scope::<String>(&mut scope, &script.ast)
            .map_err(|e| e.to_string())
    }

    pub fn view(
        &self,
        ctx: &egui::Context,
        node: Input<'_>,
    ) -> Option<Arc<Result<Vec<Block>, String>>> {
        type Views = egui::cache::FrameCache<Arc<Result<Vec<Block>, String>>, Renderer>;
        let Render::Script(script) = self.render.as_ref()? else {
            return None;
        };
        Some(ctx.memory_mut(|m| m.caches.cache::<Views>().get((script.as_ref(), node))))
    }
}

#[derive(Clone, Copy, Default, Hash, Serialize)]
pub(crate) struct Input<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub text: &'a str,
    pub name: &'a str,
    pub agent: &'a str,
    pub question: &'a str,
    pub draft: &'a str,
    pub turns: usize,
    pub running: bool,
    pub dark: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Block {
    Native,
    Heading {
        text: String,
    },
    Text {
        text: String,
    },
    Muted {
        text: String,
    },
    Markdown {
        text: String,
    },
    Image {
        #[serde(default)]
        crop: bool,
    },
    Progress {
        value: f32,
    },
    Divider,
    Button {
        label: String,
        set: String,
    },
}

#[derive(Default)]
struct Renderer;

impl egui::cache::ComputerMut<(&Script, Input<'_>), Arc<Result<Vec<Block>, String>>> for Renderer {
    fn compute(&mut self, (script, node): (&Script, Input<'_>)) -> Arc<Result<Vec<Block>, String>> {
        Arc::new((|| {
            let input = rhai::serde::to_dynamic(node).map_err(|e| e.to_string())?;
            let mut scope = Scope::new();
            scope.push_dynamic("node", input);
            let output = engine()
                .eval_ast_with_scope::<Dynamic>(&mut scope, &script.ast)
                .map_err(|e| e.to_string())?;
            let blocks: Vec<Block> =
                rhai::serde::from_dynamic(&output).map_err(|e| e.to_string())?;
            if blocks.len() > 128 {
                return Err("节点最多可显示 128 个组件。".into());
            }
            Ok(blocks)
        })())
    }
}
