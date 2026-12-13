//! Command-line surface. Everything here is pure argument parsing; work is done
//! on a dedicated worker thread by `runtime`.

use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "opencode-mem",
    version,
    about = "Persistent local memory for AI coding agents (console edition)",
    long_about = None
)]
pub struct Cli {
    /// Explicit JSONC config file (also OPENCODE_MEM_CONFIG).
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// Directory used to resolve the project/user identity
    /// (also OPENCODE_MEM_DIRECTORY).
    #[arg(long, global = true, value_name = "DIR")]
    pub directory: Option<PathBuf>,
    /// Machine-readable output where supported.
    #[arg(long, global = true)]
    pub json: bool,
    /// Print extra diagnostics to stderr.
    #[arg(long, global = true, short = 'v')]
    pub verbose: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ScopeArg {
    User,
    Project,
    #[value(name = "all-projects")]
    AllProjects,
}

impl ScopeArg {
    pub fn as_str(self) -> &'static str {
        match self {
            ScopeArg::User => "user",
            ScopeArg::Project => "project",
            ScopeArg::AllProjects => "all-projects",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Store a new memory.
    Add(AddArgs),
    /// Semantic + keyword search.
    Search(SearchArgs),
    /// List recent memories.
    List(ListArgs),
    /// Show one memory by id.
    Get(GetArgs),
    /// Update content, tags, type, pin state or metadata.
    Update(UpdateArgs),
    /// Move a memory to trash (or delete permanently with --hard).
    Delete(DeleteArgs),
    /// Restore a memory from trash.
    Restore(RestoreArgs),
    /// List trashed memories.
    Trash(TrashArgs),
    /// Permanently remove old trash entries.
    Purge(PurgeArgs),
    /// Pin a memory so cleanup and dedup keep it.
    Pin(IdArgs),
    /// Unpin a memory.
    Unpin(IdArgs),
    /// Inspect or learn the cross-project user profile.
    Profile(ProfileArgs),
    /// Turn a conversation transcript into a memory.
    Capture(CaptureArgs),
    /// Connect related memories into insight memories.
    Dream(DreamArgs),
    /// Find (and optionally retire) near-duplicates.
    Dedup(DedupArgs),
    /// Retention cleanup and trash purge.
    Cleanup(CleanupArgs),
    /// Storage statistics.
    Stats,
    /// Export memories as portable JSON.
    Export(ExportArgs),
    /// Import a portable JSON export.
    Import(ImportArgs),
    /// List shard files and row counts.
    Shards,
    /// Validate shards and optionally re-embed everything.
    Migrate(MigrateArgs),
    /// Rebuild the semantic index from Markdown files.
    Reindex,
    /// Watch the Markdown vault and reindex on change.
    Watch,
    /// Print or initialize configuration.
    Config(ConfigArgs),
    /// Download/initialize the embedding backend.
    Warmup,
    /// Create storage directories and databases.
    Init,
    /// Register this tool in an OpenCode config (soft self-install).
    Install(InstallArgs),
    /// Remove this tool from an OpenCode config.
    Uninstall(InstallArgs),
}

#[derive(Debug, Args)]
pub struct InstallArgs {
    /// OpenCode config file or directory. Defaults to the global OpenCode
    /// config (~/.config/opencode/opencode.jsonc).
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
    /// Plugin entry to write into the `plugins` array
    /// (also OPENCODE_MEM_PLUGIN_SPEC; default: opencode-mem).
    #[arg(long, value_name = "SPEC")]
    pub plugin: Option<String>,
    /// Show the resulting file without writing it.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// Memory text. Reads stdin when omitted; use "-" for explicit stdin.
    #[arg(value_name = "CONTENT")]
    pub content: Option<String>,
    /// Read memory text from a file.
    #[arg(
        short = 'f',
        long,
        value_name = "PATH",
        conflicts_with = "content"
    )]
    pub file: Option<PathBuf>,
    #[arg(long, value_delimiter = ',', value_name = "TAG")]
    pub tags: Vec<String>,
    #[arg(long = "type", value_name = "TYPE")]
    pub memory_type: Option<String>,
    #[arg(long, value_enum)]
    pub scope: Option<ScopeArg>,
    #[arg(long)]
    pub pinned: bool,
    /// Extra metadata as a JSON object.
    #[arg(long, value_name = "JSON")]
    pub metadata: Option<String>,
    /// Explicit id (mostly for imports/replays).
    #[arg(long, value_name = "ID")]
    pub id: Option<String>,
    #[arg(long, value_name = "SESSION")]
    pub session_id: Option<String>,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    #[arg(value_name = "QUERY")]
    pub query: String,
    #[arg(short, long, default_value_t = 10)]
    pub limit: usize,
    #[arg(short = 't', long, value_name = "0..1")]
    pub threshold: Option<f32>,
    #[arg(long, value_enum)]
    pub scope: Option<ScopeArg>,
    #[arg(long, value_name = "SESSION")]
    pub exclude_session: Option<String>,
    #[arg(long, value_name = "DAYS")]
    pub max_age_days: Option<u64>,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[arg(short, long, default_value_t = 20)]
    pub limit: usize,
    #[arg(long, default_value_t = 0)]
    pub offset: usize,
    #[arg(long, value_enum)]
    pub scope: Option<ScopeArg>,
    #[arg(long = "type", value_name = "TYPE")]
    pub memory_type: Option<String>,
    #[arg(long, value_delimiter = ',', value_name = "TAG")]
    pub tag: Vec<String>,
    #[arg(long)]
    pub include_deleted: bool,
}

