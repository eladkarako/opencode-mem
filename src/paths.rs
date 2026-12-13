//! Filesystem layout and environment overrides.
//!
//! Every on-disk name used by the console build lives here. Each default can be
//! replaced with an `OPENCODE_MEM_*` environment variable, which lets callers
//! sandbox the tool in CI or point it at an existing store without editing the
//! JSONC config.
//!
//! Environment values are resolved once at startup. Tests can build a
//! [`PathSettings`] from a lookup closure instead of mutating process globals.

use crate::error::ErrorKind;
use anyhow::Result;
use std::path::{Path, PathBuf};

/// Environment variable names. Keep these stable; they are part of `--help`.
pub mod env {
    pub const CONFIG: &str = "OPENCODE_MEM_CONFIG";
    pub const CONFIG_DIR: &str = "OPENCODE_MEM_CONFIG_DIR";
    pub const CONFIG_NAME: &str = "OPENCODE_MEM_CONFIG_NAME";
    pub const CONFIG_FALLBACK_NAME: &str =
        "OPENCODE_MEM_CONFIG_FALLBACK_NAME";
    pub const DATA_DIR: &str = "OPENCODE_MEM_DATA_DIR";
    pub const STORAGE_DIR: &str = "OPENCODE_MEM_STORAGE_DIR";
    pub const CACHE_DIR: &str = "OPENCODE_MEM_CACHE_DIR";
    pub const MARKDOWN_DIR: &str = "OPENCODE_MEM_MARKDOWN_DIR";
    pub const USERS_DIR: &str = "OPENCODE_MEM_USERS_DIR";
    pub const PROJECTS_DIR: &str = "OPENCODE_MEM_PROJECTS_DIR";
    pub const METADATA_DB: &str = "OPENCODE_MEM_METADATA_DB";
    pub const PROFILES_DB: &str = "OPENCODE_MEM_PROFILES_DB";
    pub const PROMPTS_DB: &str = "OPENCODE_MEM_PROMPTS_DB";
    pub const PROJECT_MARKER: &str = "OPENCODE_MEM_PROJECT_MARKER";
    pub const MARKDOWN_EXT: &str = "OPENCODE_MEM_MARKDOWN_EXT";
    pub const EXPORT_KIND: &str = "OPENCODE_MEM_EXPORT_KIND";
    pub const DIRECTORY: &str = "OPENCODE_MEM_DIRECTORY";
    pub const LOG_FILE: &str = "OPENCODE_MEM_LOG_FILE";
    /// OpenCode config file or directory used by `install`/`uninstall`.
    pub const OPENCODE_CONFIG: &str = "OPENCODE_MEM_OPENCODE_CONFIG";
    /// Plugin entry written into the OpenCode `plugins` array.
    pub const PLUGIN_SPEC: &str = "OPENCODE_MEM_PLUGIN_SPEC";
    /// Overrides `embeddingModel` from the JSONC config file.
    pub const EMBEDDING_MODEL: &str = "OPENCODE_MEM_EMBEDDING_MODEL";
}

/// Default names. These are the values the original TypeScript build uses, so
/// changing them produces a store the plugin will not find unless the same
/// environment is applied there as well.
pub mod defaults {
    pub const CONFIG_DIR: &str = ".config/opencode";
    pub const CONFIG_NAME: &str = "opencode-mem.jsonc";
    pub const CONFIG_FALLBACK_NAME: &str = "opencode-mem.json";
    pub const APP_DIR: &str = ".opencode-mem";
    pub const DATA_SUBDIR: &str = "data";
    pub const CACHE_DIR: &str = ".cache";
    pub const USERS_DIR: &str = "users";
    pub const PROJECTS_DIR: &str = "projects";
    pub const METADATA_DB: &str = "metadata.db";
    pub const PROFILES_DB: &str = "user-profiles.db";
    pub const PROMPTS_DB: &str = "user-prompts.db";
    pub const PROJECT_MARKER: &str = ".opencode-mem-project";
    pub const MARKDOWN_EXT: &str = "md";
    pub const EXPORT_KIND: &str = "opencode-mem-export";
    pub const OPENCODE_CONFIG_NAME: &str = "opencode.jsonc";
    pub const OPENCODE_CONFIG_FALLBACK_NAME: &str = "opencode.json";
    pub const PLUGIN_SPEC: &str = "opencode-mem";
    /// Default embedding model. Builds without `local-embedding` fall back to
    /// the deterministic lexical embedder.
    #[cfg(feature = "local-embedding")]
    pub const EMBEDDING_MODEL: &str = "Xenova/nomic-embed-text-v1";
    /// Default embedding model for builds without a local ONNX backend.
    #[cfg(not(feature = "local-embedding"))]
    pub const EMBEDDING_MODEL: &str = "builtin/hash";
}

