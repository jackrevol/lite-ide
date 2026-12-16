use crate::{
    codex,
    jobs::{command, output},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const RELEASES: &str = "https://github.com/jackrevol/lite-ide/releases/download";
fn version(s: &str) -> Result<[u32; 3]> {
    let parts = s
        .split('.')
        .map(|p| {
            ensure!(
                !p.is_empty()
                    && p.bytes().all(|b| b.is_ascii_digit())
                    && (p == "0" || !p.starts_with('0')),
                "올바른 버전이 아닙니다."
            );
            Ok(p.parse::<u32>()?)
        })
        .collect::<Result<Vec<_>>>()?;
    parts
        .try_into()
        .map_err(|_| anyhow::anyhow!("버전 형식 오류"))
}
fn curl(url: &str, seconds: &str) -> std::process::Command {
    let mut cmd = command(if cfg!(windows) {
        "curl.exe"
    } else {
        "/usr/bin/curl"
    });
    cmd.args([
        "-q",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "5",
        "--max-time",
        seconds,
        "--user-agent",
        "lite-ide",
        url,
    ]);
    cmd
}
pub fn latest() -> Result<Option<String>> {
    let value: Value = serde_json::from_str(&output(&mut curl(
        "https://api.github.com/repos/jackrevol/lite-ide/releases/latest",
        "15",
    ))?)?;
    let v = value["tag_name"]
        .as_str()
        .and_then(|v| v.strip_prefix('v'))
        .context("새 버전 정보가 없습니다.")?;
    if version(v)? <= version(env!("CARGO_PKG_VERSION"))? {
        return Ok(None);
    }
    let name = filename(v)?;
    for expected in [&name, "SHA256SUMS.txt"] {
        ensure!(
            value["assets"]
                .as_array()
                .is_some_and(|a| a.iter().any(|item| item["name"] == expected)),
            "설치 파일이 준비되지 않았습니다."
        );
    }
    Ok(Some(v.into()))
}
fn filename(v: &str) -> Result<String> {
    let suffix = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "win-x64.exe",
        ("macos", "aarch64") => "mac-arm64.dmg",
        _ => bail!("이 기기용 업데이트는 제공되지 않습니다."),
    };
    Ok(format!("Lite-IDE-{v}-{suffix}"))
}
fn checksum(path: &Path, hash: &str) -> Result<()> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut hasher)?;
    ensure!(
        format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(hash),
        "설치 파일 SHA-256 검증 실패"
    );
    Ok(())
}

