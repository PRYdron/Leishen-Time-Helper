use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let ico = root.join("assets").join("leishen_v4.ico");
    let manifest = root.join("assets").join("app.manifest");

    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-changed={}", manifest.display());

    let rc_path = out_dir.join("daemon_res.rc");
    let res_obj = out_dir.join("daemon_res.o");
    let ico_esc = ico.to_string_lossy().replace('\\', "\\\\");
    let rc_content = format!("1 ICON \"{}\"\n", ico_esc);
    std::fs::write(&rc_path, rc_content).unwrap();

    let status = Command::new("windres")
        .args([
            rc_path.to_str().unwrap(),
            "-O",
            "coff",
            "-o",
            res_obj.to_str().unwrap(),
        ])
        .status();

    if let Ok(s) = status {
        if s.success() {
            println!("cargo:rustc-link-arg={}", res_obj.display());
        }
    }
}
