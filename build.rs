fn main() {
    println!("cargo:rerun-if-changed=resources/sd.manifest");
    println!("cargo:rerun-if-env-changed=CI");
    let is_ci = std::env::var_os("CI").is_some_and(|value| {
        let text = value.to_string_lossy();
        !text.is_empty() && !text.eq_ignore_ascii_case("false") && text != "0"
    });
    if !is_ci {
        // Local builds embed their source checkout path so an installed `sd`
        // binary can update itself from any working directory without extra
        // setup. CI builds omit it so release artifacts never bake runner paths.
        println!(
            "cargo:rustc-env=SODA_BUILD_SOURCE_ROOT={}",
            env!("CARGO_MANIFEST_DIR")
        );
    }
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
