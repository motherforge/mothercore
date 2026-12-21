//! Embeds the Mothercore icon resource into `mothercore-launcher.exe`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=mothercore-launcher.rc");
    println!("cargo:rerun-if-changed=../mothercore/mothercore.ico");
    println!("cargo:rerun-if-changed=assets/hero_banner.rgba");
    println!("cargo:rerun-if-changed=assets/promo_card.rgba");
    println!("cargo:rerun-if-changed=assets/logo_64.rgba");
    println!("cargo:rerun-if-changed=assets/logo_32.rgba");

    // The build a crash report names (`services::report_version`), stamped
    // as the runtime's build script does: MOTHERCORE_RELEASE_VERSION for a
    // build whose sources have no git, else the tag the checkout is at, with
    // -dirty for local changes (`git describe`); nothing otherwise.
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-env-changed=MOTHERCORE_RELEASE_VERSION");
    if let Some(version) = release_version() {
        println!("cargo:rustc-env=MOTHERCORE_VERSION={version}");
    }

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let rc_file = manifest_dir.join("mothercore-launcher.rc");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let res_file = out_dir.join("mothercore-launcher.res");

    let rc = find_rc().unwrap_or_else(|| PathBuf::from("rc.exe"));
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status();
    if let Ok(s) = status
        && s.success()
    {
        println!("cargo:rustc-link-arg-bin=mothercore-launcher={}", res_file.display());
    }
}

fn release_version() -> Option<String> {
    std::env::var("MOTHERCORE_RELEASE_VERSION")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .or_else(|| {
            let out = Command::new("git")
                .args(["describe", "--tags", "--always", "--dirty"])
                .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."))
                .output()
                .ok()?;
            (out.status.success())
                .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
                .filter(|v| !v.is_empty())
        })
}

fn find_rc() -> Option<PathBuf> {
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("x64").join("rc.exe").is_file())
        .collect();
    versions.sort();
    versions.pop().map(|v| v.join("x64").join("rc.exe"))
}
