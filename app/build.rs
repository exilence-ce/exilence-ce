fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=/STACK:8388608");
        } else {
            println!("cargo:rustc-link-arg=-Wl,--stack,8388608");
        }

        println!("cargo:rerun-if-changed=../src-tauri/icons/icon.ico");
        let mut res = tauri_winres::WindowsResource::new();
        // gpui-pre-windows loads the window class HICON from resource ID 1.
        res.set_icon_with_id("../src-tauri/icons/icon.ico", "1");
        if let Err(err) = res.compile() {
            panic!("failed to compile Windows icon resource: {err}");
        }
    }
}
