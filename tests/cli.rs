//! End-to-end CLI tests.
//!
//! Every test gets its own sandbox and passes all `OPENCODE_MEM_*` overrides to
//! the child process, so tests never touch the real user store or mutate the
//! test runner's environment.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

const MANAGED_ENV: &[&str] = &[
    "OPENCODE_MEM_CONFIG",
    "OPENCODE_MEM_CONFIG_DIR",
    "OPENCODE_MEM_CONFIG_NAME",
    "OPENCODE_MEM_CONFIG_FALLBACK_NAME",
    "OPENCODE_MEM_DATA_DIR",
    "OPENCODE_MEM_STORAGE_DIR",
    "OPENCODE_MEM_CACHE_DIR",
    "OPENCODE_MEM_MARKDOWN_DIR",
    "OPENCODE_MEM_USERS_DIR",
    "OPENCODE_MEM_PROJECTS_DIR",
    "OPENCODE_MEM_METADATA_DB",
    "OPENCODE_MEM_PROFILES_DB",
    "OPENCODE_MEM_PROMPTS_DB",
    "OPENCODE_MEM_PROJECT_MARKER",
    "OPENCODE_MEM_MARKDOWN_EXT",
    "OPENCODE_MEM_EXPORT_KIND",
    "OPENCODE_MEM_DIRECTORY",
    "OPENCODE_MEM_LOG_FILE",
    "OPENCODE_MEM_OPENCODE_CONFIG",
    "OPENCODE_MEM_PLUGIN_SPEC",
    "OPENCODE_MEM_EMBEDDING_MODEL",
];

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "opencode-mem-cli-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&root).expect("create sandbox");
        Self { root }
    }

    fn storage(&self) -> PathBuf {
        self.root.join("storage")
    }

    fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn command(&self) -> Command {
        std::fs::create_dir_all(self.project()).ok();
        let mut command =
            Command::new(env!("CARGO_BIN_EXE_opencode-mem"));
        for name in MANAGED_ENV {
            command.env_remove(name);
        }
        command
            .env("OPENCODE_MEM_CONFIG_DIR", self.config_dir())
            .env("OPENCODE_MEM_DATA_DIR", self.root.join("data"))
            .env("OPENCODE_MEM_STORAGE_DIR", self.storage())
            .env("OPENCODE_MEM_CACHE_DIR", self.root.join("cache"))
            .env("OPENCODE_MEM_DIRECTORY", self.project())
            // Keep the suite offline and fast. Local model coverage lives in
            // unit tests and the manual `warmup` smoke test.
            .env("OPENCODE_MEM_EMBEDDING_MODEL", "builtin/hash")
            .env("USER", "tester")
            .env("USERNAME", "tester")
            .current_dir(&self.root);
        command
    }

    fn run(
        &self,
        args: &[&str],
    ) -> Output {
        self.command()
            .args(args)
            .output()
            .expect("spawn opencode-mem")
    }

    fn run_with_env(
        &self,
        env: &[(&str, &Path)],
        args: &[&str],
    ) -> Output {
        let mut command = self.command();
        for (name, value) in env {
            command.env(name, value);
        }
        command
            .args(args)
            .output()
            .expect("spawn opencode-mem")
    }

    fn add(
        &self,
        content: &str,
    ) -> String {
        let output = self.run(&["--json", "add", content]);
        assert_success(&output);
        json(&output)["id"]
            .as_str()
            .expect("id in add response")
            .to_string()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "expected success, got {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        text(&output.stdout),
        text(&output.stderr)
    );
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON ({error})\nstdout: {}\nstderr: {}",
            text(&output.stdout),
            text(&output.stderr)
        )
    })
}

#[test]
fn help_shows_runtime_environment_values() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["--help"]);
    assert_success(&output);
    let stdout = text(&output.stdout);
    assert!(stdout.contains("RUNTIME VALUES"));
    assert!(stdout.contains("OPENCODE_MEM_STORAGE_DIR"));
    assert!(stdout.contains("default=metadata.db"));
    assert!(stdout.contains("effective="));
    assert!(stdout.contains("EXIT CODES"));
    assert!(
        stdout.contains(&sandbox.storage().display().to_string())
    );
}

#[test]
fn help_reflects_environment_overrides() {
    let sandbox = Sandbox::new();
    let output = sandbox.run_with_env(
        &[(
            "OPENCODE_MEM_METADATA_DB",
            Path::new("alt-metadata.db"),
        )],
        &["--help"],
    );
    assert_success(&output);
    let stdout = text(&output.stdout);
    assert!(stdout.contains("OPENCODE_MEM_METADATA_DB"));
    assert!(stdout.contains("default=metadata.db"));
    assert!(stdout.contains("effective=alt-metadata.db"));
}

