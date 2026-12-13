//! Command execution. Runs on a dedicated worker thread; the main thread only
//! parses arguments and reports the final result.
//!
//! # Ordering rules that matter
//!
//! * `install`/`uninstall` run **before** `Config::load`. They edit the OpenCode
//!   config file itself, so they must still work when the config is broken,
//!   missing, or points at a storage directory the user cannot create.
//! * `config` and `init` are handled before `Store::open`, because their job is
//!   to describe or create what `Store::open` would need.
//! * Everything else opens the store once. Shards are discovered lazily, so a
//!   command that only touches `metadata.db` does not scan every shard.
//! * `--verbose` diagnostics go to stderr **and** the log file. Standard output
//!   stays pure JSON when `--json` is set, so the output can be piped to `jq`.
//!
//! # Directory resolution
//!
//! `--directory` wins over `OPENCODE_MEM_DIRECTORY`, which wins over the process
//! working directory. The winner is resolved to an absolute, existing directory
//! before any tag is computed; that absolute path is what shard identity and
//! project names are derived from, so running from a symlink or a relative path
//! cannot silently create a second project.

use crate::capture::{self, CaptureOptions, ProfileLearnOptions};
use crate::cli::*;
use crate::config::{Config, config_summary, ensure_storage};
use crate::dedup;
use crate::dream;
use crate::embedding::EmbedTask;
use crate::input::{parse_metadata, read_stdin};
use crate::install;
use crate::llm::Llm;
use crate::maintenance;
use crate::markdown;
use crate::portability;
use crate::render::{
    format_ms, memory_value, one_line, redact_secrets,
};
use crate::store::{
    AddMemoryInput, ListFilters, MemoryRecord, SearchQuery, Store,
};
use crate::tags::{get_project_tag_info, get_user_tag_info};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Execute one parsed command and return the process result.
///
/// This is the function the worker thread calls. It never prints to stdout for
/// errors; the binary's main thread formats those with the right exit code.
///
/// # Examples
///
/// ```no_run
/// use clap::CommandFactory;
/// use opencode_mem::cli::Cli;
/// use opencode_mem::runtime::run;
///
/// # fn main() -> anyhow::Result<()> {
/// let cli = Cli::command().try_get_matches_from(["opencode-mem", "stats"]).unwrap();
/// let cli = <Cli as clap::FromArgMatches>::from_arg_matches(&cli)?;
/// run(cli)?;
/// # Ok(())
/// # }
/// ```
pub fn run(cli: Cli) -> Result<()> {
    if let Command::Install(args) | Command::Uninstall(args) =
        &cli.command
    {
        let mode = if matches!(cli.command, Command::Uninstall(_)) {
            install::Mode::Uninstall
        } else {
            install::Mode::Install
        };
        return run_install(args, mode, cli.json);
    }

    let loaded = Config::load(cli.config.as_deref())?;
    let json_output = cli.json;
    if cli.verbose {
        let message = format!(
            "config: {}; storage: {}",
            loaded
                .source
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "(defaults)".into()),
            loaded.config.storage_path
        );
        eprintln!("{message}");
        crate::logging::log(&message);
    }
    let directory = resolve_directory(cli.directory.as_deref())?;

    if let Command::Config(args) = &cli.command {
        return run_config(args, &loaded, json_output);
    }
    let config = loaded.config.clone();
    if let Command::Init = cli.command {
        ensure_storage(&config)?;
        let store = Store::open(config)?;
        return emit_ok(
            json_output,
            &json!({"storage": store.root().display().to_string()}),
            &format!("storage ready: {}", store.root().display()),
        );
    }

    let store = Store::open(config.clone())?;

    match cli.command {
        Command::Add(args) => {
            add(&store, &config, &directory, args, json_output)
        }
        Command::Search(args) => {
            search(&store, &config, &directory, args, json_output)
        }
        Command::List(args) => {
            list(&store, &config, &directory, args, json_output)
        }
        Command::Get(args) => get(&store, args, json_output),
        Command::Update(args) => update(&store, args, json_output),
        Command::Delete(args) => delete(&store, args, json_output),
        Command::Restore(args) => restore(&store, args, json_output),
        Command::Trash(args) => {
            trash(&store, &config, &directory, args, json_output)
        }
        Command::Purge(args) => {
            purge(&store, &config, args, json_output)
        }
        Command::Pin(args) => {
            set_pin(&store, args, true, json_output)
        }
        Command::Unpin(args) => {
            set_pin(&store, args, false, json_output)
        }
        Command::Profile(args) => {
            profile(&store, &config, &directory, args, json_output)
        }
        Command::Capture(args) => capture_cmd(
            &store,
            &config,
            &directory,
            args,
            json_output,
        ),
        Command::Dream(args) => {
            dream_cmd(&store, &config, args, json_output)
        }
        Command::Dedup(args) => {
            dedup_cmd(&store, &config, args, json_output)
        }
        Command::Cleanup(args) => {
            cleanup_cmd(&store, &config, args, json_output)
        }
        Command::Stats => stats(&store, json_output),
        Command::Export(args) => {
            export(&store, &config, &directory, args)
        }
        Command::Import(args) => import(&store, args, json_output),
        Command::Shards => shards(&store, json_output),
        Command::Migrate(args) => migrate(&store, args, json_output),
        Command::Reindex => {
            reindex(&store, &config, &directory, json_output)
        }
        Command::Watch => watch(&store, &config, &directory),
        Command::Warmup => {
            maintenance::warmup(&store)?;
            emit_ok(
                json_output,
                &json!({"warm": true}),
                "embedding backend ready",
            )
        }
        Command::Config(_)
        | Command::Init
        | Command::Install(_)
        | Command::Uninstall(_) => {
            unreachable!()
        }
    }
}

