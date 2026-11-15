fn main() {
    println!("cargo:rerun-if-changed=resources/sd.manifest");
    if cfg!(windows) {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("sd.manifest");
        println!("cargo:rustc-link-arg-bin=sd=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=sd=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
