use std::{fs, path::Path};

fn extract_app_version() -> String {
    let pkg_path = Path::new("../../package.json");
    println!("cargo:rerun-if-changed={}", pkg_path.display());
    if let Ok(raw) = fs::read_to_string(pkg_path) {
        for line in raw.lines() {
            let tr = line.trim();
            if let Some(rest) = tr.strip_prefix("\"version\"") {
                if let Some(colon) = rest.trim_start().strip_prefix(':') {
                    let val = colon.trim().trim_end_matches(',').trim();
                    if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
                        return val[1..val.len() - 1].to_string();
                    }
                }
            }
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

fn main() {
    let ver = extract_app_version();
    println!("cargo:rustc-env=PEEKABOO_APP_VERSION={ver}");
    tauri_build::build();
}