/// Resolve `--directory`/`OPENCODE_MEM_DIRECTORY` to an existing absolute
/// directory. Falls back to the current working directory.
fn resolve_directory(explicit: Option<&Path>) -> Result<PathBuf> {
    let value = match explicit {
        Some(path) => Some(path.to_path_buf()),
        None => std::env::var(crate::paths::env::DIRECTORY)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
    };
    match value {
        Some(path) => {
            let resolved = crate::paths::resolve_cli(&path)?;
            if resolved.is_dir() {
                Ok(resolved)
            } else if resolved.exists() {
                crate::error::bail(
                    crate::error::ErrorKind::Config,
                    format!(
                        "directory is not a directory: {}",
                        resolved.display()
                    ),
                )
            } else {
                crate::error::bail(
                    crate::error::ErrorKind::Config,
                    format!(
                        "directory not found: {}",
                        resolved.display()
                    ),
                )
            }
        }
        None => Ok(crate::paths::cwd()),
    }
}

/// Soft self-install/uninstall. Runs before configuration loading because it
/// may target a fresh OpenCode config directory.
fn run_install(
    args: &InstallArgs,
    mode: install::Mode,
    json_output: bool,
) -> Result<()> {
    let settings = crate::paths::PathSettings::from_env()?;
    let plugin = match args.plugin.as_deref() {
        Some(value) => {
            crate::paths::validate_label(value, "--plugin")?
        }
        None => settings.plugin_spec.clone(),
    };
    let target =
        install::resolve_target(args.path.as_deref(), &settings)?;
    let outcome =
        install::apply(&target, &plugin, mode, args.dry_run)?;

    let verb = match (mode, outcome.changed, outcome.created) {
        (install::Mode::Install, true, true) => "created",
        (install::Mode::Install, true, false) => "installed",
        (install::Mode::Install, false, _) => "already installed",
        (install::Mode::Uninstall, true, _) => "removed",
        (install::Mode::Uninstall, false, _) => "not installed",
    };
    let message = if args.dry_run && outcome.changed {
        format!(
            "would be {verb}: {} (dry run)",
            outcome.path.display()
        )
    } else {
        format!(
            "{verb}: {} ({})",
            outcome.path.display(),
            outcome.plugin
        )
    };
    emit_ok(
        json_output,
        &json!({
            "path": outcome.path.display().to_string(),
            "plugin": outcome.plugin,
            "changed": outcome.changed,
            "created": outcome.created,
            "dryRun": args.dry_run,
        }),
        &message,
    )
}

