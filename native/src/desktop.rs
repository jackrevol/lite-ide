use crate::{jobs::command, storage::Preferences};
use anyhow::{Result, ensure};
use std::{path::Path, thread};

pub fn sound(settings: &Preferences) {
    let s = settings.clone();
    thread::spawn(move || {
        if let Err(e) = play(&s) {
            eprintln!("알림음 재생 실패 {e}");
        }
    });
}
const RATE: u32 = 22050;
fn builtin_sound(sound: &str) -> Vec<i16> {
    let notes: &[f64] = match sound {
        "bell" => &[784.],
        "glass" => &[1175., 1568.],
        "pulse" => &[523., 523., 784.],
        "gentle" => &[440., 554., 659.],
        _ => &[659., 880.],
    };
    let samples = (f64::from(RATE) * (notes.len() as f64 * 0.18 + 0.18)).floor() as usize;
    (0..samples)
        .map(|i| {
            let time = i as f64 / f64::from(RATE);
            let sum = notes
                .iter()
                .enumerate()
                .map(|(n, hz)| {
                    let elapsed = time - n as f64 * 0.18;
                    if elapsed < 0. {
                        0.
                    } else {
                        (std::f64::consts::TAU * hz * elapsed).sin()
                            * (elapsed / 0.008).min(1.)
                            * (-elapsed * 12.).exp()
                    }
                })
                .sum::<f64>();
            ((sum * 0.28).clamp(-1., 1.) * 32767. + 0.5).floor() as i16
        })
        .collect()
}
fn play(s: &Preferences) -> Result<()> {
    use rodio::{Decoder, OutputStreamBuilder, Sink, buffer::SamplesBuffer};
    let stream = OutputStreamBuilder::open_default_stream()?;
    let sink = Sink::connect_new(stream.mixer());
    sink.set_volume(f32::from(s.volume.min(100)) / 100.);
    let custom = || -> Result<_> {
        let file = std::fs::File::open(&s.custom)?;
        ensure!(
            file.metadata()?.len() <= 10 * 1024 * 1024,
            "사용자 알림음은 10MB 이하로 지정해 주세요."
        );
        Ok(Decoder::try_from(file)?)
    };
    if s.sound == "custom"
        && let Ok(source) = custom()
    {
        sink.append(source);
    } else {
        let pcm = builtin_sound(&s.sound)
            .into_iter()
            .map(|n| f32::from(n) / 32768.)
            .collect::<Vec<_>>();
        sink.append(SamplesBuffer::new(1, RATE, pcm));
    }
    sink.sleep_until_end();
    Ok(())
}

#[cfg(test)]
#[test]
fn builtin_pcm_matches_electron() {
    use sha2::{Digest, Sha256};
    // src/main/notification-service.ts의 builtinSound가 생성한 WAV에서 헤더를 뺀 PCM입니다.
    for (name, sha) in [
        (
            "chime",
            "2c8eb53463e629b690c2798ad74c2513aa4aff097173383c5af8693fc9b84c22",
        ),
        (
            "bell",
            "120b9caf97d96e80357282599b6aceff2df8a0b749fba0f14fa59c15ecb04327",
        ),
        (
            "glass",
            "4f9cd5f2ebb890b8274f0b335305d5df659e7e982e64bbd7408ee9b5b35a6e0f",
        ),
        (
            "pulse",
            "a909f8adb16e1646fe4d1127465511f9eee6116ef7e28107b53873bcc6f45bba",
        ),
        (
            "gentle",
            "80d376f4780d6a55d035d8aa6efca63032a1a9e068fafe3324aeec8f00496516",
        ),
    ] {
        let pcm = builtin_sound(name)
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(format!("{:x}", Sha256::digest(pcm)), sha, "{name}");
    }
    assert_eq!(builtin_sound("custom"), builtin_sound("chime"));
}
pub fn notify(
    settings: &Preferences,
    title: String,
    kind: &'static str,
    clicked: impl Fn() + Send + 'static,
) {
    if !settings.enabled {
        return;
    }
    if settings.sound_enabled {
        sound(settings);
    }
    thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            use mac_notification_sys::{
                Notification, NotificationResponse, send_notification, set_application,
            };
            let _ = set_application("dev.jackrevol.liteide");
            let mut options = Notification::new();
            options.wait_for_click(true);
            if let Ok(NotificationResponse::Click | NotificationResponse::ActionButton(_)) =
                send_notification(&title, None, kind, Some(&options))
            {
                clicked();
            }
        }
        #[cfg(windows)]
        {
            use winrt_toast::{Toast, ToastManager};
            let id = "dev.jackrevol.liteide.native";
            let _ = winrt_toast::register(id, "Lite IDE", None);
            let mut toast = Toast::new();
            toast.text1(title).text2(kind);
            let _ = ToastManager::new(id).show_with_callbacks(
                &toast,
                Some(Box::new(move |_| clicked())),
                None,
                None,
            );
        }
    });
}

