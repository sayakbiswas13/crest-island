//! Embeds `app.manifest` (package identity) into the exe with the MSVC linker.

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
}
