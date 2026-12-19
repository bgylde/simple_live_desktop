fn main() {
    println!("cargo:rerun-if-changed=assets/simple_live_desktop.ico");
    println!("cargo:rerun-if-changed=desktop.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("desktop.rc", embed_resource::NONE)
            .manifest_required()
            .expect("无法嵌入 simple_live_desktop 图标");
    }
}
