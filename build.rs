fn main() {
    println!("cargo:rerun-if-changed=resources/app.manifest");
    println!("cargo:rerun-if-changed=resources/app.rc");
    println!("cargo:rerun-if-changed=resources/app.ico");
    println!("cargo:rerun-if-changed=src/main.rs");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        let manifest_dir =
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set");
        let manifest_root = std::path::Path::new(&manifest_dir);
        let has_bin = manifest_root.join("src").join("main.rs").exists()
            || manifest_root.join("src").join("bin").exists();
        if has_bin {
            let manifest_path = manifest_root.join("resources").join("app.manifest");
            println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
            println!(
                "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
                manifest_path.display()
            );

            let rc_path = manifest_root.join("resources").join("app.rc");
            let ico_path = manifest_root.join("resources").join("app.ico");
            if rc_path.exists() && ico_path.exists() {
                if let Ok(out_dir) = std::env::var("OUT_DIR") {
                    let res_path = std::path::Path::new(&out_dir).join("app.res");
                    if let Ok(status) = std::process::Command::new("rc.exe")
                        .arg("/nologo")
                        .arg("/fo")
                        .arg(&res_path)
                        .arg(&rc_path)
                        .status()
                    {
                        if status.success() && res_path.exists() {
                            println!("cargo:rustc-link-arg-bins={}", res_path.display());
                        }
                    }
                }
            }
        }
    }
}
