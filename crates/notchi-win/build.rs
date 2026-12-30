fn main() {
    println!("cargo:rerun-if-changed=res/notchi-win.rc");
    println!("cargo:rerun-if-changed=res/notchi-win.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let res = embed_resource::compile("res/notchi-win.rc", embed_resource::NONE);
        if let Err(err) = res.manifest_required() {
            eprintln!("error: failed to compile Windows resource res/notchi-win.rc: {err:?}");
            std::process::exit(1);
        }
    }
}