fn add(
    store: &Store,
    config: &Config,
    directory: &Path,
    args: AddArgs,
    json_output: bool,
) -> Result<()> {
    let content =
        match (args.content.as_deref(), args.file.as_deref()) {
            (_, Some(path)) => {
                let path = crate::paths::require_file(path, "file")?;
                std::fs::read_to_string(&path).with_context(
                    || format!("read {}", path.display()),
                )?
            }
            (Some("-"), None) => read_stdin()?,
            (Some(text), None) => text.to_string(),
            (None, None) => read_stdin()?,
        };
    let scope = scope_name(config, args.scope);
    if scope == "all-projects" {
        return crate::error::bail_validation(
            "cannot add a memory to all-projects; use --scope project or --scope user",
        );
    }
    let container_tag =
        resolve_container(config, directory, &scope)?;
    let project = get_project_tag_info(directory, config);
    let user = get_user_tag_info(directory, config);
    let metadata = parse_metadata(args.metadata.as_deref())?;
    let (display_name, project_path, project_name, git_repo_url) =
        if scope == "user" {
            (Some(user.display_name.clone()), None, None, None)
        } else {
            (
                Some(project.display_name.clone()),
                project.project_path.clone(),
                project.project_name.clone(),
                project.git_repo_url.clone(),
            )
        };
    let outcome = store.add_memory(AddMemoryInput {
        id: args.id,
        content,
        container_tag,
        memory_type: args.memory_type,
        tags: args.tags,
        source: Some("cli".into()),
        session_id: args.session_id,
        metadata,
        pinned: args.pinned,
        display_name,
        user_name: user.user_name.clone(),
        user_email: user.user_email.clone(),
        project_path,
        project_name,
        git_repo_url,
        ..Default::default()
    })?;
    emit_ok(
        json_output,
        &json!({"id": outcome.id, "created": outcome.created}),
        &format!(
            "{} {}",
            if outcome.created {
                "stored"
            } else {
                "already present"
            },
            outcome.id
        ),
    )
}

fn search(
    store: &Store,
    config: &Config,
    directory: &Path,
    args: SearchArgs,
    json_output: bool,
) -> Result<()> {
    let scope = scope_name(config, args.scope);
    let container_tag =
        resolve_container(config, directory, &scope)?;
    let query = args.query.trim().to_string();
    if query.is_empty() {
        return crate::error::bail_validation(
            "search query must not be empty",
        );
    }
    let limit =
        crate::input::validate_limit(args.limit, "limit", 1_000)?;
    let vector = store
        .embedder
        .embed(&query, EmbedTask::Query)?;
    let threshold = args.threshold.unwrap_or_else(|| {
        if config.embedding_builtin() {
            config.similarity_threshold.min(0.30)
        } else {
            config.similarity_threshold
        }
    });
    let threshold =
        crate::input::validate_threshold(threshold, "threshold")?;
    let results = store.search(&SearchQuery {
        query_vector: vector,
        query_text: query.clone(),
        scope,
        container_tag,
        limit,
        threshold,
        exclude_session: args.exclude_session,
        max_age_days: args.max_age_days,
    })?;
    if json_output {
        return print_json(
            &json!({"query": query, "results": results}),
        );
    }
    if results.is_empty() {
        println!("no matches");
        return Ok(());
    }
    for result in results {
        println!(
            "{:.3}  {}  {}",
            result.similarity,
            result.id,
            one_line(&result.memory, 180)
        );
        if !result.tags.is_empty() {
            println!("        tags: {}", result.tags.join(", "));
        }
    }
    Ok(())
}

