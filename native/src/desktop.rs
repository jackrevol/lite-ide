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
