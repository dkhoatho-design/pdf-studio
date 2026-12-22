use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app_icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = std::env::var("OUT_DIR").unwrap();
        let res_obj = Path::new(&out_dir).join("app_icon.o");

        // Prefer WINDRES env var, then PATH ("windres.exe")
        let mut windres_candidates: Vec<String> = Vec::new();
        if let Ok(custom) = std::env::var("WINDRES") {
            if !custom.trim().is_empty() {
                windres_candidates.push(custom);
            }
        }
        windres_candidates.push("windres.exe".to_string());

        for candidate in &windres_candidates {
            if let Ok(status) = Command::new(candidate)
                .args(["assets/app.rc", "-O", "coff", "-o"])
                .arg(&res_obj)
                .status()
            {
                if status.success() && res_obj.exists() {
                    println!("cargo:rustc-link-arg={}", res_obj.display());
                    break;
                }
            }
        }
    }
}