fn list(
    store: &Store,
    config: &Config,
    directory: &Path,
    args: ListArgs,
    json_output: bool,
) -> Result<()> {
    let scope = scope_name(config, args.scope);
    let container_tag =
        resolve_container(config, directory, &scope)?;
    let limit =
        crate::input::validate_limit(args.limit, "limit", 10_000)?;
    let rows = store.list_memories(
        &scope,
        &container_tag,
        limit,
        &ListFilters {
            memory_type: args.memory_type,
            tags: args.tag,
            include_deleted: args.include_deleted,
            offset: args.offset,
        },
    )?;
    if json_output {
        return print_json(&rows);
    }
    if rows.is_empty() {
        println!("no memories");
        return Ok(());
    }
    for row in rows {
        let flags = format!(
            "{}{}",
            if row.is_pinned { "★ " } else { "  " },
            if row.deleted_at.is_some() {
                "trash "
            } else {
                ""
            }
        );
        println!(
            "{} {}  {}  {}",
            flags,
            row.id,
            &row.created_at[..row.created_at.len().min(10)],
            one_line(&row.summary, 160)
        );
        if !row.tags.is_empty() {
            println!("           tags: {}", row.tags.join(", "));
        }
    }
    Ok(())
}

fn get(
    store: &Store,
    args: GetArgs,
    json_output: bool,
) -> Result<()> {
    let Some(found) = store.find_by_id(&args.id)? else {
        return crate::error::bail_not_found(format!(
            "memory not found: {}",
            args.id
        ));
    };
    if json_output {
        return print_json(&memory_value(&found.row));
    }
    let row = found.row;
    println!("id: {}", row.id);
    println!(
        "created: {}  updated: {}",
        format_ms(row.created_at),
        format_ms(row.updated_at)
    );
    println!("container: {}", row.container_tag);
    if let Some(kind) = &row.memory_type {
        println!("type: {kind}");
    }
    if let Some(tags) = &row.tags {
        println!("tags: {tags}");
    }
    println!("pinned: {}", row.is_pinned);
    if let Some(deleted) = row.deleted_at {
        println!("deleted: {}", format_ms(deleted));
    }
    println!("\n{}", row.content);
    Ok(())
}

fn update(
    store: &Store,
    args: UpdateArgs,
    json_output: bool,
) -> Result<()> {
    let content =
        match (args.content.as_deref(), args.file.as_deref()) {
            (_, Some(path)) => {
                let path = crate::paths::require_file(path, "file")?;
                Some(std::fs::read_to_string(&path).with_context(
                    || format!("read {}", path.display()),
                )?)
            }
            (Some("-"), None) => Some(read_stdin()?),
            (Some(text), None) => Some(text.to_string()),
            (None, None) => None,
        };
    let tags = if args.clear_tags {
        Some(Vec::new())
    } else if args.tags.is_empty() {
        None
    } else {
        Some(args.tags)
    };
    let pinned = if args.pin {
        Some(true)
    } else if args.unpin {
        Some(false)
    } else {
        None
    };
    let metadata = if args.metadata.is_some() {
        Some(parse_metadata(args.metadata.as_deref())?)
    } else {
        None
    };
    let updated = store.update_memory(
        &args.id,
        content,
        tags,
        args.memory_type,
        metadata,
        pinned,
    )?;
    let Some(updated) = updated else {
        return crate::error::bail_not_found(format!(
            "memory not found: {}",
            args.id
        ));
    };
    emit_ok(
        json_output,
        &memory_value(&updated),
        &format!("updated {}", updated.id),
    )
}

fn delete(
    store: &Store,
    args: DeleteArgs,
    json_output: bool,
) -> Result<()> {
    let removed = if args.hard {
        store.hard_delete(&args.id)?
    } else {
        store.soft_delete(&args.id, args.reason.as_deref())?
    };
    if !removed {
        return crate::error::bail_not_found(format!(
            "memory not found: {}",
            args.id
        ));
    }
    emit_ok(
        json_output,
        &json!({"id": args.id, "hard": args.hard}),
        &format!(
            "{} {}",
            if args.hard {
                "deleted"
            } else {
                "moved to trash"
            },
            args.id
        ),
    )
}

fn restore(
    store: &Store,
    args: RestoreArgs,
    json_output: bool,
) -> Result<()> {
    if !store.restore(&args.id)? {
        return crate::error::bail_not_found(format!(
            "memory not found: {}",
            args.id
        ));
    }
    emit_ok(
        json_output,
        &json!({"id": args.id, "restored": true}),
        &format!("restored {}", args.id),
    )
}

