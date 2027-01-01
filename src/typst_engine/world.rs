use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, World};
use typst_kit::datetime::Time;
use typst_kit::fonts::FontStore;

/// Prefix prepended to every post before compilation so global macros/styles are in scope.
///
/// MUST remain a single line (`MAIN_HEADER_LINES == 1`) so `/main.typ` diagnostic line numbers
/// map back to `post.typ` with exact 1-line offset subtraction.
pub const MAIN_HEADER: &str = "#import \"/template.typ\" as _typress_tpl; #import \"/template.typ\": *; #show: doc => if \"typress_doc\" in dictionary(_typress_tpl) { (_typress_tpl.typress_doc)(json(\"/_meta.json\"), doc) } else { doc }\n";

/// Number of lines in `MAIN_HEADER` (used to offset `/main.typ` diagnostic line numbers).
pub const MAIN_HEADER_LINES: usize = 1;

pub const MAIN_VPATH: &str = "/main.typ";
pub const TEMPLATE_VPATH: &str = "/template.typ";
pub const MANIFEST_VPATH: &str = "/_remote/manifest.json";
pub const META_VPATH: &str = "/_meta.json";

/// Sandboxed in-memory [`typst::World`] implementation for TyPress.
///
/// Virtual filesystem layout:
/// - `/template.typ`: active global Typst template
/// - `/main.typ`: `MAIN_HEADER` + post source
/// - `/_meta.json`: article metadata JSON passed to `typress_doc(meta, doc)`
/// - `/_remote/manifest.json`: remote image URL -> virtual path JSON map
/// - `/_remote/<sha256>.<ext>`: fetched remote image bytes (PDF mode only)
/// - `@preview/...`: optional read-only package files strictly inside `packages_dir`
/// - Everything else: `Err(FileError::NotFound(...))`
pub struct BlogWorld {
    library: Arc<LazyHash<Library>>,
    font_store: Arc<FontStore>,
    main_id: FileId,
    template_id: FileId,
    manifest_id: FileId,
    meta_id: FileId,
    main_source: Source,
    template_source: Source,
    manifest_bytes: Bytes,
    meta_bytes: Bytes,
    remote_files: HashMap<String, Bytes>,
    packages_dir: Option<PathBuf>,
    package_sources: RwLock<HashMap<FileId, Source>>,
    package_files: RwLock<HashMap<FileId, Bytes>>,
    time: Time,
    deadline: Option<std::time::Instant>,
}

impl BlogWorld {
    /// Construct a new sandboxed `BlogWorld` for a single compilation.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        library: Arc<LazyHash<Library>>,
        font_store: Arc<FontStore>,
        post_source: &str,
        template_code: &str,
        meta_json: String,
        manifest_json: String,
        remote_files: HashMap<String, Bytes>,
        packages_dir: Option<PathBuf>,
    ) -> Self {
        let main_id = project_file_id(MAIN_VPATH);
        let template_id = project_file_id(TEMPLATE_VPATH);
        let manifest_id = project_file_id(MANIFEST_VPATH);
        let meta_id = project_file_id(META_VPATH);

        let full_main = format!("{MAIN_HEADER}{post_source}");
        let main_source = Source::new(main_id, full_main);
        let template_source = Source::new(template_id, template_code.to_owned());
        let manifest_bytes = Bytes::from_string(manifest_json);
        let meta_bytes = Bytes::from_string(meta_json);

        Self {
            library,
            font_store,
            main_id,
            template_id,
            manifest_id,
            meta_id,
            main_source,
            template_source,
            manifest_bytes,
            meta_bytes,
            remote_files,
            packages_dir,
            package_sources: RwLock::new(HashMap::new()),
            package_files: RwLock::new(HashMap::new()),
            time: Time::system(),
            deadline: None,
        }
    }

    pub fn with_deadline(mut self, deadline: std::time::Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }

    fn check_deadline(&self) -> FileResult<()> {
        if self
            .deadline
            .is_some_and(|d| std::time::Instant::now() >= d)
        {
            return Err(FileError::Other(Some("compilation timed out".into())));
        }
        Ok(())
    }

    pub fn main_id(&self) -> FileId {
        self.main_id
    }

    pub fn template_id(&self) -> FileId {
        self.template_id
    }

    /// Resolve a `@preview/<name>:<version>/...` package file strictly within `packages_dir`.
    /// Prevents path traversal and symlink escapes; returns `FileError::AccessDenied` for
    /// unauthorized namespaces, traversal attempts, or escapes outside `packages_dir`.
    fn resolve_package_path(&self, id: FileId) -> FileResult<PathBuf> {
        let not_found = || FileError::NotFound(PathBuf::from(id.vpath().get_with_slash()));

        let VirtualRoot::Package(spec) = id.root() else {
            return Err(FileError::AccessDenied);
        };

        // Only allow read-only `@preview/...` packages cached in packages_dir.
        if spec.namespace.as_str() != "preview" {
            return Err(FileError::AccessDenied);
        }

        let Some(packages_dir) = &self.packages_dir else {
            return Err(FileError::AccessDenied);
        };

        let canonical_root = fs::canonicalize(packages_dir).map_err(|_| not_found())?;

        // Validate package components do not contain traversal segments.
        if !is_safe_path_component(spec.namespace.as_str())
            || !is_safe_path_component(spec.name.as_str())
        {
            return Err(FileError::AccessDenied);
        }

        let pkg_root = canonical_root
            .join(spec.namespace.as_str())
            .join(spec.name.as_str())
            .join(spec.version.to_string());

        let realized = id
            .vpath()
            .realize(&pkg_root)
            .map_err(|_| FileError::AccessDenied)?;
        let canonical_target = fs::canonicalize(&realized).map_err(|_| not_found())?;

        // Enforce strict containment inside canonical_root (blocks `..` and symlink escape).
        if !canonical_target.starts_with(&canonical_root) {
            return Err(FileError::AccessDenied);
        }

        let meta = fs::metadata(&canonical_target).map_err(|_| not_found())?;
        if meta.is_dir() {
            return Err(FileError::IsDirectory);
        }

        Ok(canonical_target)
    }

    fn read_package_bytes(&self, id: FileId) -> FileResult<Bytes> {
        if let Some(cached) = self.package_files.read().get(&id) {
            return Ok(cached.clone());
        }

        let path = self.resolve_package_path(id)?;
        let data = fs::read(&path)
            .map_err(|e| FileError::from_io(e, Path::new(id.vpath().get_with_slash())))?;
        let bytes = Bytes::new(data);
        self.package_files.write().insert(id, bytes.clone());
        Ok(bytes)
    }

    fn read_package_source(&self, id: FileId) -> FileResult<Source> {
        if let Some(cached) = self.package_sources.read().get(&id) {
            return Ok(cached.clone());
        }

        let bytes = self.read_package_bytes(id)?;
        let text = std::str::from_utf8(bytes.as_slice())
            .map_err(|_| FileError::InvalidUtf8)?
            .to_owned();
        let source = Source::new(id, text);
        self.package_sources.write().insert(id, source.clone());
        Ok(source)
    }
}

