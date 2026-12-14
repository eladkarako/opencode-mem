//! Local prebuilt ONNX Runtime static libraries.
//!
//! This is the opencode-mem patch. Upstream `ort-sys` downloads prebuilt
//! binaries from `cdn.pyke.io`; this copy has no downloader and no
//! shared-library (DLL/`.so`/`.dylib`) path. It links a static archive that is
//! checked in next to the crate:
//!
//! ```text
//! onnxruntime/<target-triple>/onnxruntime.lib.7z     # Windows MSVC
//! onnxruntime/<target-triple>/libonnxruntime.a.7z    # Linux/Android
//! ```
//!
//! The archive is extracted into this build script's `OUT_DIR` before linking,
//! so the repository stays small and the source tree is never modified. Only a
//! file named `onnxruntime.lib` or `libonnxruntime.a` is accepted; a shared
//! library in the directory is ignored.
//!
//! Every target in `__02_update_clean_build.cmd` has an archive: Windows
//! x64/x86/ARM64, Linux gnu and musl on x86_64/i686/ARMv7/ARM64, and the four
//! Android ABIs. Each one was built from the ONNX Runtime 1.31.1 source by
//! `__03_build_onnxruntime_archives.cmd`. `README-opencode-mem.md` next to this
//! crate lists the sizes. The Windows archives use the MSVC static CRT (`/MT`),
//! which is why `rust/.cargo/config.toml` enables `+crt-static`. The Linux and
//! Android archives are linked with the target's static C++ runtime
//! (`libstdc++.a` / `libc++_static`), so no ONNX Runtime or C++ shared library
//! is needed at run time.

use std::env;
use std::path::{Path, PathBuf};

use crate::{log, static_link};

/// Locate the static archive for the current target and extract it.
pub fn find() -> Option<PathBuf> {
	let target = env::var("TARGET").ok()?;
	let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").ok()?);
	for candidate in [
		manifest.join("onnxruntime").join(&target),
		manifest.join("onnxruntime").join(&target).join("lib"),
	] {
		if let Some(extracted) = extract_archive(&candidate) {
			return Some(extracted);
		}
	}
	None
}

/// Extract the `.7z` archive in `dir` into `OUT_DIR` and return the directory
/// that contains the resulting static library.
///
/// Extraction happens on every build-script run and the destination is rebuilt
/// from scratch, so replacing an archive always takes effect. The extracted
/// files live under `target/`; the source tree stays untouched.
fn extract_archive(dir: &Path) -> Option<PathBuf> {
	if !dir.is_dir() {
		return None;
	}
	let mut archives: Vec<PathBuf> = dir
		.read_dir()
		.ok()?
		.filter_map(Result::ok)
		.map(|entry| entry.path())
		.filter(|path| {
			path.is_file()
				&& path
					.extension()
					.is_some_and(|extension| extension.eq_ignore_ascii_case("7z"))
		})
		.collect();
	archives.sort();
	let archive = match archives.as_slice() {
		[] => {
			log::debug!("no `.7z` archive in `{}`", dir.display());
			return None;
		}
		[archive] => archive.clone(),
		_ => {
			log::error!(
				"`{}` contains more than one `.7z` archive ({}); keep only the one for this target",
				dir.display(),
				archives
					.iter()
					.map(|path| path.file_name().unwrap_or_default().to_string_lossy())
					.collect::<Vec<_>>()
					.join(", ")
			);
			return None;
		}
	};
	println!("cargo:rerun-if-changed={}", archive.display());

	let out_dir = PathBuf::from(env::var("OUT_DIR").ok()?).join("onnxruntime-prebuilt");
	log::debug!(
		"extracting `{}` into `{}`",
		archive.display(),
		out_dir.display()
	);
	// Remove stale files so a renamed entry inside a new archive cannot leave
	// two libraries in the directory.
	let _ = std::fs::remove_dir_all(&out_dir);
	if let Err(error) = sevenz_rust2::decompress_file(&archive, &out_dir) {
		log::error!(
			"failed to extract ONNX Runtime archive `{}`: {error}",
			archive.display()
		);
		return None;
	}
	if has_static_library(&out_dir) {
		return Some(out_dir);
	}
	// Tolerate archives that wrap the library in one top-level directory.
	let wrapped = out_dir
		.read_dir()
		.ok()?
		.filter_map(Result::ok)
		.map(|entry| entry.path())
		.find(|path| has_static_library(path));
	if wrapped.is_none() {
		log::error!(
			"`{}` does not contain `onnxruntime.lib` or `libonnxruntime.a`",
			archive.display()
		);
	}
	wrapped
}

/// `true` when `dir` holds a static ONNX Runtime library.
///
/// Shared libraries are deliberately not recognized: this crate only supports
/// static linking.
fn has_static_library(dir: &Path) -> bool {
	dir.is_dir()
		&& dir.read_dir().ok().is_some_and(|entries| {
			entries.filter_map(Result::ok).any(|entry| {
				let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
				name == "onnxruntime.lib" || name == "libonnxruntime.a"
			})
		})
}

/// Link against the static library in `dir`. Returns `false` when no usable
/// library was found.
pub fn link(dir: &Path) -> bool {
	println!("cargo:rerun-if-changed={}", dir.display());
	log::debug!(
		"using local static ONNX Runtime archive from `{}`",
		dir.display()
	);
	static_link::static_link(dir)
}
