//! Give the shared library a soname, on Linux, so that a program linked
//! with it names the release series it was built for: the major version,
//! or, before 1.0, when a minor release may break what came before, the
//! major and minor versions, as libexpectb.so.0.1.

/// Tell cargo the soname to link libexpectb.so with.
fn main() {
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target == "linux" {
        let major = env!("CARGO_PKG_VERSION_MAJOR");
        let minor = env!("CARGO_PKG_VERSION_MINOR");
        let series = if major == "0" {
            format!("{}.{}", major, minor)
        } else {
            major.to_string()
        };
        println!(
            "cargo:rustc-cdylib-link-arg=-Wl,-soname,libexpectb.so.{}",
            series
        );
    }
    println!("cargo:rerun-if-changed=build.rs");
}