#[test]
fn help_lists_argument_defaults_and_effective_values() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["--json", "search", "--help"]);
    assert_success(&output);
    let stdout = text(&output.stdout);
    assert!(stdout.contains("Arguments (default and effective)"));
    assert!(stdout.contains("--limit"));
    assert!(stdout.contains("default=10"));
    assert!(stdout.contains("effective=10"));
    assert!(stdout.contains("--json"));
    assert!(stdout.contains("effective=true"));
}

#[test]
fn version_prints_the_package_version() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["--version"]);
    assert_success(&output);
    assert!(
        text(&output.stdout).contains(env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn config_path_uses_the_environment_override() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["--json", "config", "path"]);
    assert_success(&output);
    assert_eq!(
        json(&output)["configDir"],
        sandbox
            .config_dir()
            .display()
            .to_string()
    );
}

#[test]
fn add_list_and_get_roundtrip() {
    let sandbox = Sandbox::new();
    let id = sandbox.add("remember the milk");

    let list = sandbox.run(&["--json", "list"]);
    assert_success(&list);
    let rows = json(&list);
    assert!(
        rows.as_array()
            .expect("list array")
            .iter()
            .any(|row| row["id"] == id)
    );

    let get = sandbox.run(&["--json", "get", &id]);
    assert_success(&get);
    assert_eq!(json(&get)["content"], "remember the milk");
}

#[test]
fn search_finds_the_added_memory() {
    let sandbox = Sandbox::new();
    sandbox.add("the quick brown fox jumps");
    let output = sandbox.run(&[
        "--json",
        "search",
        "quick brown fox",
        "--threshold",
        "0.0",
    ]);
    assert_success(&output);
    let results = json(&output);
    assert!(
        !results["results"]
            .as_array()
            .expect("results array")
            .is_empty()
    );
}

#[test]
fn update_delete_and_restore_flow() {
    let sandbox = Sandbox::new();
    let id = sandbox.add("original text");

    let updated = sandbox.run(&[
        "--json",
        "update",
        &id,
        "--content",
        "revised text",
    ]);
    assert_success(&updated);
    assert_eq!(json(&updated)["content"], "revised text");

    let deleted = sandbox.run(&["--json", "delete", &id]);
    assert_success(&deleted);

    let trash = sandbox.run(&["--json", "trash"]);
    assert_success(&trash);
    assert!(
        json(&trash)
            .as_array()
            .expect("trash array")
            .iter()
            .any(|row| row["id"] == id)
    );

    let restored = sandbox.run(&["--json", "restore", &id]);
    assert_success(&restored);
    let get = sandbox.run(&["--json", "get", &id]);
    assert_success(&get);
    assert_eq!(json(&get)["content"], "revised text");
}

#[test]
fn hard_delete_removes_the_memory() {
    let sandbox = Sandbox::new();
    let id = sandbox.add("temporary");
    let deleted = sandbox.run(&["--json", "delete", &id, "--hard"]);
    assert_success(&deleted);
    let get = sandbox.run(&["--json", "get", &id]);
    assert_eq!(get.status.code(), Some(5));
}

#[test]
fn metadata_and_tags_are_stored() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&[
        "--json",
        "add",
        "tagged memory",
        "--tags",
        "alpha,beta",
        "--metadata",
        r#"{"source":"test"}"#,
    ]);
    assert_success(&output);
    let id = json(&output)["id"]
        .as_str()
        .unwrap()
        .to_string();
    let get = sandbox.run(&["--json", "get", &id]);
    assert_success(&get);
    let value = json(&get);
    assert_eq!(value["tags"], serde_json::json!(["alpha", "beta"]));
    assert_eq!(value["metadata"]["source"], "test");
}

#[test]
fn stats_and_shards_report_the_store() {
    let sandbox = Sandbox::new();
    sandbox.add("one memory");
    let stats = sandbox.run(&["--json", "stats"]);
    assert_success(&stats);
    assert!(json(&stats)["total"].as_i64().unwrap() >= 1);

    let shards = sandbox.run(&["--json", "shards"]);
    assert_success(&shards);
    assert!(
        !json(&shards)
            .as_array()
            .expect("shard array")
            .is_empty()
    );
}