fn trash(
    store: &Store,
    config: &Config,
    directory: &Path,
    args: TrashArgs,
    json_output: bool,
) -> Result<()> {
    let scope = scope_name(config, args.scope);
    let container_tag =
        resolve_container(config, directory, &scope)?;
    let limit =
        crate::input::validate_limit(args.limit, "limit", 10_000)?;
    let mut rows: Vec<MemoryRecord> = store
        .load_all(&scope, &container_tag, true)?
        .into_iter()
        .filter(|found| found.row.deleted_at.is_some())
        .map(|found| found.row)
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.deleted_at));
    rows.truncate(limit);
    if json_output {
        let values: Vec<Value> =
            rows.iter().map(memory_value).collect();
        return print_json(&values);
    }
    if rows.is_empty() {
        println!("trash is empty");
        return Ok(());
    }
    for row in rows {
        println!(
            "{}  deleted {}  {}",
            row.id,
            row.deleted_at
                .map(format_ms)
                .unwrap_or_default(),
            one_line(&row.content, 140)
        );
    }
    Ok(())
}

fn purge(
    store: &Store,
    config: &Config,
    args: PurgeArgs,
    json_output: bool,
) -> Result<()> {
    let days = args
        .older_than_days
        .unwrap_or(config.auto_cleanup_retention_days);
    let days = crate::input::validate_days(days, "older-than-days")?;
    let cutoff = crate::store::now_ms() - days as i64 * 86_400_000;
    let candidates = store.count_trash_older_than(cutoff)?;
    let purged = if args.force {
        store.purge_trash(cutoff)? as i64
    } else {
        0
    };
    emit_ok(
        json_output,
        &json!({
            "olderThanDays": days,
            "cutoff": cutoff,
            "candidates": candidates,
            "purged": purged,
            "applied": args.force,
        }),
        &format!(
            "{}{} trash entr{} older than {days} day(s)",
            if args.force {
                "purged "
            } else {
                "would purge "
            },
            if args.force { purged } else { candidates },
            if (if args.force { purged } else { candidates }) == 1 {
                "y"
            } else {
                "ies"
            }
        ),
    )
}

fn set_pin(
    store: &Store,
    args: IdArgs,
    pinned: bool,
    json_output: bool,
) -> Result<()> {
    if !store.set_pinned(&args.id, pinned)? {
        return crate::error::bail_not_found(format!(
            "memory not found: {}",
            args.id
        ));
    }
    emit_ok(
        json_output,
        &json!({"id": args.id, "isPinned": pinned}),
        &format!(
            "{} {}",
            if pinned { "pinned" } else { "unpinned" },
            args.id
        ),
    )
}

fn profile(
    store: &Store,
    config: &Config,
    directory: &Path,
    args: ProfileArgs,
    json_output: bool,
) -> Result<()> {
    let user = get_user_tag_info(directory, config);
    match args.command {
        ProfileCommand::Show { context } => {
            if context {
                let context_text =
                    store.profile_context(&user.tag)?;
                match context_text {
                    Some(text) => {
                        if json_output {
                            print_json(&json!({"context": text}))
                        } else {
                            println!("{text}");
                            Ok(())
                        }
                    }
                    None => emit_ok(
                        json_output,
                        &Value::Null,
                        "no profile yet",
                    ),
                }
            } else {
                match store.profile_get(&user.tag)? {
                    Some(profile) => {
                        if json_output {
                            print_json(&profile)
                        } else {
                            println!(
                                "user: {}",
                                profile.display_name
                            );
                            println!(
                                "version: {}  prompts analyzed: {}  updated: {}",
                                profile.version,
                                profile.total_prompts_analyzed,
                                format_ms(profile.last_analyzed_at)
                            );
                            println!(
                                "{}",
                                serde_json::to_string_pretty(
                                    &profile.data
                                )
                                .unwrap_or_default()
                            );
                            Ok(())
                        }
                    }
                    None => emit_ok(
                        json_output,
                        &Value::Null,
                        "no profile yet",
                    ),
                }
            }
        }
        ProfileCommand::Learn {
            dry_run,
            prompts,
            memories,
        } => {
            let prompt_limit = crate::input::validate_limit(
                prompts, "prompts", 1_000,
            )?;
            let memory_limit = crate::input::validate_limit(
                memories, "memories", 1_000,
            )?;
            let llm = Llm::from_config(config)?.ok_or_else(|| {
                crate::error::app(
                    crate::error::ErrorKind::Config,
                    "profile learning needs memoryApiUrl and memoryModel",
                )
            })?;
            let report = capture::learn_profile(
                store,
                &llm,
                &ProfileLearnOptions {
                    directory: directory.display().to_string(),
                    dry_run,
                    prompt_limit,
                    memory_limit,
                },
            )?;
            if json_output {
                return print_json(&report);
            }
            println!(
                "{} profile v{} from {} prompt(s) and {} memory(ies)",
                if report.saved { "saved" } else { "dry-run" },
                report.version.unwrap_or(0),
                report.prompts_used,
                report.memories_used
            );
            println!(
                "{}",
                serde_json::to_string_pretty(&report.profile)
                    .unwrap_or_default()
            );
            Ok(())
        }
        ProfileCommand::History { limit } => {
            let limit =
                crate::input::validate_limit(limit, "limit", 1_000)?;
            let history = store.profile_history(&user.tag, limit)?;
            if json_output {
                return print_json(&history);
            }
            if history.is_empty() {
                println!("no profile history");
                return Ok(());
            }
            for entry in history {
                println!(
                    "v{}  {}  {}  {}",
                    entry.version,
                    format_ms(entry.created_at),
                    entry.change_type,
                    entry.change_summary
                );
            }
            Ok(())
        }
    }
}

