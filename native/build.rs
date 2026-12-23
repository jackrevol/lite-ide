fn main() -> std::io::Result<()> {
    println!("cargo:rustc-check-cfg=cfg(hangul_preview)");
    println!("cargo:rerun-if-env-changed=LITE_HANGUL_PREVIEW");
    if std::env::var("LITE_HANGUL_PREVIEW").as_deref() == Ok("1") {
        assert_eq!(std::env::var("CARGO_CFG_TARGET_OS").unwrap(), "macos");
        let dir = std::path::Path::new("target/hangul-preview/build/hangul").canonicalize()?;
        println!("cargo:rerun-if-changed={}/libhangul.1.dylib", dir.display());
        println!("cargo:rustc-cfg=hangul_preview");
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=dylib=hangul");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
    }
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rerun-if-changed=../resources/icon.ico");
        println!("cargo:rerun-if-changed=Cargo.toml");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("../resources/icon.ico")
            .set("ProductName", "Lite IDE")
            .set("FileDescription", "Lite IDE")
            .set("OriginalFilename", "Lite IDE.exe")
            .set("CompanyName", "jackrevol");
        if !cfg!(windows) {
            resource
                .set_toolkit_path(".")
                .set_windres_path("x86_64-w64-mingw32-windres")
                .set_ar_path("x86_64-w64-mingw32-ar");
        }
        resource.compile()?;
    }
    Ok(())
}