#[derive(Default)]
pub struct Awake {
    active: bool,
    #[cfg(target_os = "macos")]
    process: Option<std::process::Child>,
}
impl Awake {
    pub fn update(&mut self, active: bool) {
        if active == self.active {
            return;
        }
        self.active = active;
        #[cfg(target_os = "macos")]
        if active {
            self.process = command("/usr/bin/caffeinate")
                .args(["-di", "-w", &std::process::id().to_string()])
                .spawn()
                .ok();
        } else if let Some(mut proc) = self.process.take() {
            let _ = proc.kill();
            let _ = proc.wait();
        }
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn SetThreadExecutionState(state: u32) -> u32;
            }
            // 이벤트 스레드에서 설정하고 같은 스레드에서 해제합니다.
            unsafe {
                SetThreadExecutionState(if active { 0x80000003 } else { 0x80000000 });
            }
        }
    }
}
impl Drop for Awake {
    fn drop(&mut self) {
        self.update(false)
    }
}

#[derive(Debug, PartialEq)]
enum OpenMode {
    Default,
    Folder,
    Reveal,
    Text,
}

fn is_document(path: &Path) -> bool {
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "md" | "txt"
            | "html"
            | "htm"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "json"
            | "csv"
            | "xlsx"
            | "docx"
            | "pptx"
            | "rs"
            | "js"
            | "ts"
            | "tsx"
            | "css"
            | "java"
            | "py"
            | "yaml"
            | "yml"
            | "log"
            | "toml"
    )
}

// 변경 목록과 폴더 메뉴는 작업 폴더 범위를 유지합니다.
pub fn open(root: &Path, target: &str, reveal: bool) -> Result<()> {
    let (path, mode) = worktree_target(root, target, reveal)?;
    launch(crate::git::cli_path(&path)?, mode)
}

fn worktree_target(
    root: &Path,
    target: &str,
    reveal: bool,
) -> Result<(std::path::PathBuf, OpenMode)> {
    let path = root.join(target).canonicalize()?;
    ensure!(
        path.starts_with(root.canonicalize()?),
        "작업 폴더 밖의 경로입니다."
    );
    let mode = if reveal {
        OpenMode::Reveal
    } else {
        ensure!(
            path.is_file() && is_document(&path),
            "지원하지 않는 파일 형식입니다."
        );
        OpenMode::Default
    };
    Ok((path, mode))
}

fn check_local(path: &Path) -> Result<()> {
    let text = crate::git::cli_path(path)?;
    ensure!(
        !text.starts_with("//") && !text.starts_with(r"\\") && !text.chars().any(char::is_control),
        "로컬 파일 링크만 열 수 있습니다."
    );
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        ensure!(
            matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
                && !text[2..].contains(':'),
            "로컬 파일 링크만 열 수 있습니다."
        );
    }
    Ok(())
}