fn capture_cmd(
    store: &Store,
    config: &Config,
    directory: &Path,
    args: CaptureArgs,
    json_output: bool,
) -> Result<()> {
    let llm = Llm::from_config(config)?.ok_or_else(|| {
        crate::error::app(
            crate::error::ErrorKind::Config,
            "capture needs memoryApiUrl and memoryModel",
        )
    })?;
    let input_path = match args.transcript.as_deref() {
        Some(path) => Some(
            crate::paths::require_file(path, "transcript")?
                .display()
                .to_string(),
        ),
        None => None,
    };
    let options = CaptureOptions {
        input_path,
        prompt_override: args.prompt,
        session_id: args.session.unwrap_or_else(|| {
            format!("cli-{}", crate::store::now_ms())
        }),
        directory: directory.display().to_string(),
        dry_run: args.dry_run,
        language: args
            .language
            .unwrap_or_else(|| config.auto_capture_language.clone()),
    };
    let report = capture::capture(store, &llm, &options)?;
    if json_output {
        print_json(&report)
    } else {
        print!("{}", capture::render_capture_report(&report, false));
        Ok(())
    }
}

fn dream_cmd(
    store: &Store,
    config: &Config,
    args: DreamArgs,
    json_output: bool,
) -> Result<()> {
    let threshold = args
        .threshold
        .unwrap_or(config.dreaming.related_threshold);
    let threshold =
        crate::input::validate_threshold(threshold, "threshold")?;
    let max_groups = crate::input::validate_limit(
        args.max_groups,
        "max-groups",
        100,
    )?;
    let report = dream::run(
        store,
        threshold,
        max_groups,
        args.cross_project,
        args.apply,
    )?;
    if json_output {
        return print_json(&report);
    }
    println!(
        "{} group(s) at similarity >= {:.2}; {} connection memory(ies) {}",
        report.groups,
        threshold,
        report.created,
        if report.applied {
            "created"
        } else {
            "would be created (pass --apply)"
        }
    );
    for group in &report.details {
        println!("\n[{}]", group.container_tag);
        for memory in &group.memories {
            println!(
                "  {:.2}  {}  {}",
                memory.similarity, memory.id, memory.preview
            );
        }
        println!("  proposal: {}", one_line(&group.proposal, 400));
    }
    Ok(())
}