/// Resolved names and directories used by one process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSettings {
    pub home: PathBuf,
    pub config_dir: PathBuf,
    pub config_name: String,
    pub config_fallback_name: String,
    pub data_dir: PathBuf,
    pub storage_override: Option<PathBuf>,
    pub cache_override: Option<PathBuf>,
    pub markdown_override: Option<PathBuf>,
    pub users_dir: String,
    pub projects_dir: String,
    pub metadata_db: String,
    pub profiles_db: String,
    pub prompts_db: String,
    pub project_marker: String,
    pub markdown_ext: String,
    pub export_kind: String,
    /// Explicit OpenCode config target (file or directory) for install/uninstall.
    pub opencode_config_override: Option<PathBuf>,
    /// Plugin entry written into the OpenCode `plugins` array.
    pub plugin_spec: String,
}

impl PathSettings {
    /// Defaults without consulting the environment. Used by `Config::default`
    /// and by unit tests that want deterministic paths.
    pub fn standard() -> Self {
        Self::from_lookup(home_dir(), |_| None)
            .expect("standard path settings are valid")
    }

    /// Resolve every override from the process environment.
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(home_dir(), |name| {
            std::env::var(name).ok()
        })
    }

    /// Build settings from an arbitrary lookup, which makes unit tests free of
    /// global environment mutation. Relative overrides resolve against the
    /// process working directory.
    pub fn from_lookup<F>(
        home: PathBuf,
        lookup: F,
    ) -> Result<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        Self::from_lookup_with_base(home, cwd(), lookup)
    }

    /// Like [`PathSettings::from_lookup`], but resolves relative overrides
    /// against an explicit base directory. Tests use this to stay independent
    /// of the process working directory.
    pub fn from_lookup_with_base<F>(
        home: PathBuf,
        base: PathBuf,
        lookup: F,
    ) -> Result<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        let value = |name: &str| {
            lookup(name)
                .map(|raw| raw.trim().to_string())
                .filter(|raw| !raw.is_empty())
        };

        let config_dir = match value(env::CONFIG_DIR) {
            Some(raw) => resolve_path_with(&raw, &home, &base)?,
            None => home.join(defaults::CONFIG_DIR),
        };
        let config_name = match value(env::CONFIG_NAME) {
            Some(raw) => validate_file_name(&raw, env::CONFIG_NAME)?,
            None => defaults::CONFIG_NAME.to_string(),
        };
        let config_fallback_name =
            match value(env::CONFIG_FALLBACK_NAME) {
                Some(raw) => validate_file_name(
                    &raw,
                    env::CONFIG_FALLBACK_NAME,
                )?,
                None => defaults::CONFIG_FALLBACK_NAME.to_string(),
            };
        let data_dir = match value(env::DATA_DIR) {
            Some(raw) => resolve_path_with(&raw, &home, &base)?,
            None => home.join(defaults::APP_DIR),
        };
        let storage_override = value(env::STORAGE_DIR)
            .map(|raw| resolve_path_with(&raw, &home, &base))
            .transpose()?;
        let cache_override = value(env::CACHE_DIR)
            .map(|raw| resolve_path_with(&raw, &home, &base))
            .transpose()?;
        let markdown_override = value(env::MARKDOWN_DIR)
            .map(|raw| resolve_path_with(&raw, &home, &base))
            .transpose()?;
        let users_dir = match value(env::USERS_DIR) {
            Some(raw) => validate_dir_name(&raw, env::USERS_DIR)?,
            None => defaults::USERS_DIR.to_string(),
        };
        let projects_dir = match value(env::PROJECTS_DIR) {
            Some(raw) => validate_dir_name(&raw, env::PROJECTS_DIR)?,
            None => defaults::PROJECTS_DIR.to_string(),
        };
        let metadata_db = match value(env::METADATA_DB) {
            Some(raw) => validate_file_name(&raw, env::METADATA_DB)?,
            None => defaults::METADATA_DB.to_string(),
        };
        let profiles_db = match value(env::PROFILES_DB) {
            Some(raw) => validate_file_name(&raw, env::PROFILES_DB)?,
            None => defaults::PROFILES_DB.to_string(),
        };
        let prompts_db = match value(env::PROMPTS_DB) {
            Some(raw) => validate_file_name(&raw, env::PROMPTS_DB)?,
            None => defaults::PROMPTS_DB.to_string(),
        };
        let project_marker = match value(env::PROJECT_MARKER) {
            Some(raw) => {
                validate_file_name(&raw, env::PROJECT_MARKER)?
            }
            None => defaults::PROJECT_MARKER.to_string(),
        };
        let markdown_ext = match value(env::MARKDOWN_EXT) {
            Some(raw) => {
                normalize_extension(&raw, env::MARKDOWN_EXT)?
            }
            None => defaults::MARKDOWN_EXT.to_string(),
        };
        let export_kind = match value(env::EXPORT_KIND) {
            Some(raw) => validate_label(&raw, env::EXPORT_KIND)?,
            None => defaults::EXPORT_KIND.to_string(),
        };
        let opencode_config_override = value(env::OPENCODE_CONFIG)
            .map(|raw| resolve_path_with(&raw, &home, &base))
            .transpose()?;
        let plugin_spec = match value(env::PLUGIN_SPEC) {
            Some(raw) => validate_label(&raw, env::PLUGIN_SPEC)?,
            None => defaults::PLUGIN_SPEC.to_string(),
        };

        Ok(Self {
            home,
            config_dir,
            config_name,
            config_fallback_name,
            data_dir,
            storage_override,
            cache_override,
            markdown_override,
            users_dir,
            projects_dir,
            metadata_db,
            profiles_db,
            prompts_db,
            project_marker,
            markdown_ext,
            export_kind,
            opencode_config_override,
            plugin_spec,
        })
    }

    /// OpenCode's global config directory. This is independent of
    /// `OPENCODE_MEM_CONFIG_DIR` so renaming the opencode-mem config does not
    /// silently move OpenCode's own config.
    pub fn opencode_config_dir(&self) -> PathBuf {
        self.home.join(defaults::CONFIG_DIR)
    }

    /// Default OpenCode config file used by `install` when no path is given.
    /// Prefers an existing `opencode.json`, then `opencode.jsonc`, and otherwise
    /// returns the `.jsonc` path for creation.
    pub fn default_opencode_config_path(&self) -> PathBuf {
        if let Some(path) = &self.opencode_config_override {
            return path.clone();
        }
        let dir = self.home.join(defaults::CONFIG_DIR);
        let primary = dir.join(defaults::OPENCODE_CONFIG_NAME);
        let fallback =
            dir.join(defaults::OPENCODE_CONFIG_FALLBACK_NAME);
        if fallback.is_file() && !primary.is_file() {
            fallback
        } else {
            primary
        }
    }

    pub fn config_primary(&self) -> PathBuf {
        self.config_dir.join(&self.config_name)
    }

    pub fn config_fallback(&self) -> PathBuf {
        self.config_dir
            .join(&self.config_fallback_name)
    }

    /// Default storage directory when neither the config file nor
    /// `OPENCODE_MEM_STORAGE_DIR` supplies one.
    pub fn default_storage_path(&self) -> PathBuf {
        self.storage_override
            .clone()
            .unwrap_or_else(|| {
                self.data_dir
                    .join(defaults::DATA_SUBDIR)
            })
    }

    pub fn users_path(
        &self,
        storage: &Path,
    ) -> PathBuf {
        storage.join(&self.users_dir)
    }

    pub fn projects_path(
        &self,
        storage: &Path,
    ) -> PathBuf {
        storage.join(&self.projects_dir)
    }

    pub fn markdown_file_name(
        &self,
        id: &str,
    ) -> String {
        format!("{id}.{}", self.markdown_ext)
    }
}

