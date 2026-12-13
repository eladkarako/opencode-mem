//! Runtime augmentation of `--help`.
//!
//! Clap's derive output is static, but the console build resolves environment
//! overrides at startup. This module rewrites `after_help` for every command so
//! `--help` shows the compiled-in default *and* the value the process will use.
//!
//! # Why this exists
//!
//! `#[arg(default_value = ...)]` in clap is a compile-time string. Values such
//! as `storagePath` or `OPENCODE_MEM_DIRECTORY` are resolved from the config
//! file and environment at runtime, so a static `--help` would lie about the
//! effective value. Instead, every command gets an appended table:
//!
//! ```text
//! RUNTIME VALUES (resolved at startup)
//! Environment overrides:
//!   OPENCODE_MEM_DIRECTORY   default=(cwd)   effective=/work/project
//! Arguments (default and effective):
//!   --threshold, -t          default=0.6     effective=0.6
//! ```
//!
//! Global arguments are copied into every subcommand table so `--json`,
//! `--directory` and friends appear once per command rather than only on the
//! root. Positional arguments report their static default: by the time help is
//! built they may not have been parsed yet.
//!
//! The environment table comes from [`crate::paths::env_values`], the same
//! registry used to read the values, so a new variable cannot appear in one
//! place and be forgotten in the other.

use crate::paths::{self, EnvReport};
use clap::{Arg, ArgAction, Command};
use std::collections::HashSet;

/// Augment the whole command tree.
pub fn augment(command: Command) -> Command {
    let globals: Vec<Arg> = command
        .get_arguments()
        .filter(|arg| arg.is_global_set())
        .cloned()
        .collect();
    augment_with_globals(command, &globals)
}

fn augment_with_globals(
    command: Command,
    globals: &[Arg],
) -> Command {
    let text = build_after_help(&command, globals);
    let subcommands: Vec<Command> = command
        .get_subcommands()
        .cloned()
        .collect();
    let mut command = command.after_help(text);
    for subcommand in subcommands {
        let name = subcommand.get_name().to_string();
        let globals = globals.to_vec();
        command = command.mut_subcommand(name, move |sub| {
            augment_with_globals(sub, &globals)
        });
    }
    command
}

/// Build the text shown after the generated help for one command.
///
/// # Examples
///
/// ```no_run
/// use clap::CommandFactory;
/// use opencode_mem::cli::Cli;
/// use opencode_mem::help::build_after_help;
///
/// let command = Cli::command();
/// let text = build_after_help(&command, &[]);
/// assert!(text.contains("EXIT CODES"));
/// ```
pub fn build_after_help(
    command: &Command,
    globals: &[Arg],
) -> String {
    let report = paths::env_values();
    let mut text =
        String::from("RUNTIME VALUES (resolved at startup)\n");
    if let Some(warning) = &report.warning {
        text.push_str(&format!("  warning: {warning}\n"));
    }
    text.push_str("\nEnvironment overrides:\n");
    text.push_str(&env_table(&report));
    text.push_str("\nArguments (default and effective):\n");
    text.push_str(&argument_table(command, globals));
    text.push_str(
        "\nEXIT CODES\n\
         \x20 0  success\n\
         \x20 1  generic/unexpected failure\n\
         \x20 2  usage error\n\
         \x20 3  configuration error\n\
         \x20 4  storage/database error\n\
         \x20 5  not found\n\
         \x20 6  network/LLM/embedding error\n\
         \x20 7  validation error\n\
         \x20 8  privacy error (content fully private)\n",
    );
    text
}

fn env_table(report: &EnvReport) -> String {
    let mut text = String::new();
    for row in &report.values {
        text.push_str(&format!(
            "  {:<34} default={:<30} effective={}\n",
            row.name, row.default, row.effective
        ));
    }
    text
}

fn argument_table(
    command: &Command,
    globals: &[Arg],
) -> String {
    let mut seen = HashSet::new();
    let mut args: Vec<&Arg> = command.get_arguments().collect();
    for global in globals {
        if !args
            .iter()
            .any(|arg| arg.get_id() == global.get_id())
        {
            args.push(global);
        }
    }
    let mut text = String::new();
    for arg in args {
        let id = arg.get_id().as_str();
        if !seen.insert(id.to_string())
            || id == "help"
            || id == "version"
            || arg.is_hide_set()
        {
            continue;
        }
        let label = arg_label(arg);
        let default = arg_default(arg);
        let effective = arg_effective(arg, &default);
        text.push_str(&format!(
            "  {:<34} default={:<24} effective={}\n",
            label, default, effective
        ));
    }
    if text.is_empty() {
        text.push_str("  (no arguments)\n");
    }
    text
}

fn arg_label(arg: &Arg) -> String {
    if let Some(long) = arg.get_long() {
        return match arg.get_short() {
            Some(short) => format!("--{long}, -{short}"),
            None => format!("--{long}"),
        };
    }
    if let Some(short) = arg.get_short() {
        return format!("-{short}");
    }
    if let Some(names) = arg.get_value_names() {
        let names: Vec<String> = names
            .iter()
            .map(|name| name.to_string())
            .collect();
        if !names.is_empty() {
            return names.join(", ");
        }
    }
    arg.get_id().to_string()
}