fn terminal_file(root: &Path, target: &str) -> Result<(std::path::PathBuf, OpenMode)> {
    ensure!(
        !target.is_empty() && !target.chars().any(char::is_control),
        "잘못된 파일 경로입니다."
    );
    let path = if target.starts_with("file:") {
        let url = url::Url::parse(target)?;
        ensure!(url.host().is_none(), "원격 파일 링크는 열 수 없습니다.");
        url.to_file_path()
            .map_err(|_| anyhow::anyhow!("파일 경로 오류"))?
    } else if let Ok(rest) = Path::new(target).strip_prefix("~") {
        std::env::home_dir()
            .ok_or_else(|| anyhow::anyhow!("홈 폴더를 찾을 수 없습니다."))?
            .join(rest)
    } else {
        root.join(target)
    };
    check_local(&path)?;
    // 심볼릭 링크가 가리키는 실제 파일도 검사한 뒤 그 경로로 엽니다.
    let original = path;
    let path = original.canonicalize()?;
    check_local(&path)?;
    let inside = path.starts_with(root.canonicalize()?);
    let info = path.metadata()?;
    let ext = path.extension().unwrap_or_default().to_ascii_lowercase();
    let ext = ext.to_str().unwrap_or_default();
    if inside && info.is_dir() {
        // macOS 앱 번들은 실행을 피하고 위치만 표시합니다.
        let mode = if ext == "app" {
            OpenMode::Reveal
        } else {
            OpenMode::Folder
        };
        return Ok((path, mode));
    }
    ensure!(info.is_file(), "일반 파일이나 작업 폴더만 열 수 있습니다.");
    let document = is_document(&path);
    ensure!(
        document == is_document(&original),
        "지원하지 않는 파일 형식입니다."
    );
    let mode = if document {
        // 외부 스크립트는 파일 연결 설정에 따라 실행될 수 있으므로 텍스트로 엽니다.
        if !inside && matches!(ext, "js" | "py") {
            OpenMode::Text
        } else {
            OpenMode::Default
        }
    } else {
        ensure!(inside, "지원하지 않는 파일 형식입니다.");
        // 설정 파일은 텍스트로 열고 알 수 없는 형식은 위치만 표시합니다.
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match ext {
            "exe" | "com" | "bat" | "cmd" | "lnk" | "msi" => {
                anyhow::bail!("지원하지 않는 파일 형식입니다.")
            }
            "" | "env" | "ini" | "conf" | "cfg" | "properties" | "lock" => OpenMode::Text,
            _ if name.starts_with(".env.") => OpenMode::Text,
            _ => OpenMode::Reveal,
        }
    };
    Ok((path, mode))
}

pub fn is_terminal_path(root: &Path, target: &str) -> bool {
    is_document(Path::new(target)) || terminal_file(root, target).is_ok()
}

pub fn open_link(root: &Path, target: &str) -> Result<()> {
    if target.starts_with("https://") || target.starts_with("http://") {
        let url = url::Url::parse(target)?;
        ensure!(
            url.host().is_some() && url.username().is_empty() && url.password().is_none(),
            "링크를 확인해 주세요."
        );
        return launch(url.as_str(), OpenMode::Default);
    }
    let (path, mode) = terminal_file(root, target)?;
    launch(crate::git::cli_path(&path)?, mode)
}

fn launch(value: &str, mode: OpenMode) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = command("open");
        match mode {
            OpenMode::Folder => {
                cmd.args(["-a", "Finder"]);
            }
            OpenMode::Reveal => {
                cmd.arg("-R");
            }
            OpenMode::Text => {
                cmd.arg("-t");
            }
            OpenMode::Default => {}
        }
        crate::jobs::output(cmd.arg(value))?;
    }
    #[cfg(windows)]
    match mode {
        OpenMode::Folder => {
            command("explorer.exe").arg(value).spawn()?;
        }
        OpenMode::Reveal => {
            command("explorer.exe")
                .arg(format!("/select,{value}"))
                .spawn()?;
        }
        OpenMode::Text => {
            command("notepad.exe").arg(value).spawn()?;
        }
        OpenMode::Default => {
            crate::jobs::output(command("powershell.exe").env("LITE_TARGET", value).args([
                "-NoProfile",
                "-Command",
                "Start-Process -FilePath $env:LITE_TARGET",
            ]))?;
        }
    }
    Ok(())
}

pub fn save_sound(dir: &Path, file: &Path) -> Result<std::path::PathBuf> {
    use std::fs;
    let ext = file
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    ensure!(
        matches!(ext.as_str(), "mp3" | "wav" | "ogg")
            && file.is_file()
            && file.metadata()?.len() <= 10 * 1024 * 1024,
        "10MB 이하 WAV, MP3 또는 OGG 파일을 선택해 주세요."
    );
    let sounds = dir.join("native-sounds");
    fs::create_dir_all(&sounds)?;
    let dest = sounds.join(format!("custom.{ext}"));
    if file != dest {
        let mut tmp = tempfile::NamedTempFile::new_in(&sounds)?;
        std::io::copy(&mut fs::File::open(file)?, tmp.as_file_mut())?;
        rodio::Decoder::try_from(tmp.reopen()?)?;
        tmp.persist(&dest)?;
    }
    Ok(dest)
}