/// One environment variable, its compiled-in default, and the value this
/// process will actually use after resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvValue {
    pub name: &'static str,
    pub default: String,
    pub effective: String,
}

/// Result of resolving every environment override for display in `--help`.
#[derive(Debug, Clone, Default)]
pub struct EnvReport {
    pub values: Vec<EnvValue>,
    /// Present when an override is malformed; the program will refuse to start.
    pub warning: Option<String>,
}

/// Resolve the process environment into display rows.
pub fn env_values() -> EnvReport {
    env_values_from(|name| std::env::var(name).ok())
}

/// Testable variant of [`env_values`] that never mutates process globals.
pub fn env_values_from<F>(lookup: F) -> EnvReport
where
    F: Fn(&str) -> Option<String>,
{
    env_values_from_with(home_dir(), cwd(), lookup)
}

/// Testable variant with explicit `home` and `base` directories.
pub fn env_values_from_with<F>(
    home: PathBuf,
    base: PathBuf,
    lookup: F,
) -> EnvReport
where
    F: Fn(&str) -> Option<String>,
{
    let raw = |name: &str| {
        lookup(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let (settings, warning) =
        match PathSettings::from_lookup_with_base(
            home.clone(),
            base.clone(),
            &lookup,
        ) {
            Ok(settings) => (settings, None),
            Err(error) => {
                (PathSettings::standard(), Some(error.to_string()))
            }
        };

    let display = |path: &Path| path.display().to_string();
    let default_storage = settings.default_storage_path();
    let default_cache = default_storage.join(defaults::CACHE_DIR);
    let default_opencode = settings.default_opencode_config_path();
    let resolved = |name: &str| {
        raw(name)
            .map(|value| {
                resolve_path_with(&value, &home, &base)
                    .map(|path| display(&path))
                    .unwrap_or(value)
            })
            .unwrap_or_default()
    };

    let row = |name: &'static str,
               default: String,
               effective: String| EnvValue {
        name,
        default,
        effective,
    };
    let values = vec![
        row(
            env::CONFIG,
            "(none)".into(),
            raw(env::CONFIG)
                .map(|value| {
                    resolve_path_with(&value, &home, &base)
                        .map(|path| display(&path))
                        .unwrap_or(value)
                })
                .unwrap_or_else(|| "(none)".into()),
        ),
        row(
            env::CONFIG_DIR,
            format!("~/{}", defaults::CONFIG_DIR),
            display(&settings.config_dir),
        ),
        row(
            env::CONFIG_NAME,
            defaults::CONFIG_NAME.into(),
            settings.config_name.clone(),
        ),
        row(
            env::CONFIG_FALLBACK_NAME,
            defaults::CONFIG_FALLBACK_NAME.into(),
            settings.config_fallback_name.clone(),
        ),
        row(
            env::DATA_DIR,
            format!("~/{}", defaults::APP_DIR),
            display(&settings.data_dir),
        ),
        row(
            env::STORAGE_DIR,
            format!(
                "~/{}/{}/",
                defaults::APP_DIR,
                defaults::DATA_SUBDIR
            )
            .trim_end_matches('/')
            .to_string(),
            display(&default_storage),
        ),
        row(
            env::CACHE_DIR,
            "<storage>/.cache".into(),
            settings
                .cache_override
                .as_ref()
                .map(|path| display(path))
                .unwrap_or_else(|| display(&default_cache)),
        ),
        row(
            env::MARKDOWN_DIR,
            "(unset)".into(),
            settings
                .markdown_override
                .as_ref()
                .map(|path| display(path))
                .unwrap_or_else(|| "(unset)".into()),
        ),
        row(
            env::USERS_DIR,
            defaults::USERS_DIR.into(),
            settings.users_dir.clone(),
        ),
        row(
            env::PROJECTS_DIR,
            defaults::PROJECTS_DIR.into(),
            settings.projects_dir.clone(),
        ),
        row(
            env::METADATA_DB,
            defaults::METADATA_DB.into(),
            settings.metadata_db.clone(),
        ),
        row(
            env::PROFILES_DB,
            defaults::PROFILES_DB.into(),
            settings.profiles_db.clone(),
        ),
        row(
            env::PROMPTS_DB,
            defaults::PROMPTS_DB.into(),
            settings.prompts_db.clone(),
        ),
        row(
            env::PROJECT_MARKER,
            defaults::PROJECT_MARKER.into(),
            settings.project_marker.clone(),
        ),
        row(
            env::MARKDOWN_EXT,
            defaults::MARKDOWN_EXT.into(),
            settings.markdown_ext.clone(),
        ),
        row(
            env::EXPORT_KIND,
            defaults::EXPORT_KIND.into(),
            settings.export_kind.clone(),
        ),
        row(
            env::DIRECTORY,
            "(current directory)".into(),
            raw(env::DIRECTORY)
                .map(|_| resolved(env::DIRECTORY))
                .unwrap_or_else(|| display(&base)),
        ),
        row(
            env::LOG_FILE,
            "(disabled)".into(),
            raw(env::LOG_FILE)
                .map(|_| resolved(env::LOG_FILE))
                .unwrap_or_else(|| "(disabled)".into()),
        ),
        row(
            env::OPENCODE_CONFIG,
            format!("~/{}", defaults::CONFIG_DIR),
            display(&default_opencode),
        ),
        row(
            env::PLUGIN_SPEC,
            defaults::PLUGIN_SPEC.into(),
            settings.plugin_spec.clone(),
        ),
        row(
            env::EMBEDDING_MODEL,
            defaults::EMBEDDING_MODEL.into(),
            raw(env::EMBEDDING_MODEL)
                .unwrap_or_else(|| defaults::EMBEDDING_MODEL.into()),
        ),
    ];
    EnvReport { values, warning }
}

/// Resolve `~` against an explicit home directory.
///
/// Keeping the home parameter separate makes path handling deterministic in
/// tests. Relative paths are returned unchanged; use [`resolve_path_with`] to
/// make them absolute. Only `~` and `~/...`/`~\...` are expanded; `~user` is
/// left alone because that syntax means nothing on Windows.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use opencode_mem::paths::expand_path_with_home;
///
/// let home = Path::new("/home/tester");
/// assert_eq!(expand_path_with_home("~", home).unwrap(), home);
/// assert_eq!(
///     expand_path_with_home("~/notes", home).unwrap(),
///     home.join("notes")
/// );
/// assert_eq!(
///     expand_path_with_home("~user/notes", home).unwrap(),
///     Path::new("~user/notes")
/// );
/// assert!(expand_path_with_home("   ", home).is_err());
/// ```
pub fn expand_path_with_home(
    input: &str,
    home: &Path,
) -> Result<PathBuf> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return crate::error::bail_config("path is empty");
    }
    Ok(expand_tilde(trimmed, home))
}

