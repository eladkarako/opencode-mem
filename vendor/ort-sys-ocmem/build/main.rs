use std::{env, path::PathBuf};

mod local_prebuilt;
mod log;
#[cfg(feature = "pkg-config")]
mod pkg_config;
mod static_link;
mod vars;

fn main() {
	println!("cargo:rustc-check-cfg=cfg(link_error_generic)");

	if env::var("DOCS_RS").is_ok() || cfg!(feature = "disable-linking") {
		// On docs.rs we do not need to link and have no network access. With
		// `disable-linking` the application either loads the runtime itself or
		// uses the `alternative-backend` feature, so this build script has
		// nothing to do.
		return;
	}

	#[cfg(feature = "pkg-config")]
	if self::pkg_config::attempt() {
		// linking with `pkg-config` was successful, no need to do anything
		return;
	}

	// Try to link to iOS frameworks first since this process is very different
	// from normal static linking.
	if self::static_link::link_ios_frameworks() {
		self::static_link::static_link_prerequisites();
		return;
	}

	// Explicit opt-out for users who build ONNX Runtime themselves: only a
	// static library/archive is accepted, there is no dynamic fallback.
	if let Some(lib_dir) = vars::get_any(vars::SYSTEM_LIB_PATH) {
		let lib_dir = PathBuf::from(lib_dir);
		if !self::static_link::static_link(&lib_dir) {
			log::error!(
				"ort-sys could not find a static ONNX Runtime build in `{}`
note: rerun the build with `cargo build -vv | grep ort-sys` to see debug messages",
				lib_dir.display()
			);
			println!("cargo:rustc-cfg=link_error_generic");
		} else {
			self::static_link::static_link_prerequisites();
		}

		return;
	}

	// opencode-mem patch: link the static archive checked in next to this crate.
	// There is no downloader and no shared-library branch in this vendored copy.
	if let Some(lib_dir) = self::local_prebuilt::find() {
		if self::local_prebuilt::link(&lib_dir) {
			self::static_link::static_link_prerequisites();
			return;
		}
		log::error!(
			"found local ONNX Runtime directory `{}`, but static linking failed",
			lib_dir.display()
		);
	} else {
		log::error!(
			"no static ONNX Runtime archive for `{}`; expected `onnxruntime/<triple>/<name>.7z` next to this crate",
			env::var("TARGET").unwrap_or_else(|_| "the current target".to_string())
		);
	}

	// Defer the error to the linking step so `cargo check` still works when the
	// crate is built with `disable-linking`.
	println!("cargo:rustc-cfg=link_error_generic");
}
