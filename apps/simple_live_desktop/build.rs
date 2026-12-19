fn main() {
    println!("cargo:rerun-if-changed=assets/simple_live_desktop.ico");
    println!("cargo:rerun-if-changed=desktop.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = [
            concat!(
                "VERSION_NUM=",
                env!("CARGO_PKG_VERSION_MAJOR"),
                ",",
                env!("CARGO_PKG_VERSION_MINOR"),
                ",",
                env!("CARGO_PKG_VERSION_PATCH"),
                ",0"
            ),
            concat!("VERSION_TEXT=", env!("CARGO_PKG_VERSION")),
        ];
        embed_resource::compile("desktop.rc", version)
            .manifest_required()
            .expect("无法嵌入 Simple Live 应用资源");
    }
}
