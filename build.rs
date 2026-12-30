#[path = "src/maintenance/update/source.rs"]
mod source;

#[cfg(windows)]
const RT_ICON: u16 = 3;
#[cfg(windows)]
const RT_GROUP_ICON: u16 = 14;
#[cfg(windows)]
const RES_MEMORY_FLAGS: u16 = 0x1030;
#[cfg(windows)]
const RES_LANGUAGE_EN_US: u16 = 0x0409;

#[cfg(windows)]
fn push_res_entry(out: &mut Vec<u8>, resource_type: u16, resource_id: u16, data: &[u8]) {
    let data_size = u32::try_from(data.len()).expect("icon resource exceeds u32 length");
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&resource_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&resource_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&RES_MEMORY_FLAGS.to_le_bytes());
    out.extend_from_slice(&RES_LANGUAGE_EN_US.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    let pad = (4 - (data.len() % 4)) % 4;
    out.resize(out.len() + pad, 0);
}

#[cfg(windows)]
fn compile_ico_to_res(ico: &[u8]) -> Vec<u8> {
    assert!(ico.len() >= 6, "ICO file too short for ICONDIR header");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let resource_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    assert!(
        reserved == 0 && resource_type == 1 && count > 0,
        "invalid ICO header"
    );

    let dir_end = 6 + usize::from(count) * 16;
    assert!(ico.len() >= dir_end, "ICO file truncated in ICONDIRENTRY");

    let mut res = Vec::with_capacity(ico.len() + 256);
    res.extend_from_slice(&0u32.to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    res.extend_from_slice(&0xFFFFu16.to_le_bytes());
    res.extend_from_slice(&0u16.to_le_bytes());
    res.extend_from_slice(&0xFFFFu16.to_le_bytes());
    res.extend_from_slice(&0u16.to_le_bytes());
    res.extend_from_slice(&[0u8; 16]);

    let mut group_icon = Vec::with_capacity(6 + usize::from(count) * 14);
    group_icon.extend_from_slice(&ico[0..6]);

    for index in 0..usize::from(count) {
        let entry_offset = 6 + index * 16;
        let entry = &ico[entry_offset..entry_offset + 16];
        let image_len = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let image_offset =
            u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let image_end = image_offset
            .checked_add(image_len)
            .expect("ICO entry offset overflow");
        assert!(image_end <= ico.len(), "ICO image slice out of bounds");

        let icon_id = u16::try_from(index + 1).expect("ICO entry count exceeds u16");
        push_res_entry(&mut res, RT_ICON, icon_id, &ico[image_offset..image_end]);

        group_icon.extend_from_slice(&entry[0..12]);
        group_icon.extend_from_slice(&icon_id.to_le_bytes());
    }

    push_res_entry(&mut res, RT_GROUP_ICON, 1, &group_icon);
    res
}

// Rebuilds this crate when another checkout reuses its target directory. See .cargo/config.toml.
const _: Option<&str> = option_env!("SODA_WORKSPACE_ROOT");

fn main() {
    for input in source::INPUTS {
        println!("cargo:rerun-if-changed={input}");
    }
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fingerprint = source::fingerprint(manifest_dir).unwrap_or_default();
    println!("cargo:rustc-env=SODA_BUILD_FINGERPRINT={fingerprint}");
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
    #[cfg(windows)]
    {
        let manifest = manifest_dir.join("resources").join("sd.manifest");
        println!("cargo:rustc-link-arg-bin=sd=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=sd=/MANIFESTINPUT:{}",
            manifest.display()
        );

        let ico_path = manifest_dir
            .join("windows")
            .join("assets")
            .join("app-dark.ico");
        let ico_bytes = std::fs::read(&ico_path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", ico_path.display()));
        let res_bytes = compile_ico_to_res(&ico_bytes);
        let out_dir = std::path::PathBuf::from(
            std::env::var_os("OUT_DIR").expect("OUT_DIR missing in build.rs"),
        );
        let res_path = out_dir.join("sd-icon.res");
        std::fs::write(&res_path, res_bytes)
            .unwrap_or_else(|error| panic!("failed to write {}: {error}", res_path.display()));
        println!("cargo:rustc-link-arg-bin=sd={}", res_path.display());
    }
}
