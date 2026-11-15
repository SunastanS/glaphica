use glaphica_lua::Document;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
    sync::{Arc, Weak},
};

use crate::image_file::{read_exr, write_exr};
use glaphica_render::{
    gpu::GpuImage,
    storage::{ResourceId, ResourceInfo, ResourceStore, ResourceVersion},
    stroke::Engine,
};

#[derive(Clone)]
struct Binding {
    id: ResourceId,
    saved: Option<Weak<ResourceVersion>>,
}

impl Binding {
    fn is_saved(&self, version: &Arc<ResourceVersion>) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| saved.ptr_eq(&Arc::downgrade(version)))
    }
}

pub struct Workspace {
    root: PathBuf,
    bindings: BTreeMap<PathBuf, Binding>,
}

impl Workspace {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        if !root.is_dir() {
            return Err(format!("workspace is not a directory: {}", root.display()));
        }
        Ok(Self {
            root,
            bindings: BTreeMap::new(),
        })
    }

    pub fn load(
        &mut self,
        engine: &mut Engine,
        source: &str,
        name: &str,
    ) -> Result<(Document, GpuImage), String> {
        engine.require_idle()?;
        let mut resources = engine.resources.clone();
        let bindings = RefCell::new(self.bindings.clone());
        let document = Document::load_with_resources(
            source,
            name,
            &mut resources,
            |resources, name, size| {
                let path = resource_path(name)?;
                let mut bindings = bindings.borrow_mut();
                if let Some(binding) = bindings.get(&path) {
                    return match size {
                        Some((width, height)) => {
                            resources.resource(path.to_str().unwrap(), width, height)
                        }
                        None => Ok(binding.id),
                    };
                }
                let file = self.root.join(&path);
                self.check_location(&file)?;
                let raster = read_exr(&file, size)?;
                let (width, height) = match (&raster, size) {
                    (Some(raster), _) => (raster.width, raster.height),
                    (None, Some(size)) => size,
                    (None, None) => {
                        return Err(format!("resource does not exist: {}", path.display()));
                    }
                };
                let id = resources.resource(path.to_str().unwrap(), width, height)?;
                let saved = if let Some(raster) = raster {
                    let version = engine.import_resource(&raster)?;
                    let saved = Arc::downgrade(&version);
                    resources.publish(id, version)?;
                    Some(saved)
                } else {
                    None
                };
                bindings.insert(path, Binding { id, saved });
                Ok(id)
            },
            |resources| catalog(&self.root, &bindings.borrow(), resources),
        )?;
        let frame = engine.render_snapshot(&document.image, &resources.snapshot())?;
        engine.resources = resources;
        self.bindings = bindings.into_inner();
        Ok((document, frame))
    }

    pub fn catalog(&self, resources: &ResourceStore) -> Result<Vec<ResourceInfo>, String> {
        catalog(&self.root, &self.bindings, resources)
    }

    pub fn save(&mut self, engine: &Engine) -> Result<usize, String> {
        engine.require_idle()?;
        let mut written = 0;
        for (path, binding) in &mut self.bindings {
            let version = engine.resources.get(binding.id)?;
            if binding.is_saved(&version) {
                continue;
            }
            let raster = engine.read_resource(&version)?;
            write_exr(&self.root.join(path), &raster)?;
            binding.saved = Some(Arc::downgrade(&version));
            written += 1;
        }
        Ok(written)
    }

    pub fn is_dirty(&self, resources: &ResourceStore) -> bool {
        self.bindings
            .values()
            .any(|binding| !binding.is_saved(&resources.get(binding.id).unwrap()))
    }

    fn check_location(&self, file: &Path) -> Result<(), String> {
        // Check the existing prefix once at binding time, including symlink targets.
        for ancestor in file.ancestors() {
            match fs::canonicalize(ancestor) {
                Ok(location) => {
                    if location.starts_with(&self.root) {
                        return Ok(());
                    }
                    return Err(format!(
                        "resource path leaves the workspace: {}",
                        file.display()
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("{}: {error}", ancestor.display())),
            }
        }
        unreachable!("workspace root exists")
    }
}

fn catalog(
    root: &Path,
    bindings: &BTreeMap<PathBuf, Binding>,
    resources: &ResourceStore,
) -> Result<Vec<ResourceInfo>, String> {
    let mut entries = BTreeMap::new();
    discover(root, root, &mut entries)?;
    for (path, binding) in bindings {
        let version = resources.get(binding.id).unwrap();
        let path = path.to_str().unwrap().to_owned();
        entries.insert(
            path.clone(),
            ResourceInfo {
                path,
                id: Some(binding.id),
                size: Some((version.width, version.height)),
                dirty: !binding.is_saved(&version),
            },
        );
    }
    Ok(entries.into_values().collect())
}

fn discover(
    root: &Path,
    directory: &Path,
    entries: &mut BTreeMap<String, ResourceInfo>,
) -> Result<(), String> {
    let files =
        fs::read_dir(directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    for file in files {
        let file = file.map_err(|error| format!("{}: {error}", directory.display()))?;
        let path = file.path();
        let kind = file
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if kind.is_dir() {
            discover(root, &path, entries)?;
        } else if kind.is_file() && path.extension().is_some_and(|extension| extension == "exr") {
            if let Some(path) = path.strip_prefix(root).unwrap().to_str() {
                entries.insert(
                    path.to_owned(),
                    ResourceInfo {
                        path: path.to_owned(),
                        id: None,
                        size: None,
                        dirty: false,
                    },
                );
            }
        }
    }
    Ok(())
}

fn resource_path(name: &str) -> Result<PathBuf, String> {
    let mut path = PathBuf::new();
    for component in Path::new(name).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            _ => {
                return Err(format!(
                    "resource path must stay inside the workspace: {name}"
                ));
            }
        }
    }
    if path.extension().is_none_or(|extension| extension != "exr") {
        return Err(format!("resource path must end in .exr: {name}"));
    }
    Ok(path)
}