fn expand_tilde(
    input: &str,
    home: &Path,
) -> PathBuf {
    if input == "~"
        || input.starts_with("~/")
        || input.starts_with("~\\")
    {
        let rest = input
            .trim_start_matches('~')
            .trim_start_matches(['/', '\\']);
        return if rest.is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        };
    }
    PathBuf::from(input)
}

/// Resolve a path string against `home` and `base` without touching the
/// filesystem.
///
/// Tilde prefixes expand against `home`; relative paths join `base` (normally
/// the process working directory or a config file's directory). `.` and `..`
/// are removed **lexically**, not by `canonicalize`. That distinction is
/// deliberate:
///
/// * the path does not have to exist yet (`export --output new/dir/file.json`);
/// * symlinks are not resolved, so a path the user typed is the path reported
///   back to them;
/// * Windows does not gain a `\\?\` extended-length prefix, which would leak
///   into JSON output and into `git -C` arguments.
///
/// A leading `..` that cannot be cancelled is kept (for relative bases); for
/// absolute paths it is dropped at the root.
///
/// # Examples
///
/// ```
/// use opencode_mem::paths::resolve_path_with;
///
/// let base = std::env::current_dir().unwrap();
/// let home = base.join("home");
///
/// assert_eq!(
///     resolve_path_with("notes/today.md", &home, &base).unwrap(),
///     base.join("notes").join("today.md")
/// );
/// assert_eq!(
///     resolve_path_with("~/notes", &home, &base).unwrap(),
///     home.join("notes")
/// );
/// // `..` is cancelled lexically even though `sub` may not exist.
/// assert_eq!(
///     resolve_path_with("sub/../file", &home, &base).unwrap(),
///     base.join("file")
/// );
/// assert!(resolve_path_with("", &home, &base).is_err());
/// ```
pub fn resolve_path_with(
    input: &str,
    home: &Path,
    base: &Path,
) -> Result<PathBuf> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return crate::error::bail_config("path is empty");
    }
    Ok(absolutize(base, &expand_tilde(trimmed, home)))
}

