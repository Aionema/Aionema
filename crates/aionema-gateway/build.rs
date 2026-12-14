use std::{env, fs, path::Path, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
fn main() {
    println!("cargo:rerun-if-env-changed=AIONEMA_BUILD_REVISION");
    println!("cargo:rerun-if-env-changed=AIONEMA_BUILD_SOURCE_URL");
    if Path::new("../../SOURCE_REVISION").exists() {
        println!("cargo:rerun-if-changed=../../SOURCE_REVISION");
    }
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
    }
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"]) {
        if let Some(path) = git(&["rev-parse", "--git-path", &reference]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let revision = env::var("AIONEMA_BUILD_REVISION")
        .ok()
        .or_else(|| fs::read_to_string(Path::new("../../SOURCE_REVISION")).ok())
        .or_else(|| git(&["rev-parse", "HEAD"]))
        .unwrap_or_default();
    let revision = revision.trim();
    let revision =
        if matches!(revision.len(), 40 | 64) && revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            revision
        } else {
            "unversioned"
        };
    println!("cargo:rustc-env=AIONEMA_REVISION={revision}");
    let url = env::var("AIONEMA_BUILD_SOURCE_URL")
        .ok()
        .filter(|s| s.starts_with("https://") && !s.chars().any(char::is_whitespace))
        .unwrap_or_else(|| {
            if revision == "unversioned" {
                "https://github.com/Aionema/Aionema".into()
            } else {
                format!("https://github.com/Aionema/Aionema/archive/{revision}.tar.gz")
            }
        });
    println!("cargo:rustc-env=AIONEMA_COMPILED_SOURCE={url}");
}
