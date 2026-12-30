use super::{Definition, Package};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

pub(crate) struct Registry {
    bundled: Package,
    installed: Vec<(Package, String)>,
    resolved: HashMap<String, Definition>,
}

impl Default for Registry {
    fn default() -> Self {
        let mut registry = Self {
            bundled: Package::parse(include_str!("../../plugins/canvas-defaults.json"))
                .expect("bundled canvas nodes"),
            installed: Vec::new(),
            resolved: HashMap::new(),
        };
        registry.resolve();
        registry
    }
}

// Keep the original manifests in app.ron. Compiled renderers and the current
// version of the bundled nodes are rebuilt locally when settings are opened.
impl Serialize for Registry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.installed.iter().map(|(_, raw)| raw))
    }
}

impl<'de> Deserialize<'de> for Registry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut registry = Self::default();
        for raw in Vec::<String>::deserialize(deserializer)? {
            // A broken manifest must not prevent loading the other plugins or accounts.
            let _ = registry.install(&raw);
        }
        Ok(registry)
    }
}

impl Registry {
    pub(crate) fn installed(&self) -> impl Iterator<Item = (&str, &str, usize)> {
        self.installed
            .iter()
            .map(|(p, _)| (p.id.as_str(), p.name.as_str(), p.nodes.len()))
    }

    pub(crate) fn install(&mut self, raw: &str) -> Result<String, String> {
        let package = Package::parse(raw.trim_start_matches('\u{feff}'))?;
        if package.id == self.bundled.id {
            return Err("此插件 ID 由 GMCanvas 保留。请更换插件 ID，保留要覆盖的节点 ID。".into());
        }
        let updated = self.installed.iter().any(|(p, _)| p.id == package.id);
        let verb = if updated { "已更新" } else { "已安装" };
        let message = format!("{verb}画布插件「{}」。", package.name);
        self.installed.retain(|(p, _)| p.id != package.id);
        self.installed.push((package, raw.to_owned()));
        self.resolve();
        Ok(message)
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.installed.retain(|(p, _)| p.id != id);
        self.resolve();
    }

    fn definitions(&self) -> impl DoubleEndedIterator<Item = &Definition> {
        self.bundled
            .nodes
            .iter()
            .chain(self.installed.iter().flat_map(|(p, _)| &p.nodes))
    }

    fn resolve(&mut self) {
        let mut nodes = HashMap::new();
        for mut def in self.definitions().cloned() {
            if let Some(base) = nodes.get(&def.id) {
                def.inherit(base);
            }
            nodes.insert(def.id.clone(), def);
        }
        self.resolved = nodes;
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Definition> {
        self.resolved.get(id)
    }

    pub(crate) fn nodes(&self) -> impl Iterator<Item = &Definition> {
        // The first declaration fixes the menu slot, the latest supplies its contents.
        let mut seen = HashSet::new();
        self.definitions()
            .filter(move |d| seen.insert(d.id.as_str()))
            .filter_map(|d| self.get(&d.id))
    }

    pub(crate) fn for_file(&self, path: &Path) -> Option<&Definition> {
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        let full = path.to_string_lossy().replace('\\', "/").to_lowercase();
        let mut exact = None;
        let mut seen = HashSet::new();
        let mut suffix = None;
        let mut longest = 0;
        // A visual override can inherit its node's original file associations.
        // Visit newer packages first so they win ties, including exact names.
        for node in self.definitions().rev() {
            if node.files.is_empty() || !seen.insert(node.id.as_str()) {
                continue;
            }
            for rule in &node.files {
                let rule = rule.replace('\\', "/").to_lowercase();
                if rule.contains('/') {
                    if full == rule {
                        return self.get(&node.id);
                    }
                } else if rule.starts_with('.') {
                    if rule.len() > longest && name.ends_with(&rule) {
                        suffix = Some(node.id.as_str());
                        longest = rule.len();
                    }
                } else if name == rule && exact.is_none() {
                    exact = Some(node.id.as_str());
                }
            }
        }
        self.get(exact.or(suffix)?)
    }
}
