unsafe extern "C" {
	#[link_name = "\n\n!!! The ort-sys crate could not link to ONNX Runtime because:
	- the static archive for the current target is missing from `vendor/ort-sys-ocmem/onnxruntime/<target-triple>/`
	- the archive does not contain `onnxruntime.lib` (Windows) or `libonnxruntime.a` (Linux/Android)
	- `ORT_LIB_PATH` (or `ORT_IOS_XCFWK_PATH` on iOS) points at a directory without a static ONNX Runtime build

This vendored copy links static archives only; it has no downloader and no
shared-library (DLL/`.so`) fallback.

To rectify this:
	- add the `.7z` static archive for this target (see vendor/ort-sys-ocmem/README-opencode-mem.md)
	- or rebuild it with `__03_build_onnxruntime_archives.cmd`
	- or build without local embeddings (`--no-default-features`) and use a remote
	  endpoint or the `builtin/hash` backend
	- or enable ort's `alternative-backend` feature if you intend to use a different backend
	  (or ort-sys' `disable-linking` feature if you use this crate directly)\n"]
	#[cfg(link_error_generic)]
	fn generic() -> !;
}

#[cfg(link_error_generic)]
#[used]
static _TRIGGER_GENERIC: unsafe extern "C" fn() -> ! = generic;
