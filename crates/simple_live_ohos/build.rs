fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("ohos") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libsimple_live_ohos.so");
    }
}
