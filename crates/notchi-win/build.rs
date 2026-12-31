fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_embedded_hook)");
    println!("cargo:rerun-if-changed=res/notchi-win.rc");
    println!("cargo:rerun-if-changed=res/notchi-win.manifest");
    println!("cargo:rerun-if-env-changed=NOTCHI_EMBEDDED_HOOK_PATH");

    if let Ok(raw_path) = std::env::var("NOTCHI_EMBEDDED_HOOK_PATH") {
        let trimmed = raw_path.trim();
        if !trimmed.is_empty() {
            let p = std::path::Path::new(trimmed);
            if !p.is_file() {
                eprintln!(
                    "error: NOTCHI_EMBEDDED_HOOK_PATH does not exist or is not a file: {trimmed}"
                );
                std::process::exit(1);
            }
            let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            println!("cargo:rerun-if-changed={}", abs.display());
            println!("cargo:rustc-cfg=has_embedded_hook");
            println!(
                "cargo:rustc-env=NOTCHI_EMBEDDED_HOOK_FILE={}",
                abs.display()
            );
        }
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let res = embed_resource::compile("res/notchi-win.rc", embed_resource::NONE);
        if let Err(err) = res.manifest_required() {
            eprintln!("error: failed to compile Windows resource res/notchi-win.rc: {err:?}");
            std::process::exit(1);
        }
    }
}
