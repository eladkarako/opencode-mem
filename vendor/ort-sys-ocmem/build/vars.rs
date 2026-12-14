use std::env;

pub const SYSTEM_LIB_PATH: &[&str] = &["ORT_LIB_PATH", "ORT_LIB_LOCATION"];
pub const SYSTEM_LIB_PROFILE: &str = "ORT_LIB_PROFILE";
pub const VCPKG_TARGET: &str = "ORT_VCPKG_TARGET";
pub const IOS_ONNX_XCFWK_PATH: &[&str] = &["ORT_IOS_XCFWK_PATH", "ORT_IOS_XCFWK_LOCATION"];
pub const IOS_ONNX_EXT_XCFWK_PATH: &[&str] = &["ORT_EXT_IOS_XCFWK_PATH", "ORT_EXT_IOS_XCFWK_LOCATION"];
pub const CXX_STDLIB: &[&str] = &[
	"ORT_CXX_STDLIB",
	"CXXSTDLIB" // Used by the `cc` crate - we should mirror if this is set for other C++ crates
];

pub fn get(var: &str) -> Option<String> {
	println!("cargo:rerun-if-env-changed={var}");
	env::var(var).ok()
}

pub fn get_any(vars: &[&str]) -> Option<String> {
	for var in vars {
		if let Some(r) = get(var) {
			return Some(r);
		}
	}
	None
}
