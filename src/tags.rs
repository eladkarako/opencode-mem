//! Project / user identity tags. Marker file wins over git detection, exactly
//! like the original plugin.
//!
//! # How identity is derived (and why it is weird)
//!
//! Container tags have the shape `{prefix}_{scope}_{hash16}`. The **prefix is
//! not fixed**: it comes from `containerTagPrefix` (default `opencode`) and may
//! itself contain underscores. [`parse_container_tag`] therefore looks at the
//! last two segments instead of splitting on the first two.
//!
//! Project identity, in order:
//!
//! 1. a `.opencode-mem-project` marker found by walking up from the working
//!    directory. The marker makes the identity **path-based**, so two clones of
//!    the same repository in different directories get separate memories.
//! 2. otherwise the Git common directory (`.git`), which makes all worktrees of
//!    one repository share a project identity;
//! 3. otherwise `remote.origin.url`;
//! 4. otherwise the absolute path.
//!
//! User identity uses `git config user.email`, then `user.name`, then `$USER` /
//! `$USERNAME`, then `anonymous`. Hashing these strings is intentional: the
//! shard filename must be filesystem-safe and stable across machines, and the
//! TypeScript build uses the same 16-hex-character SHA-256 prefix.

use crate::config::{Config, hash16};
use crate::privacy::sanitize_memory_content;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const PROJECT_MARKER: &str =
    crate::paths::defaults::PROJECT_MARKER;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    User,
    Project,
}

impl Scope {
    /// Stable lowercase name used in container tags and shard filenames.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::tags::Scope;
    ///
    /// assert_eq!(Scope::User.as_str(), "user");
    /// assert_eq!(Scope::Project.as_str(), "project");
    /// ```
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::User => "user",
            Scope::Project => "project",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TagInfo {
    pub tag: String,
    pub display_name: String,
    pub user_name: Option<String>,
    pub user_email: Option<String>,
    pub project_path: Option<String>,
    pub project_name: Option<String>,
    pub git_repo_url: Option<String>,
}

impl TagInfo {
    /// Split the container tag into its scope and 16-hex hash.
    ///
    /// Falls back to `(Project, "0000000000000000")` for malformed tags; shard
    /// discovery treats that as an unknown project rather than erroring.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencode_mem::tags::{parse_container_tag, Scope, TagInfo};
    ///
    /// let info = TagInfo {
    ///     tag: "opencode_project_0123456789abcdef".into(),
    ///     display_name: String::new(),
    ///     user_name: None,
    ///     user_email: None,
    ///     project_path: None,
    ///     project_name: None,
    ///     git_repo_url: None,
    /// };
    /// assert_eq!(info.scope_hash(), (Scope::Project, "0123456789abcdef".into()));
    ///
    /// let malformed = TagInfo { tag: "nope".into(), ..info };
    /// assert_eq!(malformed.scope_hash().1, "0000000000000000");
    /// ```
    pub fn scope_hash(&self) -> (Scope, String) {
        parse_container_tag(&self.tag)
            .unwrap_or((Scope::Project, "0000000000000000".into()))
    }
}

pub fn canonical_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .to_string()
}

fn normalize_for_identity(path: &Path) -> String {
    display_path(path).replace('\\', "/")
}

pub fn find_marker_project_root(
    directory: &Path,
    marker: &str,
) -> Option<PathBuf> {
    let mut current = canonical_path(directory);
    loop {
        if current.join(marker).exists() {
            return Some(current);
        }
        match current.parent() {
            Some(parent) if parent != current => {
                current = parent.to_path_buf()
            }
            _ => return None,
        }
    }
}

fn run_git(
    args: &[&str],
    directory: &Path,
) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout)
        .trim()
        .to_string();
    if text.is_empty() { None } else { Some(text) }
}

pub fn get_git_email(directory: &Path) -> Option<String> {
    run_git(&["config", "user.email"], directory)
}

pub fn get_git_name(directory: &Path) -> Option<String> {
    run_git(&["config", "user.name"], directory)
}

pub fn get_git_repo_url(directory: &Path) -> Option<String> {
    run_git(&["config", "--get", "remote.origin.url"], directory)
}

pub fn get_git_common_dir(directory: &Path) -> Option<PathBuf> {
    let value =
        run_git(&["rev-parse", "--git-common-dir"], directory)?;
    let path = PathBuf::from(value);
    let resolved = if path.is_absolute() {
        path
    } else {
        directory.join(path)
    };
    if resolved.exists() {
        Some(canonical_path(&resolved))
    } else {
        Some(resolved)
    }
}

