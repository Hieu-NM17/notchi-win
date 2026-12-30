fn main() {
    println!("cargo:rerun-if-changed=res/notchi-hook.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if let Err(err) =
            embed_resource::compile("res/notchi-hook.rc", embed_resource::NONE).manifest_required()
        {
            eprintln!("error: failed to compile Windows resource res/notchi-hook.rc: {err}");
            std::process::exit(1);
        }
    }
}
