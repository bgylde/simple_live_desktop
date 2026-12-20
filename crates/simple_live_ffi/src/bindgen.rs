fn main() {
    if std::env::args_os().skip(1).eq(["--core-api-version"]) {
        println!("{}", simple_live_ffi::core_api_version());
        return;
    }
    uniffi::uniffi_bindgen_main();
}