fn takes_value(arg: &Arg) -> bool {
    matches!(arg.get_action(), ArgAction::Set | ArgAction::Append)
}

fn arg_default(arg: &Arg) -> String {
    let defaults: Vec<String> = arg
        .get_default_values()
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect();
    if !defaults.is_empty() {
        return defaults.join(", ");
    }
    if takes_value(arg) {
        if arg.is_required_set() {
            "(required)".into()
        } else {
            "(none)".into()
        }
    } else if matches!(arg.get_action(), ArgAction::SetFalse) {
        "true".into()
    } else {
        "false".into()
    }
}

fn arg_effective(
    arg: &Arg,
    default: &str,
) -> String {
    if arg.is_positional() {
        return default.to_string();
    }
    let Some(flag) = arg_flag(arg) else {
        return default.to_string();
    };
    if takes_value(arg) {
        cli_value(&flag)
            .or_else(|| env_for_arg(arg.get_id().as_str()))
            .unwrap_or_else(|| default.to_string())
    } else if cli_present(&flag) {
        "true".into()
    } else {
        default.to_string()
    }
}

fn arg_flag(arg: &Arg) -> Option<String> {
    if let Some(long) = arg.get_long() {
        return Some(format!("--{long}"));
    }
    arg.get_short()
        .map(|short| format!("-{short}"))
}

/// Runtime fallback for the two arguments that resolve outside clap.
fn env_for_arg(id: &str) -> Option<String> {
    let lookup = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    match id {
        "config" => lookup(paths::env::CONFIG),
        "directory" => lookup(paths::env::DIRECTORY).or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|path| path.display().to_string())
        }),
        _ => None,
    }
}

/// Extract `--flag=value` or `--flag value` from the raw argv.
fn cli_value(flag: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    let prefix = format!("{flag}=");
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == flag {
            return args.get(index + 1).cloned();
        }
        if let Some(value) = arg.strip_prefix(&prefix) {
            return Some(value.to_string());
        }
        index += 1;
    }
    None
}

fn cli_present(flag: &str) -> bool {
    std::env::args().any(|arg| arg == flag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_command() -> Command {
        Command::new("sample")
            .arg(
                Arg::new("limit")
                    .long("limit")
                    .short('l')
                    .value_name("N")
                    .default_value("10"),
            )
            .arg(
                Arg::new("verbose")
                    .long("verbose")
                    .short('v')
                    .action(ArgAction::SetTrue),
            )
            .arg(Arg::new("id").value_name("ID"))
    }

    #[test]
    fn labels_include_long_and_short_forms() {
        let command = sample_command();
        let limit = command
            .get_arguments()
            .find(|arg| arg.get_id() == "limit")
            .unwrap();
        assert_eq!(arg_label(limit), "--limit, -l");
        let id = command
            .get_arguments()
            .find(|arg| arg.get_id() == "id")
            .unwrap();
        assert_eq!(arg_label(id), "ID");
    }

    #[test]
    fn defaults_are_rendered_for_values_and_flags() {
        let command = sample_command();
        let limit = command
            .get_arguments()
            .find(|arg| arg.get_id() == "limit")
            .unwrap();
        assert_eq!(arg_default(limit), "10");
        let verbose = command
            .get_arguments()
            .find(|arg| arg.get_id() == "verbose")
            .unwrap();
        assert_eq!(arg_default(verbose), "false");
        let id = command
            .get_arguments()
            .find(|arg| arg.get_id() == "id")
            .unwrap();
        assert_eq!(arg_default(id), "(none)");
    }

    #[test]
    fn takes_value_distinguishes_flags() {
        let command = sample_command();
        let limit = command
            .get_arguments()
            .find(|arg| arg.get_id() == "limit")
            .unwrap();
        let verbose = command
            .get_arguments()
            .find(|arg| arg.get_id() == "verbose")
            .unwrap();
        assert!(takes_value(limit));
        assert!(!takes_value(verbose));
    }

    #[test]
    fn after_help_contains_env_rows_and_arguments() {
        let text = build_after_help(&sample_command(), &[]);
        assert!(text.contains("Environment overrides"));
        assert!(text.contains("OPENCODE_MEM_METADATA_DB"));
        assert!(text.contains("default=metadata.db"));
        assert!(text.contains("--limit, -l"));
        assert!(text.contains("default=10"));
        assert!(text.contains("EXIT CODES"));
    }

    #[test]
    fn after_help_uses_global_arguments_for_subcommands() {
        let global = Arg::new("json")
            .long("json")
            .action(ArgAction::SetTrue)
            .global(true);
        let text = build_after_help(&sample_command(), &[global]);
        assert!(text.contains("--json"));
        assert!(text.contains("default=false"));
    }
}
