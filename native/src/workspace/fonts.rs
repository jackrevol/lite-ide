use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::LazyLock;

// egui는 소유한 글꼴을 파싱할 때 바이트 전체를 복사합니다. 프로세스 수명 동안
// 시스템 글꼴마다 원본 하나만 유지하고 모든 크기와 UI 컨텍스트에서 빌려 씁니다.
enum FontBytes {
    #[cfg(target_os = "macos")]
    Mapped(memmap2::Mmap),
    Owned(Vec<u8>),
}

impl FontBytes {
    fn load(paths: &[&str]) -> Option<Self> {
        paths.iter().find_map(|path| {
            #[cfg(target_os = "macos")]
            if path.starts_with("/System/Library/Fonts/") {
                let file = std::fs::File::open(path).ok()?;
                // SAFETY: 아래 고정된 macOS 읽기 전용 시스템 볼륨의 글꼴만 매핑합니다.
                // 변경될 수 있는 사용자 파일은 이 경로로 전달하지 않습니다.
                if let Ok(bytes) = unsafe { memmap2::Mmap::map(&file) } {
                    return Some(Self::Mapped(bytes));
                }
            }
            std::fs::read(path).ok().map(Self::Owned)
        })
    }

    fn data(&'static self) -> FontData {
        FontData::from_static(match self {
            #[cfg(target_os = "macos")]
            Self::Mapped(bytes) => bytes,
            Self::Owned(bytes) => bytes,
        })
    }
}

static KOREAN: LazyLock<Option<FontBytes>> = LazyLock::new(|| {
    FontBytes::load(&[
        "/System/Library/Fonts/Supplemental/AppleGothic.ttf",
        "C:/Windows/Fonts/malgun.ttf",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ])
});
static UI: LazyLock<Option<FontBytes>> = LazyLock::new(|| {
    FontBytes::load(&[
        "/System/Library/Fonts/Helvetica.ttc",
        "C:/Windows/Fonts/segoeui.ttf",
    ])
});
static CODE: LazyLock<Option<FontBytes>> = LazyLock::new(|| {
    FontBytes::load(&[
        "/System/Library/Fonts/Menlo.ttc",
        "C:/Windows/Fonts/consola.ttf",
    ])
});

pub(super) fn definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    if let Some(data) = KOREAN.as_ref() {
        fonts.font_data.insert("ko".into(), data.data().into());
        for family in fonts.families.values_mut() {
            family.push("ko".into())
        }
    }
    for (family, face) in [
        (FontFamily::Proportional, &UI),
        (FontFamily::Monospace, &CODE),
    ] {
        if let Some(data) = face.as_ref() {
            let key = format!("system-{family:?}");
            fonts.font_data.insert(key.clone(), data.data().into());
            fonts.families.entry(family).or_default().insert(0, key);
        }
    }
    fonts
}

#[cfg(test)]
#[test]
fn system_fonts_share_their_backing_across_contexts() {
    let first = definitions();
    let second = definitions();
    for (name, data) in &first.font_data {
        if name == "ko" || name.starts_with("system-") {
            assert!(matches!(data.font, std::borrow::Cow::Borrowed(_)));
            assert_eq!(data.font.as_ptr(), second.font_data[name].font.as_ptr());
        }
    }
}