#[test]
fn export_and_import_roundtrip() {
    let sandbox = Sandbox::new();
    let id = sandbox.add("portable memory");
    let export_path = sandbox.root.join("export.json");
    let output = sandbox.run(&[
        "export",
        "--output",
        export_path
            .to_str()
            .expect("utf-8 path"),
    ]);
    assert_success(&output);

    let document: Value = serde_json::from_str(
        &std::fs::read_to_string(&export_path).unwrap(),
    )
    .unwrap();
    assert_eq!(document["kind"], "opencode-mem-export");
    assert_eq!(document["memories"][0]["id"], id);

    let other = Sandbox::new();
    let imported = other.run(&[
        "--json",
        "import",
        "--input",
        export_path
            .to_str()
            .expect("utf-8 path"),
    ]);
    assert_success(&imported);
    assert_eq!(json(&imported)["imported"], 1);

    let get = other.run(&["--json", "get", &id]);
    assert_success(&get);
    assert_eq!(json(&get)["content"], "portable memory");
}

#[test]
fn validation_errors_exit_with_code_seven() {
    let sandbox = Sandbox::new();

    let threshold =
        sandbox.run(&["search", "anything", "--threshold", "2.0"]);
    assert_eq!(threshold.status.code(), Some(7));

    let metadata =
        sandbox.run(&["add", "content", "--metadata", "[]"]);
    assert_eq!(metadata.status.code(), Some(7));

    let empty_query = sandbox.run(&["search", ""]);
    assert_eq!(empty_query.status.code(), Some(7));
}

#[test]
fn missing_memory_exits_with_code_five() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["get", "mem_does_not_exist"]);
    assert_eq!(output.status.code(), Some(5));
}

#[test]
fn fully_private_content_exits_with_code_eight() {
    let sandbox = Sandbox::new();
    let output =
        sandbox.run(&["add", "<private>totally secret</private>"]);
    assert_eq!(output.status.code(), Some(8));
}

#[test]
fn unknown_commands_are_usage_errors() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["definitely-not-a-command"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn config_show_redacts_api_keys() {
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(sandbox.config_dir()).unwrap();
    std::fs::write(
        sandbox
            .config_dir()
            .join("opencode-mem.jsonc"),
        r#"{
            "memoryApiUrl": "https://example.invalid/v1",
            "memoryApiKey": "sk-abcdef123456",
            "memoryModel": "gpt-4o-mini"
        }"#,
    )
    .unwrap();

    let output = sandbox.run(&["--json", "config", "show"]);
    assert_success(&output);
    let value = json(&output);
    assert_eq!(value["config"]["memoryApiKey"], "[REDACTED]");
    assert!(!text(&output.stdout).contains("sk-abcdef123456"));
}

#[test]
fn init_honors_a_custom_metadata_database_name() {
    let sandbox = Sandbox::new();
    let output = sandbox.run_with_env(
        &[("OPENCODE_MEM_METADATA_DB", Path::new("alt-meta.db"))],
        &["init"],
    );
    assert_success(&output);
    assert!(
        sandbox
            .storage()
            .join("alt-meta.db")
            .is_file()
    );
    assert!(
        !sandbox
            .storage()
            .join("metadata.db")
            .exists()
    );
}

#[test]
fn purge_reports_before_it_deletes() {
    let sandbox = Sandbox::new();
    let id = sandbox.add("soon trash");
    let deleted = sandbox.run(&["--json", "delete", &id]);
    assert_success(&deleted);
    std::thread::sleep(std::time::Duration::from_millis(10));

    let dry_run =
        sandbox.run(&["--json", "purge", "--older-than-days", "0"]);
    assert_success(&dry_run);
    let report = json(&dry_run);
    assert!(report["candidates"].as_i64().unwrap() >= 1);
    assert_eq!(report["purged"], 0);

    let forced = sandbox.run(&[
        "--json",
        "purge",
        "--older-than-days",
        "0",
        "--force",
    ]);
    assert_success(&forced);
    assert!(
        json(&forced)["purged"]
            .as_i64()
            .unwrap()
            >= 1
    );
}

#[test]
fn install_inserts_plugin_and_preserves_comments() {
    let sandbox = Sandbox::new();
    let config = sandbox.root.join("opencode.jsonc");
    std::fs::write(
        &config,
        "{\n  // keep this comment\n  \"theme\": \"dark\"\n}\n",
    )
    .unwrap();

    let output = sandbox.run(&[
        "--json",
        "install",
        config.to_str().unwrap(),
    ]);
    assert_success(&output);
    let value = json(&output);
    assert_eq!(value["changed"], true);
    assert_eq!(value["created"], false);

    let text = std::fs::read_to_string(&config).unwrap();
    assert!(text.contains("// keep this comment"));
    assert!(text.contains("\"plugins\""));
    assert!(text.contains("opencode-mem"));
}

