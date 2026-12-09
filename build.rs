fn main() {
    println!("cargo:rerun-if-changed=assets/jshot.rc");
    println!("cargo:rerun-if-changed=assets/jshot.ico");
    println!("cargo:rerun-if-changed=assets/jshot.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/jshot.rc", embed_resource::NONE)
            .manifest_required()
            .expect("Windows SDK resource compiler is required");
    }
}
