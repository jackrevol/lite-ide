fn main() -> std::io::Result<()> {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=vendor/libhangul");
        println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
        let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "arm64",
            Ok("x86_64") => "x86_64",
            _ => panic!("지원하지 않는 macOS 아키텍처입니다."),
        };
        let dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("libhangul");
        let status = std::process::Command::new("sh")
            .args(["vendor/libhangul/build.sh", arch])
            .arg(&dir)
            .status()?;
        if !status.success() {
            return Err(std::io::Error::other("libhangul 빌드 실패"));
        }
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=dylib=hangul.1");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
        // 테스트와 개발 실행용 경로는 패키지를 서명하기 전에 제거합니다.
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
