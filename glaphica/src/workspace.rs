use glaphica_lua::Document;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
    sync::{Arc, Weak},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::image_file::{read_exr, write_exr};
use glaphica_render::{
    gpu::GpuImage,
    storage::{
        Color, Raster, ResourceId, ResourceInfo, ResourceStore, ResourceVersion,
        validate_dimensions,
    },
    stroke::Engine,
};

const CONFIG: &str = "glaphica.yaml";
const EMPTY_SCRIPT: &str =
    "return function(ctx)\n    return solid(640, 400, {0.96, 0.94, 0.88, 1})\nend\n";

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Config {
    script: Script,
    resources: BTreeMap<String, Resource>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Script {
    main: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ui: Option<PathBuf>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(untagged, deny_unknown_fields)]
enum Resource {
    File { file: PathBuf },
    Solid { solid: Solid },
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Solid {
    size: [u32; 2],
    color: Color,
}

impl Solid {
    fn raster(&self) -> Result<Raster, String> {
        let mut raster = Raster::new(self.size[0], self.size[1])?;
        let [r, g, b, a] = self.color;
        raster
            .pixels
            .fill([r * a, g * a, b * a, a].map(|v| half::f16::from_f32(v).to_f32()));
        Ok(raster)
    }
}

#[derive(Clone)]
struct Binding {
    id: ResourceId,
    saved: Weak<ResourceVersion>,
}

impl Binding {
    fn is_saved(&self, version: &Arc<ResourceVersion>) -> bool {
        self.saved.ptr_eq(&Arc::downgrade(version))
    }
}

pub struct Workspace {
    root: PathBuf,
    lease: Option<File>,
    config: Option<Config>,
    bindings: BTreeMap<String, Binding>,
}

impl Workspace {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        if fs::read_dir(&root)
            .map_err(|e| e.to_string())?
            .next()
            .is_none()
        {
            fs::create_dir(root.join("scripts")).map_err(|e| e.to_string())?;
            fs::write(root.join("scripts/main.lua"), EMPTY_SCRIPT).map_err(|e| e.to_string())?;
            fs::write(
                root.join(CONFIG),
                "script:\n  main: scripts/main.lua\nresources: {}\n",
            )
            .map_err(|e| e.to_string())?;
        }
        if !root.join(CONFIG).is_file() {
            return Err(format!(
                "nonempty workspace {} has no {CONFIG}",
                root.display()
            ));
        }
        Ok(Self {
            root,
            lease: None,
            config: None,
            bindings: BTreeMap::new(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn claim(&mut self) -> Result<(), String> {
        if self.lease.is_none() {
            self.lease = self.lock()?;
        }
        Ok(())
    }

    fn lock(&self) -> Result<Option<File>, String> {
        if self.lease.is_some() {
            return Ok(None);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("glaphica.yaml.lock"))
            .map_err(|e| e.to_string())?;
        file.try_lock().map_err(|_| {
            "workspace is already open; resource catalog changes require closing the editor"
                .to_owned()
        })?;
        Ok(Some(file))
    }

    fn parse(&self, text: &str) -> Result<Config, String> {
        let config: Config = serde_yaml_ng::from_str(text).map_err(|e| format!("{CONFIG}: {e}"))?;
        self.path(&config.script.main)?;
        if let Some(ui) = &config.script.ui {
            self.path(ui)?;
        }
        let mut files = HashSet::new();
        for (name, resource) in &config.resources {
            if name.trim().is_empty() {
                return Err("resource names must not be empty".into());
            }
            match resource {
                Resource::File { file } => {
                    let path = self.path(file)?;
                    if file.extension().is_none_or(|v| v != "exr") {
                        return Err(format!("resource '{name}': file must end in .exr"));
                    }
                    let identity = path.canonicalize().unwrap_or(path);
                    if !files.insert(identity) {
                        return Err(format!(
                            "resource '{name}': file is already bound to another name"
                        ));
                    }
                }
                Resource::Solid { solid } => {
                    validate_dimensions(solid.size[0], solid.size[1])?;
                    if !solid
                        .color
                        .iter()
                        .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    {
                        return Err(format!(
                            "resource '{name}': solid color must be finite RGBA in [0, 1]"
                        ));
                    }
                }
            }
        }
        Ok(config)
    }

    fn config_text(&self) -> Result<String, String> {
        fs::read_to_string(self.root.join(CONFIG)).map_err(|e| format!("{CONFIG}: {e}"))
    }

    pub fn read(&self) -> Result<String, String> {
        let _lock = self.lock()?;
        let config = match &self.config {
            Some(config) => config.clone(),
            None => self.parse(&self.config_text()?)?,
        };
        let path = self.path(&config.script.main)?;
        fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn has_ui_script(&self) -> bool {
        self.config.as_ref().is_some_and(|c| c.script.ui.is_some())
    }

    pub fn ui_source(&self) -> Result<String, String> {
        let config = self.config.as_ref().ok_or("workspace has not been loaded")?;
        match &config.script.ui {
            Some(relative) => {
                let path = self.path(relative)?;
                fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
            }
            None => Ok(include_str!("panels.lua").into()),
        }
    }

    pub fn resource_names(&self) -> impl Iterator<Item = (&str, ResourceId)> {
        self.bindings.iter().map(|(name, binding)| (name.as_str(), binding.id))
    }

    pub fn load(
        &mut self,
        engine: &mut Engine,
        source: &str,
    ) -> Result<(Document, GpuImage), String> {
        engine.require_idle()?;
        let _lock = self.lock()?;
        let config = match &self.config {
            Some(config) => config.clone(),
            None => self.parse(&self.config_text()?)?,
        };
        let mut resources = engine.resources.clone();
        let mut bindings = self.bindings.clone();
        for (name, resource) in &config.resources {
            if bindings.contains_key(name) {
                continue;
            }
            let raster = match resource {
                Resource::File { file } => read_exr(&self.path(file)?, None)?.ok_or_else(|| {
                    format!("resource '{name}' file does not exist: {}", file.display())
                })?,
                Resource::Solid { solid } => solid.raster()?,
            };
            let id = resources.resource(name, raster.width, raster.height)?;
            let version = engine.import_resource(&raster)?;
            let saved = Arc::downgrade(&version);
            resources.publish(id, version)?;
            bindings.insert(name.clone(), Binding { id, saved });
        }
        let document = Document::load(source, &config.script.main.to_string_lossy(), &resources)?;
        let frame = engine.render_snapshot(&document.image, &resources.snapshot())?;
        engine.resources = resources;
        self.bindings = bindings;
        self.config = Some(config);
        Ok((document, frame))
    }

    pub fn catalog(&self, resources: &ResourceStore) -> Vec<ResourceInfo> {
        let mut entries = resources.catalog();
        for entry in &mut entries {
            entry.dirty = !self.bindings[&entry.name].is_saved(&resources.get(entry.id).unwrap());
        }
        entries
    }

    pub fn save(&mut self, engine: &Engine, resource: Option<&str>) -> Result<usize, String> {
        engine.require_idle()?;
        let _lock = self.lock()?;
        let mut config = self.config.clone().ok_or("workspace has not been loaded")?;
        if let Some(name) = resource {
            if !self.bindings.contains_key(name) {
                return Err(format!("unknown resource '{name}'"));
            }
        }
        let mut saved = Vec::new();
        for (name, binding) in &self.bindings {
            let version = engine.resources.get(binding.id)?;
            if resource.is_some_and(|selected| selected != name)
                || (resource.is_none() && binding.is_saved(&version))
            {
                continue;
            }
            let file = match &config.resources[name] {
                Resource::File { file } => file.clone(),
                Resource::Solid { .. } => self.new_image_path(),
            };
            write_exr(&self.path(&file)?, &engine.read_resource(&version)?)?;
            config
                .resources
                .insert(name.clone(), Resource::File { file });
            saved.push((name.clone(), Arc::downgrade(&version)));
        }
        self.write_config(&config)?;
        let count = saved.len();
        for (name, version) in saved {
            self.bindings.get_mut(&name).unwrap().saved = version;
        }
        self.config = Some(config);
        Ok(count)
    }

    pub fn read_resource(
        &mut self,
        engine: &mut Engine,
        image: &glaphica_render::graph::Image,
        name: &str,
    ) -> Result<GpuImage, String> {
        engine.require_idle()?;
        let _lock = self.lock()?;
        let binding = self
            .bindings
            .get(name)
            .ok_or_else(|| format!("unknown resource '{name}'"))?;
        let current = engine.resources.get(binding.id)?;
        let raster = match &self.config.as_ref().unwrap().resources[name] {
            Resource::File { file } => {
                read_exr(&self.path(file)?, Some((current.width, current.height)))?
                    .ok_or_else(|| format!("resource '{name}' file does not exist"))?
            }
            Resource::Solid { solid } => solid.raster()?,
        };
        let version = engine.import_resource(&raster)?;
        let mut snapshot = engine.resources.snapshot();
        snapshot.insert(binding.id, version.clone());
        let frame = engine.render_snapshot(image, &snapshot)?;
        engine.edit_resource(binding.id, version.clone())?;
        self.bindings.get_mut(name).unwrap().saved = Arc::downgrade(&version);
        Ok(frame)
    }

    pub fn is_dirty(&self, resources: &ResourceStore) -> bool {
        self.bindings
            .values()
            .any(|binding| !binding.is_saved(&resources.get(binding.id).unwrap()))
    }

    pub fn list_resources(&self) -> Result<(), String> {
        let config = self.parse(&self.config_text()?)?;
        for (name, resource) in config.resources {
            match resource {
                Resource::File { file } => println!("{name}\t{}", file.display()),
                Resource::Solid { solid } => println!(
                    "{name}\tsolid {} × {} {:?}",
                    solid.size[0], solid.size[1], solid.color
                ),
            }
        }
        Ok(())
    }

    pub fn create_resource(
        &self,
        name: String,
        size: [u32; 2],
        color: Color,
    ) -> Result<(), String> {
        let _lock = self.lock()?;
        let mut config = self.parse(&self.config_text()?)?;
        if config.resources.contains_key(&name) {
            return Err(format!("resource '{name}' already exists"));
        }
        let solid = Solid { size, color };
        config.resources.insert(
            name.clone(),
            Resource::Solid {
                solid: solid.clone(),
            },
        );
        self.parse(&serde_yaml_ng::to_string(&config).map_err(|e| e.to_string())?)?;
        // A new filename gives delete/recreate a distinct source, even with the same name and size.
        let file = self.new_image_path();
        write_exr(&self.path(&file)?, &solid.raster()?)?;
        config.resources.insert(name, Resource::File { file });
        self.write_config(&config)
    }

    pub fn delete_resource(&self, name: &str) -> Result<(), String> {
        let _lock = self.lock()?;
        let mut config = self.parse(&self.config_text()?)?;
        config
            .resources
            .remove(name)
            .ok_or_else(|| format!("unknown resource '{name}'"))?;
        // Unregister only: files may contain artwork or be referenced by another workspace.
        self.write_config(&config)
    }

    fn new_image_path(&self) -> PathBuf {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        PathBuf::from(format!(
            "images/resource-{timestamp}-{}.exr",
            std::process::id()
        ))
    }

    fn write_config(&self, config: &Config) -> Result<(), String> {
        let text = serde_yaml_ng::to_string(config).map_err(|e| e.to_string())?;
        let temporary = self
            .root
            .join(format!(".glaphica-{}.yaml.tmp", std::process::id()));
        let result = (|| {
            let mut file = File::create(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary, self.root.join(CONFIG))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result.map_err(|e| e.to_string())
    }

    fn path(&self, relative: &Path) -> Result<PathBuf, String> {
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|v| !matches!(v, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "path must be relative to the workspace without '..': {}",
                relative.display()
            ));
        }
        let path = self.root.join(relative);
        for ancestor in path.ancestors() {
            match ancestor.canonicalize() {
                Ok(actual) if actual.starts_with(&self.root) => return Ok(path),
                Ok(_) => return Err(format!("path leaves workspace: {}", relative.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        unreachable!()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if self.lease.is_some() {
            let _ = fs::remove_file(self.root.join(".glaphica.sock"));
        }
    }
}
