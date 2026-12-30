fn main() {
    println!("cargo:rerun-if-changed=res/notchi-hook.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let _ = embed_resource::compile("res/notchi-hook.rc", embed_resource::NONE);
    }
}
