//! Binary entry point.
//!
//! Argument parsing, `--help` augmentation and error reporting stay on the main
//! thread. Everything that can touch the filesystem, SQLite, the network or an
//! ONNX session runs on a worker thread, so a panic or a long embedding call
//! cannot interrupt clap while it is still finishing output.
//!
//! The reusable implementation lives in the `opencode_mem` library crate; see
//! `src/lib.rs` for the module map and documentation.

#[cfg(all(
    any(target_os = "linux", target_os = "windows"),
    any(
        target_arch = "x86_64",
        target_arch = "x86",
        target_arch = "aarch64"
    )
))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use clap::{CommandFactory, FromArgMatches};
use opencode_mem::{cli, error, help, logging, runtime};

fn main() {
    logging::init();
    let command = help::augment(cli::Cli::command());
    let matches = command.get_matches();
    let cli = match cli::Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    let json_output = cli.json;
    let worker = std::thread::Builder::new()
        .name("opencode-mem-worker".into())
        .spawn(move || runtime::run(cli));

    match worker {
        Ok(handle) => match handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                error::report(&error, json_output);
                std::process::exit(error::exit_code(&error));
            }
            Err(_) => {
                eprintln!("error[generic]: worker thread panicked");
                eprintln!(
                    "hint: {}",
                    error::ErrorKind::Generic.hint()
                );
                std::process::exit(1);
            }
        },
        Err(failure) => {
            eprintln!(
                "error[generic]: failed to start worker thread: {failure}"
            );
            eprintln!("hint: {}", error::ErrorKind::Generic.hint());
            std::process::exit(1);
        }
    }
}
