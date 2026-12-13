//! Local prebuilt ONNX Runtime binaries.
//!
//! This is the opencode-mem patch. Upstream downloads archives from
//! `cdn.pyke.io`, which is blocked in some environments (HTTP 403). If this
//! crate contains a `onnxruntime/<target-triple>/` directory (or
//! `onnxruntime/<target-triple>/lib/`), link against those files instead.
//!
//! Layout:
//!
//! ```text
//! onnxruntime/<target-triple>/onnxruntime.lib.7z             # Windows MSVC, static
//! onnxruntime/<target-triple>/libonnxruntime.a.7z            # Linux/Android, static
//! onnxruntime/<target-triple>/onnxruntime.lib                # static (unpacked)
//! onnxruntime/<target-triple>/onnxruntime.dll                # optional dynamic
//! onnxruntime/<target-triple>/libonnxruntime.so*             # optional dynamic
//! ```
//!
//! A `.7z` archive is extracted into this build script's `OUT_DIR` before
//! linking, so the checked-in repository stays small and no source-tree files
//! are overwritten. A plain `.lib`/`.a` still works and is used as-is. A shared
//! library (`.dll`, `.so`, `.dylib`) switches to dynamic linking and copies the
//! runtime next to the built executable.
//!
//! Most targets in `__02_update_clean_build.cmd` have an ONNX Runtime 1.31.1
//! static archive: Windows x64/x86/ARM64, Linux gnu on x86_64/i686/ARMv7/ARM64,
//! and x86_64 musl. The ARMv7/ARM64/i686 musl targets and the four Android ABIs
//! are still built with `--no-default-features`. `README-opencode-mem.md` next to
//! this crate lists the sizes; `__03_build_onnxruntime_archives.cmd`
//! rebuilds them from source. The Windows archives use the MSVC static CRT
//! (`/MT`), which is why `rust/.cargo/config.toml` enables `+crt-static`. The
//! Linux and Android archives are linked with the target's static C++ runtime
//! (`libstdc++` / `libc++_static`), so no ONNX Runtime or C++ shared library is
//! needed at run time.

use std::env;
use std::path::{Path, PathBuf};

#[cfg(feature = "copy-dylibs")]
use crate::dynamic_link;
use crate::{log, static_link, vars};

/// Locate local prebuilt binaries for the current target.
pub fn find() -> Option<PathBuf> {
	let explicit = vars::get("OPENCODE_MEM_ORT_LIB_PATH")
		.or_else(|| vars::get("OCMEM_ORT_LIB_PATH"));
	if let Some(dir) = explicit {
		let dir = PathBuf::from(dir);
		if has_binaries(&dir) {
			return Some(dir);
		}
		if let Some(extracted) = extract_archive(&dir) {
			return Some(extracted);
		}
		log::warning!(
			"OPENCODE_MEM_ORT_LIB_PATH points to `{}`, but it does not contain ONNX Runtime libraries",
			dir.display()
		);
	}

	let target = env::var("TARGET").ok()?;
	let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").ok()?);
	for candidate in [
		manifest.join("onnxruntime").join(&target),
		manifest.join("onnxruntime").join(&target).join("lib"),
	] {
		if has_binaries(&candidate) {
			return Some(candidate);
		}
		if let Some(extracted) = extract_archive(&candidate) {
			return Some(extracted);
		}
	}
	None
}

/// Extract the first `.7z` file in `dir` into `OUT_DIR` and return the
/// directory that contains the resulting library.
///
/// Extraction happens on every build-script run and the destination is rebuilt
/// from scratch, so replacing an archive always takes effect. The extracted
/// files live under `target/`; the source tree stays untouched.
fn extract_archive(dir: &Path) -> Option<PathBuf> {
	if !dir.is_dir() {
		return None;
	}
	let archive = dir
		.read_dir()
		.ok()?
		.filter_map(Result::ok)
		.map(|entry| entry.path())
		.find(|path| {
			path.is_file()
				&& path
					.extension()
					.is_some_and(|extension| extension.eq_ignore_ascii_case("7z"))
		})?;
	println!("cargo:rerun-if-changed={}", archive.display());

	let out_dir = PathBuf::from(env::var("OUT_DIR").ok()?)
		.join("onnxruntime-prebuilt");
	log::debug!(
		"extracting `{}` into `{}`",
		archive.display(),
		out_dir.display()
	);
	// Remove stale files so a renamed entry inside a new archive cannot leave
	// two libraries in the directory.
	let _ = std::fs::remove_dir_all(&out_dir);
	if let Err(error) = sevenz_rust2::decompress_file(&archive, &out_dir) {
		log::warning!(
			"failed to extract ONNX Runtime archive `{}`: {error}",
			archive.display()
		);
		return None;
	}
	if has_binaries(&out_dir) {
		return Some(out_dir);
	}
	// Tolerate archives that wrap the library in one top-level directory.
	out_dir
		.read_dir()
		.ok()?
		.filter_map(Result::ok)
		.map(|entry| entry.path())
		.find(|path| has_binaries(path))
}

fn has_binaries(dir: &Path) -> bool {
	dir.is_dir() && dir.read_dir().ok().is_some_and(|entries| {
		entries.filter_map(Result::ok).any(|entry| {
			let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
			name == "onnxruntime.lib"
				|| name == "libonnxruntime.a"
				|| name == "onnxruntime.dll"
				|| name.starts_with("libonnxruntime.so")
				|| name.starts_with("libonnxruntime.dylib")
		})
	})
}

pub fn has_shared_library(dir: &Path) -> bool {
	dir.read_dir().ok().is_some_and(|entries| {
		entries.filter_map(Result::ok).any(|entry| {
			let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
			name.ends_with(".dll") || name.contains(".so") || name.ends_with(".dylib")
		})
	})
}

/// Link against `dir`. Returns `false` when no usable library was found.
pub fn link(dir: &Path) -> bool {
	println!("cargo:rerun-if-changed={}", dir.display());
	log::debug!("using local ONNX Runtime binaries from `{}`", dir.display());

	if has_shared_library(dir) {
		println!("cargo:rustc-link-lib=onnxruntime");
		println!("cargo:rustc-link-search=native={}", dir.display());
		#[cfg(feature = "copy-dylibs")]
		dynamic_link::copy_dylibs(dir);
		return true;
	}

	static_link::static_link(dir)
}
