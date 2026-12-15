use crate::{jobs::command, storage::Preferences};
use anyhow::{Result, ensure};
use std::{path::Path, thread, time::Duration};

pub fn sound(settings: &Preferences) {
    let s = settings.clone();
    thread::spawn(move || {
        if let Err(e) = play(&s) {
            eprintln!("알림음 재생 실패 {e}");
        }
    });
}
fn play(s: &Preferences) -> Result<()> {
    use rodio::{Decoder, OutputStreamBuilder, Sink, Source, source::SineWave};
    let stream = OutputStreamBuilder::open_default_stream()?;
    let sink = Sink::connect_new(stream.mixer());
    sink.set_volume(f32::from(s.volume.min(100)) / 100.);
    if s.sound == "custom" {
        let file = std::fs::File::open(&s.custom)?;
        ensure!(
            file.metadata()?.len() <= 10 * 1024 * 1024,
            "사용자 알림음은 10MB 이하로 지정해 주세요."
        );
        sink.append(Decoder::try_from(file)?.take_duration(Duration::from_secs(5)));
    } else {
        let tones = match s.sound.as_str() {
            "bell" => [988., 784.],
            "pulse" => [440., 440.],
            "glass" => [1318., 1568.],
            "gentle" => [392., 494.],
            _ => [660., 880.],
        };
        for hz in tones {
            sink.append(
                SineWave::new(hz)
                    .take_duration(Duration::from_millis(170))
                    .fade_in(Duration::from_millis(12))
                    .amplify(0.15),
            );
        }
    }
    sink.sleep_until_end();
    Ok(())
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

pub fn open(root: &Path, target: &str, reveal: bool) -> Result<()> {
    let mut file = None;
    let value = if target.starts_with("https://") || target.starts_with("http://") {
        let url = url::Url::parse(target)?;
        ensure!(
            url.host().is_some() && url.username().is_empty() && url.password().is_none(),
            "링크를 확인해 주세요."
        );
        url.to_string()
    } else {
        let path = if target.starts_with("file:") {
            let url = url::Url::parse(target)?;
            ensure!(url.host().is_none(), "원격 파일 링크는 열 수 없습니다.");
            url.to_file_path()
                .map_err(|_| anyhow::anyhow!("파일 경로 오류"))?
        } else {
            root.join(target)
        };
        let p = path.canonicalize()?;
        ensure!(
            p.starts_with(root.canonicalize()?),
            "작업 폴더 밖의 파일은 열 수 없습니다."
        );
        if !reveal {
            let ext = p
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            ensure!(
                p.is_file()
                    && matches!(
                        ext.as_str(),
                        "md" | "txt"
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
                    ),
                "지원하지 않는 파일 형식입니다."
            );
        }
        let value = crate::git::cli_path(&p)?.to_string();
        file = Some(p);
        value
    };
    #[cfg(target_os = "macos")]
    {
        let mut cmd = command("open");
        if reveal && file.is_some() {
            cmd.arg("-R");
        }
        crate::jobs::output(cmd.arg(&value))?;
    }
    #[cfg(windows)]
    {
        if reveal && file.is_some() {
            command("explorer.exe")
                .arg(format!("/select,{value}"))
                .spawn()?;
        } else {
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
