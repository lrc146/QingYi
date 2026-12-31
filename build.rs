use std::{env, fs, path::PathBuf, process::Command};
#[path = "tools/app-icon.rs"]
mod app_icon;

fn main() {
    for path in [
        "tools/qingyi.manifest",
        "tools/qingyi.rc",
        "tools/app-icon.rs",
        "Cargo.toml",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let version = env!("CARGO_PKG_VERSION");
    let resource = include_str!("tools/qingyi.rc")
        .replace(
            "@NUMERIC_VERSION@",
            &format!("{},0", version.replace('.', ",")),
        )
        .replace("@VERSION@", version);
    fs::write(out.join("qingyi.rc"), resource).expect("Write resource metadata");
    fs::write(out.join("qingyi.ico"), app_icon::make()).expect("Write app icon");
    fs::write(out.join("brand.bmp"), app_icon::mark()).expect("Write GPUI mark");
    fs::copy("tools/qingyi.manifest", out.join("qingyi.manifest"))
        .expect("Stage application manifest");
    // GPUI imports TaskDialogIndirect by name. Tests and binaries both need
    // Common Controls v6 before Windows resolves their imports.
    let msvc = env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc";
    let obj = out.join(if msvc { "qingyi.res" } else { "qingyi.o" });
    let status = if msvc {
        Command::new("rc.exe")
            .current_dir(&out)
            .arg("/nologo")
            .arg("/fo")
            .arg(&obj)
            .arg("qingyi.rc")
            .status()
    } else {
        Command::new("windres")
            .current_dir(&out)
            .args(["--codepage=65001", "-i", "qingyi.rc", "-O", "coff", "-o"])
            .arg(&obj)
            .status()
    }
    .expect("Windows resource compiler required");
    assert!(status.success(), "Failed to build Windows resources");
    println!("cargo:rustc-link-arg={}", obj.display());
}