pub struct Ready {
    pub go: PathBuf,
}
pub fn prepare(dir: PathBuf, v: String, cancel: Arc<AtomicBool>) -> Result<Ready> {
    ensure!(
        version(&v)? > version(env!("CARGO_PKG_VERSION"))?,
        "최신 버전입니다."
    );
    let name = filename(&v)?;
    let url = format!("{RELEASES}/v{v}");
    fs::create_dir_all(&dir)?;
    let tmp = tempfile::Builder::new()
        .prefix("install-")
        .tempdir_in(&dir)?;
    let path = tmp.path().join(&name);
    let sums = output(&mut curl(&format!("{url}/SHA256SUMS.txt"), "20"))?;
    let hash = sums
        .lines()
        .find_map(|line| {
            line.split_once("  ")
                .filter(|(_, n)| *n == name)
                .map(|(h, _)| h)
        })
        .context("검증 정보 누락")?;
    let mut download = curl(&format!("{url}/{name}"), "180")
        .arg("--output")
        .arg(&path)
        .spawn()?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = download.kill();
            let _ = download.wait();
            bail!("다운로드를 취소했습니다.")
        }
        if let Some(status) = download.try_wait()? {
            ensure!(status.success(), "설치 파일 다운로드 실패");
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    checksum(&path, hash)?;
    ensure!(!cancel.load(Ordering::Relaxed), "다운로드를 취소했습니다.");
    let exe = std::env::current_exe()?;
    let ready = tmp.path().join("ready");
    let failure = dir.join("last-install-error.txt");
    let pid = std::process::id().to_string();
    #[cfg(target_os = "macos")]
    let (mut cmd, staging) = {
        let target = exe
            .ancestors()
            .nth(3)
            .filter(|p| p.extension().is_some_and(|v| v == "app"))
            .context("개발 모드에서 설치를 실행할 수 없습니다.")?;
        check_bundle(target, env!("CARGO_PKG_VERSION"))?;
        let staging = tempfile::Builder::new()
            .prefix(".lite-ide-update-")
            .tempdir_in(target.parent().unwrap())?;
        unpack(&path, &v, staging.path(), tmp.path())?;
        let script = tmp.path().join("install.sh");
        fs::write(&script, include_str!("../installer/install.sh"))?;
        let mut cmd = command("/bin/sh");
        cmd.arg(script)
            .arg(&pid)
            .arg(staging.path())
            .arg(target)
            .arg(&ready)
            .arg(&failure)
            .arg("1");
        (cmd, staging)
    };
    #[cfg(windows)]
    let mut cmd = {
        ensure!(
            exe.file_name().is_some_and(|s| s == "Lite IDE.exe"),
            "개발 모드에서는 설치를 실행할 수 없습니다."
        );
        let script = tmp.path().join("install.ps1");
        fs::write(&script, include_str!("../installer/install.ps1"))?;
        let mut cmd = command("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .args(["-AppProcessId", &pid, "-Installer"])
        .arg(path)
        .args(["-ExpectedHash", hash, "-Ready"])
        .arg(&ready)
        .arg("-Failure")
        .arg(failure)
        .arg("-AppExecutable")
        .arg(exe);
        cmd
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let until = Instant::now() + Duration::from_secs(8);
    while !ready.exists() {
        if Instant::now() > until || child.try_wait()?.is_some() || cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("설치 도우미가 준비되지 않았습니다.")
        }
        thread::sleep(Duration::from_millis(50));
    }
    #[cfg(target_os = "macos")]
    let _ = staging.keep();
    let _ = tmp.keep();
    Ok(Ready {
        go: ready.with_extension("go"),
    })
}
#[cfg(target_os = "macos")]
fn check_bundle(app: &Path, v: &str) -> Result<()> {
    for (key, expected) in [
        ("CFBundleIdentifier", "dev.jackrevol.liteide"),
        ("CFBundleShortVersionString", v),
    ] {
        let value = output(
            command("/usr/bin/plutil")
                .args(["-extract", key, "raw"])
                .arg(app.join("Contents/Info.plist")),
        )?;
        ensure!(value == expected, "앱 정보가 일치하지 않습니다.");
    }
    output(
        command("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(app),
    )?;
    Ok(())
}
#[cfg(target_os = "macos")]
fn unpack(path: &Path, v: &str, staging: &Path, dir: &Path) -> Result<()> {
    let mount = dir.join("volume");
    fs::create_dir(&mount)?;
    output(
        command("/usr/bin/hdiutil")
            .args([
                "attach",
                "-readonly",
                "-nobrowse",
                "-noautoopen",
                "-mountpoint",
            ])
            .arg(&mount)
            .arg(path),
    )?;
    let result = (|| -> Result<()> {
        let app = mount.join("Lite IDE.app");
        ensure!(
            app.canonicalize()? == mount.canonicalize()?.join("Lite IDE.app"),
            "설치 경로 오류"
        );
        check_bundle(&app, v)?;
        let dest = staging.join("Lite IDE.app");
        output(command("/usr/bin/ditto").arg(app).arg(&dest))?;
        check_bundle(&dest, v)
    })();
    output(command("/usr/bin/hdiutil").arg("detach").arg(mount))?;
    result
}
pub fn cli() -> Result<()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap();
    update_cli(&codex::executable(), |url| {
        Ok(serde_json::from_str(&output(&mut curl(url, "5"))?)?)
    })
}

fn update_cli(binary: &Path, metadata: impl FnOnce(&str) -> Result<Value>) -> Result<()> {
    let current = output(codex::command(binary).arg("--version"))?;
    let current = version(
        current
            .split_whitespace()
            .nth(1)
            .context("Codex 버전 확인 실패")?,
    )?;
    let path = binary.canonicalize().unwrap_or_else(|_| binary.to_owned());
    // npm과 Homebrew 게시 시점이 다르므로 실제로 설치 가능한 버전과 비교합니다.
    let registry =
        if cfg!(target_os = "macos") && path.ancestors().any(|p| p.ends_with("Caskroom/codex")) {
            "https://formulae.brew.sh/api/cask/codex.json"
        } else {
            "https://registry.npmjs.org/@openai/codex/latest"
        };
    let data = metadata(registry)?;
    if current >= version(data["version"].as_str().unwrap_or(""))? {
        return Ok(());
    }
    let mut cmd = if let Some(root) = path
        .ancestors()
        .find(|p| p.ends_with("@openai/codex") && p.join("bin/codex.js").is_file())
    {
        let mut cmd = codex::command(Path::new("node"));
        cmd.arg(root.join("bin/codex.js"));
        cmd
    } else {
        codex::command(binary)
    };
    // 설치 출력이 많아도 파이프가 차서 대기하지 않도록 임시 파일에 받습니다.
    let mut stderr = tempfile::tempfile()?;
    let mut child = cmd
        .env("CODEX_NON_INTERACTIVE", "1")
        .env("CI", "1")
        .arg("update")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr.try_clone()?)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(exit) = child.try_wait()? {
            if !exit.success() {
                let start = stderr.metadata()?.len().saturating_sub(2048);
                stderr.seek(SeekFrom::Start(start))?;
                let mut tail = Vec::new();
                stderr.take(2048).read_to_end(&mut tail)?;
                let message = String::from_utf8_lossy(&tail);
                let reason = message.trim().lines().last().unwrap_or_default();
                bail!(
                    "Codex 업데이트 실패 ({exit}) {}",
                    reason.chars().take(240).collect::<String>()
                )
            }
            return Ok(());
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Codex 업데이트 시간 초과")
        }
        thread::sleep(Duration::from_millis(100));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn codex_update_uses_install_source_and_gui_path() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir()?;
        let cask = dir.path().join("Caskroom/codex/0.177.4/bin/codex");
        let binary = dir.path().join("codex");
        let marker = dir.path().join("updated");
        fs::create_dir_all(cask.parent().unwrap())?;
        fs::write(
            &cask,
            r#"#!/bin/sh
set -eu
case "$PATH" in
    */opt/homebrew/bin:/usr/local/bin) ;;
    *) echo "missing brew path" >&2; exit 1 ;;
