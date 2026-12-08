use glaphica_lua::Document;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Weak},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    image_file::{read_exr, read_png, write_atomic, write_exr, write_png},
    plugins,
    rig::{Part, Rig},
};
use glaphica_render::{
    gpu::GpuImage,
    storage::{
        Color, Raster, ResourceId, ResourceInfo, ResourceStore, ResourceVersion,
        validate_dimensions,
    },
    stroke::Engine,
};

const CONFIG: &str = "glaphica.yaml";
const LOCK: &str = "glaphica.yaml.lock";
const BRUSHES: &str = include_str!("studio/brushes.lua");
const POSES: &str = include_str!("studio/poses.lua");
const PANEL: &str = include_str!("studio/panel.lua");
const EMPTY_SCRIPT: &str =
    "return function(ctx)\n    return solid(640, 400, {0.96, 0.94, 0.88, 1})\nend\n";

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<PathBuf>,
    script: Script,
    resources: BTreeMap<String, Resource>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Script {
    main: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ui: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    modules: BTreeMap<String, PathBuf>,
}

impl Script {
    fn paths(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.main.as_path())
            .chain(self.ui.as_deref())
            .chain(self.modules.values().map(PathBuf::as_path))
    }
}

impl Config {
    fn files_except_model(&self) -> impl Iterator<Item = &Path> {
        [
            Path::new(CONFIG),
            Path::new(LOCK),
            Path::new(".glaphica.sock"),
        ]
        .into_iter()
        .chain(self.script.paths())
        .chain(
            self.resources
                .values()
                .filter_map(|resource| match resource {
                    Resource::File { file } => Some(file.as_path()),
                    Resource::Solid { .. } => None,
                }),
        )
    }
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
    fn import(
        engine: &Engine,
        resources: &mut ResourceStore,
        name: &str,
        raster: &Raster,
    ) -> Result<Self, String> {
        let id = resources.resource(name, raster.width, raster.height)?;
        let version = engine.import_resource(raster)?;
        let saved = Arc::downgrade(&version);
        resources.publish(id, version)?;
        Ok(Self { id, saved })
    }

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
    fn directory(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root).map_err(|e| e.to_string())?;
        Ok(Self {
            root: root.canonicalize().map_err(|e| e.to_string())?,
            lease: None,
            config: None,
            bindings: BTreeMap::new(),
        })
    }

    fn empty(&self) -> Result<bool, String> {
        for entry in fs::read_dir(&self.root).map_err(|e| e.to_string())? {
            if entry.map_err(|e| e.to_string())?.file_name() != LOCK {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn initialize(&self, files: &[(&str, &str)]) -> Result<(), String> {
        let _lock = self.lock()?;
        if !self.empty()? {
            return Err("initializing a project requires an empty directory".into());
        }
        for &(relative, text) in files {
            write_atomic(&self.path(relative.as_ref())?, |file| {
                file.write_all(text.as_bytes()).map_err(|e| e.to_string())
            })?;
        }
        Ok(())
    }

    pub fn new(root: PathBuf) -> Result<Self, String> {
        let workspace = Self::directory(&root)?;
        if !workspace.path(CONFIG.as_ref())?.is_file() {
            if !workspace.empty()? {
                return Err(format!(
                    "nonempty workspace {} has no {CONFIG}",
                    root.display()
                ));
            }
            workspace.initialize(&[
                ("scripts/main.lua", EMPTY_SCRIPT),
                (CONFIG, "script:\n  main: scripts/main.lua\nresources: {}\n"),
            ])?;
        }
        Ok(workspace)
    }

    pub fn init_puppet(root: &Path, size: [u32; 2]) -> Result<(), String> {
        let mut resources = ResourceStore::default();
        resources.resource("Artwork", size[0], size[1])?;
        let mut rig = Rig::empty(size);
        rig.parts.push(Part::grid("Artwork".into(), size, size));
        glaphica_render::graph::validate(&rig.image(&resources)?, &resources.snapshot())
            .map_err(|e| format!("initial stage {} × {}: {e}", size[0], size[1]))?;
        let workspace = Self::directory(root)?;
        if !workspace.empty()? {
            return Err("initializing a project requires an empty directory".into());
        }
        let rig = serde_yaml_ng::to_string(&rig).map_err(|e| e.to_string())?;
        let config = format!(
            "model: puppet.yaml
script:
  main: scripts/document.lua
  ui: scripts/panel.lua
  modules:
    brushes: scripts/brushes.lua
    poses: scripts/poses.lua
resources:
  Artwork:
    solid:
      size: [{}, {}]
      color: [0, 0, 0, 0]
",
            size[0], size[1]
        );
        workspace.initialize(&[
            ("scripts/document.lua", include_str!("studio/document.lua")),
            ("scripts/brushes.lua", BRUSHES),
            ("scripts/panel.lua", PANEL),
            ("scripts/poses.lua", POSES),
            ("puppet.yaml", &rig),
            (CONFIG, &config),
        ])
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
        let path = self.path(LOCK.as_ref())?;
        if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(format!("{LOCK} must be a regular file"));
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|e| e.to_string())?;
        file.try_lock().map_err(|_| {
            "workspace is already open; resource catalog changes require closing the editor"
                .to_owned()
        })?;
        Ok(Some(file))
    }

    fn parse(&self, text: &str) -> Result<Config, String> {
        let config: Config = serde_yaml_ng::from_str(text).map_err(|e| format!("{CONFIG}: {e}"))?;
        if config.script.modules.len() > plugins::MAX_MODULES {
            return Err("too many Lua modules".into());
        }
        let mut files = HashSet::from([
            self.identity(CONFIG.as_ref())?,
            self.root.join(LOCK),
            self.root.join(".glaphica.sock"),
        ]);
        for script in config.script.paths() {
            files.insert(self.identity(script)?);
        }
        if let Some(model) = &config.model
            && !files.insert(self.identity(model)?)
        {
            return Err("model path conflicts with a project file".into());
        }
        for (name, resource) in &config.resources {
            if name.trim().is_empty() {
                return Err("resource names must not be empty".into());
            }
            match resource {
                Resource::File { file } => {
                    let path = self.identity(file)?;
                    if file.extension().is_none_or(|v| v != "exr") {
                        return Err(format!("resource '{name}': file must end in .exr"));
                    }
                    if !files.insert(path) {
                        return Err(format!("resource '{name}': file is already in use"));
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

    fn text(&self, relative: &Path, limit: usize) -> Result<String, String> {
        let path = self.path(relative)?;
        let metadata = path
            .metadata()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if !metadata.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        let too_large = || format!("{} exceeds Lua bundle size limit", path.display());
        if metadata.len() > limit as u64 {
            return Err(too_large());
        }
        let mut text = String::new();
        File::open(&path)
            .and_then(|f| {
                f.take((limit as u64).saturating_add(1))
                    .read_to_string(&mut text)
            })
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if text.len() > limit {
            return Err(too_large());
        }
        Ok(text)
    }

    fn config_text(&self) -> Result<String, String> {
        self.text(CONFIG.as_ref(), usize::MAX)
    }

    fn settings(&self) -> Result<Cow<'_, Config>, String> {
        match &self.config {
            Some(config) => Ok(Cow::Borrowed(config)),
            None => Ok(Cow::Owned(self.parse(&self.config_text()?)?)),
        }
    }

    fn source(&self, config: &Config, ui: bool) -> Result<String, String> {
        let mut budget = if config.model.is_some() || !config.script.modules.is_empty() {
            plugins::MAX_SOURCE_BYTES
        } else {
            usize::MAX
        };
        let main = if !ui {
            self.text(&config.script.main, budget)?
        } else if let Some(entry) = &config.script.ui {
            self.text(entry, budget)?
        } else if config.model.is_some() {
            PANEL.into()
        } else {
            include_str!("panels.lua").into()
        };
        budget = budget.saturating_sub(main.len());
        let mut modules = BTreeMap::new();
        if config.model.is_some() {
            for (name, source) in [("brushes", BRUSHES), ("poses", POSES)] {
                if !config.script.modules.contains_key(name) {
                    budget = budget.saturating_sub(source.len());
                    modules.insert(name.into(), source.into());
                }
            }
        }
        for (name, path) in &config.script.modules {
            let source = self.text(path, budget)?;
            budget -= source.len();
            modules.insert(name.clone(), source);
        }
        plugins::bundle(&main, &modules)
    }

    pub fn read(&self) -> Result<String, String> {
        let _lock = self.lock()?;
        self.source(self.settings()?.as_ref(), false)
    }

    pub fn has_ui_script(&self) -> bool {
        self.config
            .as_ref()
            .is_some_and(|c| c.script.ui.is_some() || !c.script.modules.is_empty())
    }

    pub fn ui_source(&self) -> Result<String, String> {
        let _lock = self.lock()?;
        let config = self
            .config
            .as_ref()
            .ok_or("workspace has not been loaded")?;
        self.source(config, true)
    }

    fn check_rig(rig: &Rig, config: &Config) -> Result<(), String> {
        rig.validate()?;
        for part in &rig.parts {
            if !config.resources.contains_key(&part.resource) {
                return Err(format!("unknown model material '{}'", part.resource));
            }
        }
        Ok(())
    }

    fn model(&self, config: &Config) -> Result<Option<Rig>, String> {
        let Some(relative) = &config.model else {
            return Ok(None);
        };
        let text = self.text(relative, usize::MAX)?;
        let rig: Rig =
            serde_yaml_ng::from_str(&text).map_err(|e| format!("{}: {e}", relative.display()))?;
        Self::check_rig(&rig, config).map_err(|e| format!("{}: {e}", relative.display()))?;
        Ok(Some(rig))
    }

    pub fn read_rig(&self) -> Result<Option<Rig>, String> {
        let _lock = self.lock()?;
        self.model(self.settings()?.as_ref())
    }

    pub fn save_rig(&self, rig: &Rig) -> Result<(), String> {
        let _lock = self.lock()?;
        let config = self
            .config
            .as_ref()
            .ok_or("workspace has not been loaded")?;
        let relative = config.model.as_ref().ok_or("workspace has no model")?;
        Self::check_rig(rig, config)?;
        let path = self.destination(relative, config.files_except_model())?;
        write_atomic(&path, |f| {
            serde_yaml_ng::to_writer(f, rig).map_err(|e| e.to_string())
        })
    }

    pub fn resource_names(&self) -> impl Iterator<Item = (&str, ResourceId)> {
        self.bindings
            .iter()
            .map(|(name, binding)| (name.as_str(), binding.id))
    }

    pub fn load(
        &mut self,
        engine: &mut Engine,
        source: &str,
    ) -> Result<(Document, GpuImage), String> {
        self.load_with_rig(engine, source, None)
    }

    pub fn load_with_rig(
        &mut self,
        engine: &mut Engine,
        source: &str,
        rig: Option<&Rig>,
    ) -> Result<(Document, GpuImage), String> {
        engine.require_idle()?;
        let _lock = self.lock()?;
        let config = self.settings()?.into_owned();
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
            bindings.insert(
                name.clone(),
                Binding::import(engine, &mut resources, name, &raster)?,
            );
        }
        let model = rig.map(|r| r.image(&resources)).transpose()?;
        let document = Document::load_with_model(
            source,
            &config.script.main.to_string_lossy(),
            &resources,
            model,
        )?;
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

    pub fn add_material(
        &mut self,
        engine: &mut Engine,
        name: &str,
        size: [u32; 2],
        png: Option<&str>,
    ) -> Result<[u32; 2], String> {
        engine.require_idle()?;
        let _lock = self.lock()?;
        let mut config = self.config.clone().ok_or("workspace has not been loaded")?;
        if name.trim().is_empty() {
            return Err("material name must not be empty".into());
        }
        if config.resources.contains_key(name) || engine.resources.find(name).is_some() {
            return Err(format!("resource '{name}' already exists"));
        }
        let raster = match png {
            Some(path) => read_png(&self.path(path.as_ref())?)?,
            None => Raster::new(size[0], size[1])?,
        };
        let file = self.new_image_path();
        let path = self.path(&file)?;
        if path.exists() {
            return Err("new material path already exists".into());
        }
        let mut resources = engine.resources.clone();
        let binding = Binding::import(engine, &mut resources, name, &raster)?;
        config
            .resources
            .insert(name.into(), Resource::File { file });
        write_exr(&path, &raster)?;
        if let Err(e) = self.write_config(&config) {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        self.config = Some(config);
        self.bindings.insert(name.into(), binding);
        engine.resources = resources;
        Ok([raster.width, raster.height])
    }

    fn png_destination(&self, relative: &str) -> Result<PathBuf, String> {
        let relative = Path::new(relative);
        if !relative
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            return Err("export path must end in .png".into());
        }
        let config = self
            .config
            .as_ref()
            .ok_or("workspace has not been loaded")?;
        self.destination(
            relative,
            config.files_except_model().chain(config.model.as_deref()),
        )
    }

    pub fn export_pose_png(
        &self,
        engine: &Engine,
        frame: &GpuImage,
        relative: &str,
    ) -> Result<(), String> {
        engine.require_idle()?;
        let _lock = self.lock()?;
        write_png(&self.png_destination(relative)?, &engine.read_frame(frame)?)
    }

    pub fn export_png(&self, engine: &Engine, name: &str, relative: &str) -> Result<(), String> {
        engine.require_idle()?;
        let _lock = self.lock()?;
        let path = self.png_destination(relative)?;
        let binding = self
            .bindings
            .get(name)
            .ok_or_else(|| format!("unknown resource '{name}'"))?;
        let version = engine.resources.get(binding.id)?;
        let raster = engine.read_resource(&version)?;
        write_png(&path, &raster)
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
        if self
            .model(&config)?
            .is_some_and(|rig| rig.parts.iter().any(|part| part.resource == name))
        {
            return Err(format!(
                "cannot delete material '{name}' while a model layer uses it"
            ));
        }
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
        write_atomic(&self.path(CONFIG.as_ref())?, |file| {
            serde_yaml_ng::to_writer(file, config).map_err(|e| e.to_string())
        })
    }

    fn path(&self, relative: &Path) -> Result<PathBuf, String> {
        self.destination(relative, std::iter::empty())
    }

    fn destination<'a>(
        &self,
        relative: &Path,
        occupied: impl Iterator<Item = &'a Path>,
    ) -> Result<PathBuf, String> {
        let identity = self.identity(relative)?;
        for source in occupied {
            if identity == self.identity(source)? {
                return Err(format!(
                    "{} conflicts with project file {}",
                    relative.display(),
                    source.display()
                ));
            }
        }
        // Keep the declared filename: atomic saves replace a symlink rather than its target.
        Ok(self.root.join(relative))
    }

    fn identity(&self, relative: &Path) -> Result<PathBuf, String> {
        if relative.file_name().is_none()
            || relative
                .components()
                .any(|v| !matches!(v, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "path must be relative to the workspace without '..': {}",
                relative.display()
            ));
        }
        let mut path = self.root.canonicalize().map_err(|e| e.to_string())?;
        if path != self.root {
            return Err("workspace root moved during the session".into());
        }
        for component in relative.components() {
            let Component::Normal(name) = component else {
                continue;
            };
            path.push(name);
            match path.symlink_metadata() {
                Ok(m) if m.is_symlink() => {
                    path = path
                        .canonicalize()
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    if !path.starts_with(&self.root) {
                        return Err(format!("path leaves workspace: {}", relative.display()));
                    }
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => (),
            }
        }
        Ok(path)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if self.lease.is_some() {
            let _ = fs::remove_file(self.root.join(".glaphica.sock"));
        }
    }
}
