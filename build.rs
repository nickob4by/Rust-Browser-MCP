use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(target_os = "windows")]
    copy_webview2_loader();
}

#[cfg(target_os = "windows")]
fn copy_webview2_loader() {
    let out_dir = match env::var("OUT_DIR") {
        Ok(v) => PathBuf::from(v),
        Err(_) => return,
    };
    // OUT_DIR is typically: target/<profile>/build/<pkg>-<hash>/out
    let Some(build_dir) = out_dir.parent().and_then(|p| p.parent()) else {
        return;
    };
    let Some(profile_dir) = build_dir.parent() else {
        return;
    };

    let arch_folder = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x64",
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    let Ok(entries) = fs::read_dir(build_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("webview2-com-sys-") {
            continue;
        }
        let candidate = entry
            .path()
            .join("out")
            .join(arch_folder)
            .join("WebView2Loader.dll");
        if candidate.is_file() {
            let dest = profile_dir.join("WebView2Loader.dll");
            let _ = fs::copy(&candidate, &dest);
            break;
        }
    }
}