esac
if [ "$1" = "--version" ]; then
    echo "codex-cli 0.177.4"
    exit 0
fi
test "$1" = update
test "$CODEX_NON_INTERACTIVE" = 1
touch "$(dirname "$0")/updated"
"#,
        )?;
        fs::set_permissions(&cask, fs::Permissions::from_mode(0o755))?;
        symlink(&cask, &binary)?;
        for latest in ["0.177.4", "0.178.0"] {
            update_cli(&binary, |url| {
                assert_eq!(url, "https://formulae.brew.sh/api/cask/codex.json");
                Ok(serde_json::json!({"version": latest}))
            })?;
            assert_eq!(marker.exists(), latest == "0.178.0");
        }

        let standalone = dir.path().join("standalone");
        fs::write(
            &standalone,
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "codex-cli 0.177.4"; exit 0; fi
echo "installation failed" >&2
exit 1
"#,
        )?;
        fs::set_permissions(&standalone, fs::Permissions::from_mode(0o755))?;
        let error = update_cli(&standalone, |url| {
            assert_eq!(url, "https://registry.npmjs.org/@openai/codex/latest");
            Ok(serde_json::json!({"version": "0.178.0"}))
        })
        .unwrap_err();
        assert!(error.to_string().contains("installation failed"));
        Ok(())
    }

    #[test]
    fn strict_versions_and_hashes() -> Result<()> {
        assert!(version("0.20.0")? > version("0.9.8")?);
        for v in ["1.2.3-beta", "../x", "1.02.3", "1.2"] {
            assert!(version(v).is_err());
        }
        let tmp = tempfile::NamedTempFile::new()?;
        fs::write(tmp.path(), "abc")?;
        checksum(
            tmp.path(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )?;
        fs::write(tmp.path(), "other")?;
        assert!(
            checksum(
                tmp.path(),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            )
            .is_err()
        );
        Ok(())
    }
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "패키징한 DMG가 필요합니다."]
    fn local_install_image() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let staging = tempfile::tempdir()?;
        let version = env!("CARGO_PKG_VERSION");
        unpack(
            &Path::new("../release").join(filename(version)?),
            version,
            staging.path(),
            tmp.path(),
        )
    }
}
