fn main() {
    println!("cargo:rerun-if-changed=resources/sd.manifest");
    let target = std::env::var("TARGET").expect("Cargo must supply TARGET to the build script");
    if target.ends_with("windows-msvc") {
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