fn dedup_cmd(
    store: &Store,
    config: &Config,
    args: DedupArgs,
    json_output: bool,
) -> Result<()> {
    let threshold = args
        .threshold
        .unwrap_or(config.deduplication_similarity_threshold);
    let threshold =
        crate::input::validate_threshold(threshold, "threshold")?;
    let report = dedup::run(
        store,
        threshold,
        args.cross_project,
        args.apply,
    )?;
    if json_output {
        return print_json(&report);
    }
    println!(
        "{} duplicate group(s), {} duplicate memories at similarity >= {:.2}",
        report.duplicate_groups,
        report.duplicate_memories,
        threshold
    );
    if report.applied {
        println!("soft-deleted {}", report.deleted);
    } else if report.duplicate_memories > 0 {
        println!(
            "dry-run; pass --apply to move duplicates to trash"
        );
    }
    for group in &report.groups {
        println!(
            "\nkeeper {}  {}",
            group.keeper.id, group.keeper.preview
        );
        for duplicate in &group.duplicates {
            println!(
                "  dup {:.3}  {}  {}",
                duplicate.similarity,
                duplicate.id,
                duplicate.preview
            );
        }
    }
    Ok(())
}

fn cleanup_cmd(
    store: &Store,
    config: &Config,
    args: CleanupArgs,
    json_output: bool,
) -> Result<()> {
    let retention = args
        .retention_days
        .unwrap_or(config.auto_cleanup_retention_days);
    let purge_days = args
        .purge_trash_days
        .unwrap_or(config.dreaming.trash_retention_days);
    let retention =
        crate::input::validate_days(retention, "retention-days")?;
    let purge_days =
        crate::input::validate_days(purge_days, "purge-trash-days")?;
    let report = crate::cleanup::run(
        store, retention, purge_days, args.apply,
    )?;
    if json_output {
        return print_json(&report);
    }
    println!(
        "retention: {retention} day(s), trash retention: {purge_days} day(s)"
    );
    println!(
        "expired active memories: {}; old trash entries: {}",
        report.expired_memories, report.expired_trash
    );
    if report.applied {
        println!(
            "deleted {} active memory(ies), purged {} trash entr(ies)",
            report.deleted_memories, report.purged_trash
        );
    } else {
        println!("dry-run; pass --apply to execute");
    }
    Ok(())
}

fn stats(
    store: &Store,
    json_output: bool,
) -> Result<()> {
    let stats = store.stats()?;
    if json_output {
        return print_json(&stats);
    }
    println!(
        "memories: {} (active {}, trash {}, pinned {})",
        stats.total, stats.active, stats.trash, stats.pinned
    );
    println!(
        "projects: {}  users: {}  shards: {}",
        stats.projects,
        stats.users,
        stats.shards.len()
    );
    Ok(())
}

fn shards(
    store: &Store,
    json_output: bool,
) -> Result<()> {
    let stats = store.stats()?;
    if json_output {
        return print_json(&stats.shards);
    }
    if stats.shards.is_empty() {
        println!("no shards");
        return Ok(());
    }
    for shard in &stats.shards {
        println!(
            "{}/{} shard {}  rows {} (active {}, trash {}, pinned {})",
            shard.scope,
            shard.scope_hash,
            shard.shard_index,
            shard.total,
            shard.active,
            shard.trash,
            shard.pinned
        );
        println!("  {}", shard.path);
    }
    Ok(())
}

fn migrate(
    store: &Store,
    args: MigrateArgs,
    json_output: bool,
) -> Result<()> {
    let report = maintenance::migrate(store, args.reembed)?;
    if json_output {
        return print_json(&report);
    }
    println!(
        "scanned {} shard(s); rewrote {} vector(s); backfilled {} session id(s){}",
        report.shards_scanned,
        report.vectors_rewritten,
        report.sessions_backfilled,
        if report.reembedded {
            ""
        } else {
            " (metadata only)"
        }
    );
    for error in &report.errors {
        eprintln!("warning: {error}");
    }
    Ok(())
}

fn reindex(
    store: &Store,
    config: &Config,
    directory: &Path,
    json_output: bool,
) -> Result<()> {
    if !config.is_markdown_backend() {
        return crate::error::bail_config(
            "reindex requires memoryBackend = \"markdown\" (or use `migrate --reembed`)",
        );
    }
    let project = get_project_tag_info(directory, config);
    let report = markdown::reindex(store, &project)?;
    if json_output {
        return print_json(&report);
    }
    println!(
        "scanned {} file(s): indexed {}, updated {}, removed {}, skipped {}",
        report.scanned,
        report.indexed,
        report.updated,
        report.removed,
        report.skipped
    );
    for error in &report.errors {
        eprintln!("warning: {error}");
    }
    Ok(())
}