pub fn get_git_top_level(directory: &Path) -> Option<PathBuf> {
    run_git(&["rev-parse", "--show-toplevel"], directory)
        .map(PathBuf::from)
}

fn git_project_root(directory: &Path) -> PathBuf {
    if let Some(common) = get_git_common_dir(directory)
        && common
            .file_name()
            .map(|n| n == ".git")
            .unwrap_or(false)
        && let Some(parent) = common.parent()
    {
        return parent.to_path_buf();
    }
    if let Some(top) = get_git_top_level(directory) {
        return top;
    }
    directory.to_path_buf()
}

fn git_project_identity(directory: &Path) -> String {
    if let Some(common) = get_git_common_dir(directory) {
        return format!(
            "git-common:{}",
            normalize_for_identity(&common)
        );
    }
    if let Some(url) = get_git_repo_url(directory) {
        return format!("remote:{url}");
    }
    format!("path:{}", normalize_for_identity(directory))
}

pub fn get_project_root(
    directory: &Path,
    marker: &str,
) -> PathBuf {
    find_marker_project_root(directory, marker)
        .unwrap_or_else(|| git_project_root(directory))
}

pub fn get_project_name(directory: &Path) -> String {
    let normalized = normalize_for_identity(directory);
    normalized
        .split('/')
        .rfind(|part| !part.is_empty() && *part != ".")
        .map(|part| part.to_string())
        .unwrap_or_else(|| display_path(directory))
}

pub fn get_user_tag_info(
    directory: &Path,
    config: &Config,
) -> TagInfo {
    let email = if config
        .user_email_override
        .trim()
        .is_empty()
    {
        get_git_email(directory)
    } else {
        Some(config.user_email_override.clone())
    };
    let name = if config
        .user_name_override
        .trim()
        .is_empty()
    {
        get_git_name(directory)
    } else {
        Some(config.user_name_override.clone())
    };

    if let Some(email) = email {
        let hash = hash16(email.to_ascii_lowercase().as_bytes());
        return TagInfo {
            tag: format!(
                "{}_user_{hash}",
                config.container_tag_prefix
            ),
            display_name: name
                .clone()
                .unwrap_or_else(|| email.clone()),
            user_name: name,
            user_email: Some(email),
            project_path: None,
            project_name: None,
            git_repo_url: None,
        };
    }

    let fallback = name
        .clone()
        .or_else(|| std::env::var("USER").ok())
        .or_else(|| std::env::var("USERNAME").ok())
        .unwrap_or_else(|| "anonymous".into());
    let hash = hash16(fallback.as_bytes());
    TagInfo {
        tag: format!("{}_user_{hash}", config.container_tag_prefix),
        display_name: fallback.clone(),
        user_name: Some(fallback),
        user_email: None,
        project_path: None,
        project_name: None,
        git_repo_url: None,
    }
}

pub fn get_project_tag_info(
    directory: &Path,
    config: &Config,
) -> TagInfo {
    let marker_root = find_marker_project_root(
        directory,
        &config.paths.project_marker,
    );
    let project_root = marker_root
        .clone()
        .unwrap_or_else(|| git_project_root(directory));
    let project_identity = if marker_root.is_some() {
        format!("path:{}", normalize_for_identity(&project_root))
    } else {
        git_project_identity(&project_root)
    };
    let hash = hash16(project_identity.as_bytes());
    let git_repo_url = if marker_root.is_some() {
        None
    } else {
        get_git_repo_url(directory)
    };
    TagInfo {
        tag: format!(
            "{}_project_{hash}",
            config.container_tag_prefix
        ),
        display_name: display_path(&project_root),
        user_name: None,
        user_email: None,
        project_path: Some(display_path(&project_root)),
        project_name: Some(get_project_name(&project_root)),
        git_repo_url,
    }
}