#[test]
fn install_accepts_a_directory_and_is_idempotent() {
    let sandbox = Sandbox::new();
    let dir = sandbox.root.join("opencode");
    std::fs::create_dir_all(&dir).unwrap();

    let first =
        sandbox.run(&["--json", "install", dir.to_str().unwrap()]);
    assert_success(&first);
    assert_eq!(json(&first)["changed"], true);
    let created = dir.join("opencode.jsonc");
    assert!(created.is_file());

    let second =
        sandbox.run(&["--json", "install", dir.to_str().unwrap()]);
    assert_success(&second);
    assert_eq!(json(&second)["changed"], false);
}

#[test]
fn uninstall_removes_only_our_entry() {
    let sandbox = Sandbox::new();
    let config = sandbox.root.join("opencode.json");
    std::fs::write(
        &config,
        "{\n  \"plugins\": [\"other-plugin\", \"opencode-mem\"],\n  \"theme\": \"dark\"\n}\n",
    )
    .unwrap();

    let output = sandbox.run(&[
        "--json",
        "uninstall",
        config.to_str().unwrap(),
    ]);
    assert_success(&output);
    assert_eq!(json(&output)["changed"], true);

    let parsed: Value = serde_json::from_str(
        &std::fs::read_to_string(&config).unwrap(),
    )
    .unwrap();
    assert_eq!(
        parsed["plugins"],
        serde_json::json!(["other-plugin"])
    );
    assert_eq!(parsed["theme"], "dark");

    let again = sandbox.run(&[
        "--json",
        "uninstall",
        config.to_str().unwrap(),
    ]);
    assert_success(&again);
    assert_eq!(json(&again)["changed"], false);
}

#[test]
fn install_supports_relative_target_and_creates_parents() {
    let sandbox = Sandbox::new();
    let output =
        sandbox.run(&["--json", "install", "nested/opencode.json"]);
    assert_success(&output);
    let target = sandbox
        .root
        .join("nested")
        .join("opencode.json");
    assert!(target.is_file());
    assert_eq!(json(&output)["path"], target.display().to_string());
}

#[test]
fn install_honors_the_plugin_spec_environment() {
    let sandbox = Sandbox::new();
    let config = sandbox.root.join("opencode.json");
    let output = sandbox.run_with_env(
        &[("OPENCODE_MEM_PLUGIN_SPEC", Path::new("opencode-mem@4"))],
        &["--json", "install", config.to_str().unwrap()],
    );
    assert_success(&output);
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("opencode-mem@4")
    );
}

#[test]
fn install_dry_run_does_not_write() {
    let sandbox = Sandbox::new();
    let config = sandbox.root.join("opencode.json");
    let output = sandbox.run(&[
        "--json",
        "install",
        "--dry-run",
        config.to_str().unwrap(),
    ]);
    assert_success(&output);
    assert_eq!(json(&output)["changed"], true);
    assert!(!config.exists());
}

#[test]
fn add_reads_a_relative_file() {
    let sandbox = Sandbox::new();
    std::fs::write(
        sandbox.root.join("note.txt"),
        "relative file memory",
    )
    .unwrap();
    let output =
        sandbox.run(&["--json", "add", "--file", "note.txt"]);
    assert_success(&output);
    let id = json(&output)["id"]
        .as_str()
        .unwrap()
        .to_string();
    let get = sandbox.run(&["--json", "get", &id]);
    assert_success(&get);
    assert_eq!(json(&get)["content"], "relative file memory");
}

#[test]
fn export_writes_a_relative_output_and_creates_parents() {
    let sandbox = Sandbox::new();
    sandbox.add("export me");
    let output = sandbox.run(&[
        "export",
        "--output",
        "backups/memories.json",
    ]);
    assert_success(&output);
    let written = sandbox
        .root
        .join("backups")
        .join("memories.json");
    assert!(written.is_file());
    assert!(
        std::fs::read_to_string(&written)
            .unwrap()
            .contains("export me")
    );
}

#[test]
fn missing_relative_input_file_exits_with_code_five() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["import", "--input", "missing.json"]);
    assert_eq!(output.status.code(), Some(5));
}

#[test]
fn install_help_documents_env_defaults() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["install", "--help"]);
    assert_success(&output);
    let stdout = text(&output.stdout);
    assert!(stdout.contains("OPENCODE_MEM_OPENCODE_CONFIG"));
    assert!(stdout.contains("OPENCODE_MEM_PLUGIN_SPEC"));
    assert!(stdout.contains("effective=opencode-mem"));
}