/// Path-typed variant of [`resolve_path_with`].
pub fn resolve_path_from_path(
    input: &Path,
    home: &Path,
    base: &Path,
) -> Result<PathBuf> {
    if input.as_os_str().is_empty() {
        return crate::error::bail_config("path is empty");
    }
    let text = input.to_string_lossy();
    Ok(absolutize(base, &expand_tilde(text.trim(), home)))
}

/// Resolve a CLI path against the current working directory.
pub fn resolve_cli(input: &Path) -> Result<PathBuf> {
    resolve_path_from_path(input, &home_dir(), &cwd())
}

/// Make `path` absolute relative to `base` and normalize it without touching
/// the filesystem.
///
/// # Examples
///
/// ```
/// use opencode_mem::paths::absolutize;
///
/// let base = std::env::current_dir().unwrap();
/// assert_eq!(absolutize(&base, std::path::Path::new("a/./b")), base.join("a/b"));
/// assert!(absolutize(&base, std::path::Path::new("a")).is_absolute());
/// ```
pub fn absolutize(
    base: &Path,
    path: &Path,
) -> PathBuf {
    let base = if base.is_absolute() {
        base.to_path_buf()
    } else {
        std::path::absolute(base)
            .unwrap_or_else(|_| base.to_path_buf())
    };
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    lexical_normalize(&joined)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                out.push(prefix.as_os_str())
            }
            Component::RootDir => {
                out.push(Component::RootDir.as_os_str())
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(
                    out.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    out.pop();
                } else if !path.is_absolute() {
                    out.push("..");
                }
            }
            Component::Normal(name) => out.push(name),
        }
    }
    out
}