impl World for BlogWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        self.font_store.book()
    }

    fn main(&self) -> FileId {
        self.main_id
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        self.check_deadline()?;
        if id == self.main_id {
            return Ok(self.main_source.clone());
        }
        if id == self.template_id {
            return Ok(self.template_source.clone());
        }
        if matches!(id.root(), VirtualRoot::Package(_)) {
            return self.read_package_source(id);
        }
        Err(FileError::AccessDenied)
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.check_deadline()?;
        if id == self.main_id {
            return Ok(Bytes::from_string(self.main_source.text().to_owned()));
        }
        if id == self.template_id {
            return Ok(Bytes::from_string(self.template_source.text().to_owned()));
        }
        if id == self.manifest_id {
            return Ok(self.manifest_bytes.clone());
        }
        if id == self.meta_id {
            return Ok(self.meta_bytes.clone());
        }

        match id.root() {
            VirtualRoot::Project => {
                let vpath = id.vpath().get_with_slash();
                if let Some(bytes) = self.remote_files.get(vpath) {
                    return Ok(bytes.clone());
                }
                Err(FileError::AccessDenied)
            }
            VirtualRoot::Package(_) => self.read_package_bytes(id),
        }
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.font_store.font(index)
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        self.time.today(offset)
    }
}

#[expect(
    clippy::expect_used,
    reason = "only called with validated static virtual paths"
)]
fn project_file_id(vpath: &str) -> FileId {
    RootedPath::new(
        VirtualRoot::Project,
        VirtualPath::new(vpath).expect("static virtual path must be valid"),
    )
    .intern()
}

fn is_safe_path_component(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains('/')
        && !s.contains('\\')
        && !s.contains('\0')
}

/// Format a [`FileId`] into a human-friendly filename for diagnostics.
pub fn display_file_name(world: &BlogWorld, id: FileId) -> String {
    if id == world.main_id() {
        "post.typ".to_string()
    } else if id == world.template_id() {
        "template.typ".to_string()
    } else {
        match id.root() {
            VirtualRoot::Project => id.vpath().get_with_slash().to_string(),
            VirtualRoot::Package(spec) => {
                format!("{spec}{}", id.vpath().get_with_slash())
            }
        }
    }
}

/// Helper to check whether `path` is strictly inside `root` after canonicalization.
#[allow(dead_code)]
pub(crate) fn is_strictly_within(root: &Path, candidate: &Path) -> bool {
    let Ok(canon_root) = fs::canonicalize(root) else {
        return false;
    };
    let Ok(canon_candidate) = fs::canonicalize(candidate) else {
        return false;
    };
    canon_candidate.starts_with(&canon_root)
}
