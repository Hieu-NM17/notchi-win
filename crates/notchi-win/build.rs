fn main() {
    println!("cargo:rerun-if-changed=res/notchi-win.rc");
    println!("cargo:rerun-if-changed=res/notchi-win.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let _ = embed_resource::compile("res/notchi-win.rc", embed_resource::NONE);
    }
}