#[cfg(test)]
mod link_tests {
    use super::*;
    use std::fs;

    #[test]
    fn ignored_worktree_links_and_html_use_the_expected_app() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        crate::jobs::output(command("git").current_dir(&root).arg("init"))?;
        fs::write(root.join(".gitignore"), "build/\n.env.local\n")?;
        let folder = root.join("build");
        fs::create_dir(&folder)?;
        fs::write(root.join(".env.local"), "MODE=test")?;
        assert_eq!(crate::git::ignored(&root, &root)?.len(), 2);
        for name in ["보고서.HTML", "index.htm"] {
            let page = folder.join(name);
            fs::write(&page, "<html></html>")?;
            assert_eq!(
                worktree_target(&root, &format!("build/{name}"), false)?,
                (page.clone(), OpenMode::Default)
            );
            let uri = url::Url::from_file_path(&page).unwrap();
            for target in [format!("build/{name}"), uri.to_string()] {
                assert_eq!(
                    terminal_file(&root, &target)?,
                    (page.clone(), OpenMode::Default)
                );
            }
        }
        for target in ["build", "build/", folder.to_str().unwrap()] {
            assert_eq!(
                terminal_file(&root, target)?,
                (folder.clone(), OpenMode::Folder)
            );
        }
        assert_eq!(
            terminal_file(&root, ".env.local")?,
            (root.join(".env.local"), OpenMode::Text)
        );
        fs::write(folder.join("data.bin"), [0, 1])?;
        assert_eq!(
            terminal_file(&root, "build/data.bin")?,
            (folder.join("data.bin"), OpenMode::Reveal)
        );
        fs::write(folder.join("run.cmd"), "echo test")?;
        assert!(terminal_file(&root, "build/run.cmd").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("run.cmd", folder.join("fake.html"))?;
            assert!(terminal_file(&root, "build/fake.html").is_err());
        }
        Ok(())
    }

    #[test]
    fn terminal_links_can_open_local_documents_outside_the_worktree() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("worktree");
        fs::create_dir(&root)?;
        let document = tmp.path().join("회의 자료 #1.PDF");
        fs::write(&document, b"test")?;
        let uri = url::Url::from_file_path(&document).unwrap();
        for link in [
            document.to_str().unwrap(),
            "../회의 자료 #1.PDF",
            uri.as_str(),
        ] {
            assert_eq!(
                terminal_file(&root, link)?,
                (document.canonicalize()?, OpenMode::Default)
            );
        }
        let script = tmp.path().join("example.js");
        fs::write(&script, b"test")?;
        assert_eq!(
            terminal_file(&root, "../example.js")?,
            (script.canonicalize()?, OpenMode::Text)
        );
        let inside = root.join("local.txt");
        fs::write(&inside, b"test")?;
        assert_eq!(
            terminal_file(&root, "local.txt")?,
            (inside.canonicalize()?, OpenMode::Default)
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&document, root.join("link.pdf"))?;
            assert_eq!(
                terminal_file(&root, "link.pdf")?,
                (document.canonicalize()?, OpenMode::Default)
            );
        }
        Ok(())
    }

    #[test]
    fn terminal_links_reject_remote_targets_executables_and_external_directories() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("worktree");
        fs::create_dir(&root)?;
        fs::create_dir(tmp.path().join("folder.md"))?;
        let exe = tmp.path().join("test.exe");
        fs::write(&exe, b"test")?;
        for link in [
            "file://server.example/share/report.pdf",
            "../test.exe",
            "../folder.md",
            "../missing.txt",
            "../a\0b.txt",
        ] {
            assert!(terminal_file(&root, link).is_err(), "{link}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(exe, root.join("fake.txt"))?;
            assert!(terminal_file(&root, "fake.txt").is_err());
            std::os::unix::fs::symlink(tmp.path(), root.join("outside"))?;
            assert!(terminal_file(&root, "outside").is_err());
        }
        #[cfg(windows)]
        {
            assert!(check_local(Path::new(r"\\server\share\report.pdf")).is_err());
            assert!(check_local(Path::new(r"C:\temp\file:stream.txt")).is_err());
        }
        Ok(())
    }
}