/// Current working directory, or `.` when it cannot be determined.
pub fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Resolve and require an existing file.
///
/// A missing path maps to [`ErrorKind::NotFound`] (exit 5); an existing
/// directory maps to [`ErrorKind::Validation`] (exit 7). Both messages include
/// the resolved absolute path so relative-path mistakes are obvious.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
/// use opencode_mem::paths::require_file;
///
/// # fn main() -> anyhow::Result<()> {
/// let path = require_file(Path::new("notes.txt"), "input")?;
/// println!("reading {}", path.display());
/// # Ok(())
/// # }
/// ```
pub fn require_file(
    input: &Path,
    label: &str,
) -> Result<PathBuf> {
    let path = resolve_cli(input)?;
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => Ok(path),
        Ok(_) => crate::error::bail(
            ErrorKind::Validation,
            format!("{label} is not a file: {}", path.display()),
        ),
        Err(error) => crate::error::bail(
            ErrorKind::NotFound,
            format!(
                "{label} not found: {} ({error})",
                path.display()
            ),
        ),
    }
}

/// Resolve and require an existing directory.
///
/// Unlike [`require_file`], a missing directory is a configuration error
/// (exit 3) because it usually comes from `--directory`/`OPENCODE_MEM_DIRECTORY`
/// rather than from user input.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
/// use opencode_mem::paths::require_dir;
///
/// # fn main() -> anyhow::Result<()> {
/// let project = require_dir(Path::new("."), "directory")?;
/// println!("project root {}", project.display());
/// # Ok(())
/// # }
/// ```
pub fn require_dir(
    input: &Path,
    label: &str,
) -> Result<PathBuf> {
    let path = resolve_cli(input)?;
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.is_dir() => Ok(path),
        Ok(_) => crate::error::bail(
            ErrorKind::Validation,
            format!(
                "{label} is not a directory: {}",
                path.display()
            ),
        ),
        Err(error) => crate::error::bail(
            ErrorKind::Config,
            format!(
                "{label} not found: {} ({error})",
                path.display()
            ),
        ),
    }
}

/// Create a directory (and parents) when safe.
///
/// If the path exists but is a file, this returns an error of `kind` instead of
/// letting `create_dir_all` fail with an opaque OS error.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
/// use opencode_mem::error::ErrorKind;
/// use opencode_mem::paths::ensure_dir;
///
/// # fn main() -> anyhow::Result<()> {
/// ensure_dir(Path::new("exports/2026"), ErrorKind::Storage)?;
/// # Ok(())
/// # }
/// ```
pub fn ensure_dir(
    path: &Path,
    kind: crate::error::ErrorKind,
) -> Result<()> {
    if path.exists() && !path.is_dir() {
        return crate::error::bail(
            kind,
            format!(
                "expected a directory but found a file: {}",
                path.display()
            ),
        );
    }
    std::fs::create_dir_all(path).map_err(|error| {
        crate::error::app(
            kind,
            format!("create {}: {error}", path.display()),
        )
    })
}

/// Create the parent directory of a file path when safe. Returns the resolved
/// path so callers can write to it directly.
pub fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        ensure_dir(parent, crate::error::ErrorKind::Storage)?;
    }
    Ok(())
}

/// Validate a single file name (no directories, no traversal).
///
/// Used for every configurable on-disk name (`metadata.db`, `users`, shard
/// directories, ...). Accepting a path here would let an environment variable
/// escape the storage directory.
///
/// # Examples
///
/// ```
/// use opencode_mem::paths::validate_file_name;
///
/// assert_eq!(validate_file_name("metadata.db", "db").unwrap(), "metadata.db");
/// assert!(validate_file_name("../escape.db", "db").is_err());
/// assert!(validate_file_name("nested/meta.db", "db").is_err());
/// assert!(validate_file_name("", "db").is_err());
/// ```
pub fn validate_file_name(
    value: &str,
    label: &str,
) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return crate::error::bail_config(format!(
            "{label} must not be empty"
        ));
    }
    if trimmed == "." || trimmed == ".." {
        return crate::error::bail_config(format!(
            "{label} must be a file name, not {trimmed:?}"
        ));
    }
    if trimmed.contains(['/', '\\']) {
        return crate::error::bail_config(format!(
            "{label} must be a file name without path separators: {trimmed}"
        ));
    }
    if Path::new(trimmed).is_absolute() {
        return crate::error::bail_config(format!(
            "{label} must be relative: {trimmed}"
        ));
    }
    Ok(trimmed.to_string())
}

/// Validate a single directory name (no nested paths).
pub fn validate_dir_name(
    value: &str,
    label: &str,
) -> Result<String> {
    validate_file_name(value, label)
}

