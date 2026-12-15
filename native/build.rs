fn main() -> std::io::Result<()> {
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