/// Parse `{prefix}_{scope}_{hash16}` into a scope and hash.
///
/// Only the last two `_`-separated segments matter, so a custom prefix such as
/// `team_memory` works unchanged. The hash is validated as exactly 16 lowercase
/// hex characters; an uppercase or truncated hash is rejected because shard
/// filenames are case-sensitive on Linux.
///
/// # Examples
///
/// ```
/// use opencode_mem::tags::{parse_container_tag, Scope};
///
/// assert_eq!(
///     parse_container_tag("opencode_project_0123456789abcdef"),
///     Some((Scope::Project, "0123456789abcdef".into()))
/// );
/// assert_eq!(
///     parse_container_tag("team_memory_user_fedcba9876543210"),
///     Some((Scope::User, "fedcba9876543210".into()))
/// );
/// assert_eq!(parse_container_tag("opencode_project_XYZ"), None);
/// assert_eq!(parse_container_tag("not-a-container"), None);
/// ```
pub fn parse_container_tag(tag: &str) -> Option<(Scope, String)> {
    let parts: Vec<&str> = tag.split('_').collect();
    if parts.len() < 3 {
        return None;
    }
    let scope = match parts[parts.len() - 2] {
        "user" => Scope::User,
        "project" => Scope::Project,
        _ => return None,
    };
    let hash = parts[parts.len() - 1];
    if hash.len() == 16
        && hash.chars().all(|c| {
            c.is_ascii_hexdigit() && !c.is_ascii_uppercase()
        })
    {
        Some((scope, hash.to_string()))
    } else {
        None
    }
}

/// Sanitize, trim and cap user-supplied tags.
///
/// Tags are stored as a comma-joined string and echoed back in JSON, so they go
/// through the same credential redaction as memory content. The cap of eight is
/// a UI/context-size limit, not a database limit.
///
/// # Examples
///
/// ```
/// use opencode_mem::tags::sanitize_tags;
///
/// let tags = vec!["  rust  ".to_string(), String::new(), "sqlite".to_string()];
/// assert_eq!(sanitize_tags(&tags), vec!["rust".to_string(), "sqlite".to_string()]);
///
/// let too_many: Vec<String> = (0..12).map(|n| format!("tag{n}")).collect();
/// assert_eq!(sanitize_tags(&too_many).len(), 8);
/// ```
pub fn sanitize_tags(tags: &[String]) -> Vec<String> {
    tags.iter()
        .map(|tag| {
            sanitize_memory_content(tag)
                .trim()
                .to_string()
        })
        .filter(|tag| !tag.is_empty())
        .take(8)
        .collect()
}

pub fn user_tag_for_memory(
    memory_container: &str,
    config: &Config,
    directory: &Path,
) -> String {
    if parse_container_tag(memory_container)
        .map(|(scope, _)| scope == Scope::User)
        .unwrap_or(false)
    {
        memory_container.to_string()
    } else {
        get_user_tag_info(directory, config).tag
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "opencode-mem-tags-{label}-{}-{}",
            std::process::id(),
            crate::store::now_ms()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn scope_names_are_stable() {
        assert_eq!(Scope::User.as_str(), "user");
        assert_eq!(Scope::Project.as_str(), "project");
    }

    #[test]
    fn parses_user_and_project_container_tags() {
        assert_eq!(
            parse_container_tag("opencode_user_0123456789abcdef"),
            Some((Scope::User, "0123456789abcdef".into()))
        );
        assert_eq!(
            parse_container_tag("opencode_project_fedcba9876543210"),
            Some((Scope::Project, "fedcba9876543210".into()))
        );
    }

    #[test]
    fn rejects_malformed_container_tags() {
        assert!(parse_container_tag("short").is_none());
        assert!(
            parse_container_tag("opencode_unknown_0123456789abcdef")
                .is_none()
        );
        assert!(
            parse_container_tag("opencode_user_NOTHEX").is_none()
        );
        assert!(
            parse_container_tag("opencode_user_0123456789ABCDEF")
                .is_none()
        );
    }

    #[test]
    fn project_name_is_the_last_path_component() {
        assert_eq!(get_project_name(Path::new("/a/b/c")), "c");
        assert_eq!(get_project_name(Path::new("c:\\a\\b\\c")), "c");
    }

    #[test]
    fn marker_search_walks_up_the_tree() {
        let root = temp_dir("marker");
        let nested = root.join("a").join("b");
        fs::create_dir_all(&nested).unwrap();
        let marker = ".test-opencode-mem-marker";
        fs::write(root.join(marker), "").unwrap();
        let found =
            find_marker_project_root(&nested, marker).unwrap();
        assert_eq!(canonical_path(&found), canonical_path(&root));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_marker_returns_none() {
        let root = temp_dir("nomarker");
        assert!(
            find_marker_project_root(
                &root,
                ".this-marker-does-not-exist-ocmem"
            )
            .is_none()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tag_sanitization_filters_empty_and_caps_count() {
        let tags: Vec<String> = (0..12)
            .map(|index| format!(" tag{index} "))
            .chain(std::iter::once("   ".into()))
            .collect();
        let sanitized = sanitize_tags(&tags);
        assert_eq!(sanitized.len(), 8);
        assert!(
            sanitized
                .iter()
                .all(|tag| !tag.is_empty())
        );
    }
}