#[derive(Debug, Args)]
pub struct GetArgs {
    #[arg(value_name = "ID")]
    pub id: String,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    #[arg(value_name = "ID")]
    pub id: String,
    #[arg(short, long, value_name = "TEXT")]
    pub content: Option<String>,
    #[arg(
        short = 'f',
        long,
        value_name = "PATH",
        conflicts_with = "content"
    )]
    pub file: Option<PathBuf>,
    #[arg(long, value_delimiter = ',', value_name = "TAG")]
    pub tags: Vec<String>,
    #[arg(long)]
    pub clear_tags: bool,
    #[arg(long = "type", value_name = "TYPE")]
    pub memory_type: Option<String>,
    #[arg(long)]
    pub pin: bool,
    #[arg(long)]
    pub unpin: bool,
    /// Merge these keys into the metadata object.
    #[arg(long, value_name = "JSON")]
    pub metadata: Option<String>,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    #[arg(value_name = "ID")]
    pub id: String,
    /// Skip trash and delete immediately.
    #[arg(long)]
    pub hard: bool,
    #[arg(long, value_name = "REASON")]
    pub reason: Option<String>,
}

#[derive(Debug, Args)]
pub struct RestoreArgs {
    #[arg(value_name = "ID")]
    pub id: String,
}

#[derive(Debug, Args)]
pub struct TrashArgs {
    #[arg(short, long, default_value_t = 20)]
    pub limit: usize,
    #[arg(long, value_enum)]
    pub scope: Option<ScopeArg>,
}

#[derive(Debug, Args)]
pub struct PurgeArgs {
    /// Only purge entries deleted more than this many days ago.
    #[arg(long, value_name = "DAYS")]
    pub older_than_days: Option<u64>,
    /// Actually delete. Without this flag only a report is printed.
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct IdArgs {
    #[arg(value_name = "ID")]
    pub id: String,
}

#[derive(Debug, Args)]
pub struct ProfileArgs {
    #[command(subcommand)]
    pub command: ProfileCommand,
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Show the stored profile.
    Show {
        /// Render the compact context block instead of raw JSON.
        #[arg(long)]
        context: bool,
    },
    /// Learn/refresh the profile with the configured LLM.
    Learn {
        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value_t = 40)]
        prompts: usize,
        #[arg(long, default_value_t = 40)]
        memories: usize,
    },
    /// Show profile changelog entries.
    History {
        #[arg(short, long, default_value_t = 10)]
        limit: usize,
    },
}

#[derive(Debug, Args)]
pub struct CaptureArgs {
    /// Transcript JSON file. Reads stdin when omitted.
    #[arg(short, long, value_name = "PATH")]
    pub transcript: Option<PathBuf>,
    /// Override the detected user prompt.
    #[arg(long, value_name = "TEXT")]
    pub prompt: Option<String>,
    #[arg(long, value_name = "SESSION")]
    pub session: Option<String>,
    #[arg(long)]
    pub dry_run: bool,
    #[arg(long, value_name = "LANG")]
    pub language: Option<String>,
}

#[derive(Debug, Args)]
pub struct DreamArgs {
    #[arg(long, value_name = "0..1")]
    pub threshold: Option<f32>,
    #[arg(long, default_value_t = 5)]
    pub max_groups: usize,
    #[arg(long)]
    pub cross_project: bool,
    #[arg(long)]
    pub apply: bool,
}

#[derive(Debug, Args)]
pub struct DedupArgs {
    #[arg(long, value_name = "0..1")]
    pub threshold: Option<f32>,
    #[arg(long)]
    pub cross_project: bool,
    #[arg(long)]
    pub apply: bool,
}

#[derive(Debug, Args)]
pub struct CleanupArgs {
    #[arg(long, value_name = "DAYS")]
    pub retention_days: Option<u64>,
    #[arg(long, value_name = "DAYS")]
    pub purge_trash_days: Option<u64>,
    #[arg(long)]
    pub apply: bool,
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    /// Write to a file instead of stdout.
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,
    #[arg(long, value_enum)]
    pub scope: Option<ScopeArg>,
    #[arg(long)]
    pub include_deleted: bool,
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// Read from a file instead of stdin.
    #[arg(short, long, value_name = "PATH")]
    pub input: Option<PathBuf>,
    /// Replace memories whose ids already exist.
    #[arg(long)]
    pub overwrite: bool,
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct MigrateArgs {
    /// Recompute every embedding with the configured model.
    #[arg(long)]
    pub reembed: bool,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show resolved configuration.
    Show,
    /// Write the template config if it does not exist.
    Init,
    /// Print the config directory and active config path.
    Path,
}