fn watch(
    store: &Store,
    config: &Config,
    directory: &Path,
) -> Result<()> {
    if !config.is_markdown_backend() {
        return crate::error::bail_config(
            "watch requires memoryBackend = \"markdown\"",
        );
    }
    let project = get_project_tag_info(directory, config);
    markdown::watch(store, &project)
}

fn export(
    store: &Store,
    config: &Config,
    directory: &Path,
    args: ExportArgs,
) -> Result<()> {
    let scope = scope_name(config, args.scope);
    let container_tag =
        resolve_container(config, directory, &scope)?;
    let document = portability::export(
        store,
        &scope,
        &container_tag,
        args.include_deleted,
    )?;
    let output = match args.output.as_deref() {
        Some(path) => {
            let resolved = crate::paths::resolve_cli(path)?;
            crate::paths::ensure_parent(&resolved)?;
            Some(resolved)
        }
        None => None,
    };
    portability::write_document(output.as_deref(), &document)
}

fn import(
    store: &Store,
    args: ImportArgs,
    json_output: bool,
) -> Result<()> {
    let raw = match args.input.as_deref() {
        Some(path) => {
            let path = crate::paths::require_file(path, "input")?;
            std::fs::read_to_string(&path).with_context(|| {
                format!("read {}", path.display())
            })?
        }
        None => read_stdin()?,
    };
    let report = portability::import_json(
        store,
        &raw,
        args.overwrite,
        args.dry_run,
    )?;
    if json_output {
        return print_json(&report);
    }
    println!(
        "read {}: imported {}, updated {}, skipped {}",
        report.read, report.imported, report.updated, report.skipped
    );
    for error in &report.errors {
        eprintln!("warning: {error}");
    }
    Ok(())
}

fn run_config(
    args: &ConfigArgs,
    loaded: &crate::config::LoadedConfig,
    json_output: bool,
) -> Result<()> {
    match args.command {
        ConfigCommand::Show => {
            if json_output {
                let mut config =
                    serde_json::to_value(&loaded.config)?;
                redact_secrets(&mut config);
                print_json(&json!({
                    "source": loaded.source.as_ref().map(|path| path.display().to_string()),
                    "configDir": loaded.config_dir.display().to_string(),
                    "config": config,
                }))
            } else {
                print!("{}", config_summary(loaded));
                Ok(())
            }
        }
        ConfigCommand::Init => {
            let template = loaded
                .config_dir
                .join(&loaded.config.paths.config_name);
            let active = loaded
                .source
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| template.display().to_string());
            emit_ok(
                json_output,
                &json!({"config": active, "created": loaded.source.is_none()}),
                &format!("config ready: {active}"),
            )
        }
        ConfigCommand::Path => emit_ok(
            json_output,
            &json!({
                "configDir": loaded.config_dir.display().to_string(),
                "source": loaded.source.as_ref().map(|path| path.display().to_string()),
            }),
            &format!(
                "config dir: {}\nactive: {}",
                loaded.config_dir.display(),
                loaded
                    .source
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| {
                        "(defaults; template created)".into()
                    })
            ),
        ),
    }
}

fn scope_name(
    config: &Config,
    requested: Option<ScopeArg>,
) -> String {
    requested
        .map(|scope| scope.as_str().to_string())
        .unwrap_or_else(|| config.default_scope().to_string())
}

fn resolve_container(
    config: &Config,
    directory: &Path,
    scope: &str,
) -> Result<String> {
    Ok(match scope {
        "all-projects" => String::new(),
        "user" => get_user_tag_info(directory, config).tag,
        _ => get_project_tag_info(directory, config).tag,
    })
}

fn emit_ok(
    json_output: bool,
    value: &Value,
    text: &str,
) -> Result<()> {
    if json_output {
        print_json(value)
    } else {
        println!("{text}");
        Ok(())
    }
}

fn print_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