/// Normalize a Markdown extension: accept `md` or `.md`.
///
/// # Examples
///
/// ```
/// use opencode_mem::paths::normalize_extension;
///
/// assert_eq!(normalize_extension(".MD", "extension").unwrap(), "md");
/// assert_eq!(normalize_extension("markdown", "extension").unwrap(), "markdown");
/// assert!(normalize_extension(".", "extension").is_err());
/// ```
pub fn normalize_extension(
    value: &str,
    label: &str,
) -> Result<String> {
    let trimmed = value.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        return crate::error::bail_config(format!(
            "{label} must not be empty"
        ));
    }
    if trimmed.contains(['/', '\\']) {
        return crate::error::bail_config(format!(
            "{label} must not contain path separators: {value}"
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}

pub fn validate_label(
    value: &str,
    label: &str,
) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return crate::error::bail_config(format!(
            "{label} must not be empty"
        ));
    }
    Ok(trimmed.to_string())
}

/// User home directory, falling back to the working directory.
pub fn home_dir() -> PathBuf {
    dirs::home_dir()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(
        pairs: &'a [(&'a str, &'a str)]
    ) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_string())
        }
    }

    fn home() -> PathBuf {
        PathBuf::from("/home/tester")
    }

    /// Expected value for a path override after absolute-path resolution.
    fn resolved(input: &str) -> PathBuf {
        resolve_path_with(input, &home(), &cwd()).expect("resolve")
    }

    #[test]
    fn standard_names_match_the_typescript_defaults() {
        let paths = PathSettings::standard();
        assert_eq!(paths.config_name, "opencode-mem.jsonc");
        assert_eq!(paths.config_fallback_name, "opencode-mem.json");
        assert_eq!(paths.users_dir, "users");
        assert_eq!(paths.projects_dir, "projects");
        assert_eq!(paths.metadata_db, "metadata.db");
        assert_eq!(paths.profiles_db, "user-profiles.db");
        assert_eq!(paths.prompts_db, "user-prompts.db");
        assert_eq!(paths.project_marker, ".opencode-mem-project");
        assert_eq!(paths.markdown_ext, "md");
        assert_eq!(paths.export_kind, "opencode-mem-export");
    }

    #[test]
    fn environment_overrides_are_applied() {
        let paths = PathSettings::from_lookup(
            home(),
            lookup(&[
                (env::CONFIG_DIR, "~/cfg"),
                (env::CONFIG_NAME, "custom.jsonc"),
                (env::CONFIG_FALLBACK_NAME, "custom.json"),
                (env::DATA_DIR, "/var/lib/ocmem"),
                (env::STORAGE_DIR, "/srv/store"),
                (env::CACHE_DIR, "/srv/cache"),
                (env::MARKDOWN_DIR, "~/notes"),
                (env::USERS_DIR, "people"),
                (env::PROJECTS_DIR, "repos"),
                (env::METADATA_DB, "meta.db"),
                (env::PROFILES_DB, "profiles.db"),
                (env::PROMPTS_DB, "prompts.db"),
                (env::PROJECT_MARKER, ".marker"),
                (env::MARKDOWN_EXT, ".MD"),
                (env::EXPORT_KIND, "custom-export"),
            ]),
        )
        .expect("settings");
        assert_eq!(paths.config_dir, resolved("~/cfg"));
        assert_eq!(
            paths.config_primary(),
            resolved("~/cfg/custom.jsonc")
        );
        assert_eq!(
            paths.config_fallback(),
            resolved("~/cfg/custom.json")
        );
        assert_eq!(paths.data_dir, resolved("/var/lib/ocmem"));
        assert_eq!(
            paths.storage_override,
            Some(resolved("/srv/store"))
        );
        assert_eq!(
            paths.cache_override,
            Some(resolved("/srv/cache"))
        );
        assert_eq!(
            paths.markdown_override,
            Some(resolved("~/notes"))
        );
        assert_eq!(paths.users_dir, "people");
        assert_eq!(paths.projects_dir, "repos");
        assert_eq!(paths.metadata_db, "meta.db");
        assert_eq!(paths.profiles_db, "profiles.db");
        assert_eq!(paths.prompts_db, "prompts.db");
        assert_eq!(paths.project_marker, ".marker");
        assert_eq!(paths.markdown_ext, "md");
        assert_eq!(paths.export_kind, "custom-export");
    }

    #[test]
    fn default_storage_prefers_the_storage_override() {
        let paths = PathSettings::from_lookup(
            home(),
            lookup(&[(env::STORAGE_DIR, "/srv/store")]),
        )
        .expect("settings");
        assert_eq!(
            paths.default_storage_path(),
            resolved("/srv/store")
        );
    }

    #[test]
    fn default_storage_uses_the_data_directory() {
        let paths = PathSettings::from_lookup(home(), lookup(&[]))
            .expect("settings");
        assert_eq!(
            paths.default_storage_path(),
            PathBuf::from("/home/tester/.opencode-mem/data")
        );
    }

    #[test]
    fn file_names_reject_path_separators() {
        assert!(validate_file_name("nested/name.db", "db").is_err());
        assert!(
            validate_file_name(r"nested\name.db", "db").is_err()
        );
    }

    #[test]
    fn file_names_reject_traversal() {
        assert!(validate_file_name("..", "db").is_err());
        assert!(validate_file_name(".", "db").is_err());
    }

    #[test]
    fn file_names_accept_leading_dot() {
        assert_eq!(
            validate_file_name(".opencode-mem-project", "marker")
                .unwrap(),
            ".opencode-mem-project"
        );
    }

    #[test]
    fn extensions_accept_a_leading_dot_and_lowercase() {
        assert_eq!(normalize_extension(".MD", "ext").unwrap(), "md");
        assert_eq!(
            normalize_extension("markdown", "ext").unwrap(),
            "markdown"
        );
        assert!(normalize_extension("", "ext").is_err());
        assert!(normalize_extension("a/b", "ext").is_err());
    }

    #[test]
    fn expansions_handle_tilde_and_relative_paths() {
        assert_eq!(
            expand_path_with_home("~/notes", &home()).unwrap(),
            PathBuf::from("/home/tester/notes")
        );
        assert_eq!(
            expand_path_with_home("~", &home()).unwrap(),
            PathBuf::from("/home/tester")
        );
        assert_eq!(
            expand_path_with_home("relative/dir", &home()).unwrap(),
            PathBuf::from("relative/dir")
        );
        assert!(expand_path_with_home("  ", &home()).is_err());
    }

    #[test]
    fn markdown_names_follow_the_extension() {
        let paths = PathSettings::from_lookup(
            home(),
            lookup(&[(env::MARKDOWN_EXT, ".markdown")]),
        )
        .expect("settings");
        assert_eq!(
            paths.markdown_file_name("mem_1"),
            "mem_1.markdown"
        );
    }

    #[test]
    fn users_and_projects_paths_are_under_storage() {
        let paths = PathSettings::standard();
        let storage = PathBuf::from("/data/storage");
        assert_eq!(
            paths.users_path(&storage),
            PathBuf::from("/data/storage/users")
        );
        assert_eq!(
            paths.projects_path(&storage),
            PathBuf::from("/data/storage/projects")
        );
    }

    #[test]
    fn empty_environment_values_fall_back() {
        let paths = PathSettings::from_lookup(
            home(),
            lookup(&[
                (env::CONFIG_NAME, "   "),
                (env::MARKDOWN_EXT, " "),
            ]),
        )
        .expect("settings");
        assert_eq!(paths.config_name, "opencode-mem.jsonc");
        assert_eq!(paths.markdown_ext, "md");
    }

    #[test]
    fn env_report_lists_defaults_and_effective_values() {
        let report = env_values_from(lookup(&[]));
        assert!(report.warning.is_none());
        let row = |name: &str| {
            report
                .values
                .iter()
                .find(|value| value.name == name)
                .unwrap_or_else(|| panic!("missing {name}"))
        };
        assert_eq!(row(env::METADATA_DB).default, "metadata.db");
        assert_eq!(row(env::METADATA_DB).effective, "metadata.db");
        assert_eq!(row(env::MARKDOWN_EXT).effective, "md");
        assert_eq!(row(env::MARKDOWN_DIR).effective, "(unset)");
        assert_eq!(row(env::LOG_FILE).effective, "(disabled)");
    }

    #[test]
    fn env_report_reflects_overrides() {
        let report = env_values_from(lookup(&[
            (env::USERS_DIR, "people"),
            (env::MARKDOWN_EXT, ".MARKDOWN"),
            (env::STORAGE_DIR, "/srv/store"),
            (env::EMBEDDING_MODEL, "builtin/hash"),
        ]));
        let row = |name: &str| {
            report
                .values
                .iter()
                .find(|value| value.name == name)
                .unwrap()
        };
        assert_eq!(row(env::USERS_DIR).effective, "people");
        assert_eq!(row(env::MARKDOWN_EXT).effective, "markdown");
        assert_eq!(
            row(env::STORAGE_DIR).effective,
            resolved("/srv/store")
                .display()
                .to_string()
        );
        assert_eq!(row(env::METADATA_DB).effective, "metadata.db");
        assert_eq!(
            row(env::EMBEDDING_MODEL).effective,
            "builtin/hash"
        );
    }

    #[test]
    fn env_report_warns_about_invalid_overrides() {
        let report = env_values_from(lookup(&[(
            env::METADATA_DB,
            "nested/meta.db",
        )]));
        assert!(report.warning.is_some());
        assert!(
            report
                .values
                .iter()
                .any(|value| value.name == env::METADATA_DB)
        );
    }
}
