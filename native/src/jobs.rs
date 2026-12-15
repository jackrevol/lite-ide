use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
pub struct Job<T>(Receiver<Result<T>>);
impl<T: Send + 'static> Job<T> {
    pub fn run(ctx: &egui::Context, f: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(f());
            wake.request_repaint();
        });
        Self(rx)
    }
    pub fn wait(self) -> Result<T> {
        self.0.recv().context("백그라운드 작업이 종료되었습니다.")?
    }
    pub fn poll(&self) -> Option<Result<T>> {
        match self.0.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err(anyhow::anyhow!("백그라운드 작업이 종료되었습니다."))),
        }
    }
}
pub fn command(name: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}
pub fn output(cmd: &mut Command) -> Result<String> {
    let data = cmd.stdin(Stdio::null()).output()?;
    ensure!(
        data.status.success(),
        "{}",
        String::from_utf8_lossy(&data.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&data.stdout).trim().to_owned())
}
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub start: u64,
    pub label: String,
    pub depth: usize,
}
pub fn processes(roots: &[u32]) -> Vec<Process> {
    process_tree(roots, true)
}

fn process_tree(roots: &[u32], labels: bool) -> Vec<Process> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        if labels {
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always)
        } else {
            ProcessRefreshKind::nothing()
        },
    );
    let mut rows = vec![];
    for (pid, p) in sys.processes() {
        let mut cursor = *pid;
        for depth in 0..128 {
            if roots.contains(&cursor.as_u32()) {
                let label = if labels {
                    let name = p
                        .cmd()
                        .iter()
                        .map(|s| s.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(" ");
                    format!(
                        "{}  {}",
                        p.status(),
                        if name.is_empty() {
                            p.name().to_string_lossy().to_string()
                        } else {
                            name
                        }
                    )
                } else {
                    String::new()
                };
                rows.push(Process {
                    pid: pid.as_u32(),
                    parent: p.parent().map_or(0, Pid::as_u32),
                    start: p.start_time(),
                    depth,
                    label,
                });
                break;
            }
            let Some(next) = sys.process(cursor).and_then(|p| p.parent()) else {
                break;
            };
            cursor = next
        }
    }
    rows.sort_by_key(|r| (r.depth, r.pid));
    rows
}
pub fn stop(roots: &[u32], item: &Process) -> Result<()> {
    ensure!(
        processes(roots)
            .iter()
            .any(|p| p.pid == item.pid && p.start == item.start && p.parent == item.parent),
        "프로세스가 종료되었거나 변경되었습니다."
    );
    kill_verified(process_tree(&[item.pid], false));
    Ok(())
}

// Called only for child handles still held by this IDE. Snapshot descendants
// before killing the PTY, since an orphan may immediately acquire a new parent.
pub fn terminate_terminals(roots: &[u32]) {
    if roots.is_empty() {
        return;
    }
    let targets = process_tree(roots, false);
    if targets
        .iter()
        .any(|p| p.depth == 0 && p.parent != std::process::id())
    {
        return;
    }
    kill_verified(targets);
}

fn kill_verified(targets: Vec<Process>) {
    let mut sys = System::new();
    for p in targets.into_iter().rev() {
        let id = Pid::from_u32(p.pid);
        sys.refresh_processes(ProcessesToUpdate::Some(&[id]), true);
        if let Some(proc) = sys.process(id)
            && proc.start_time() == p.start
            && proc.parent().map_or(0, Pid::as_u32) == p.parent
        {
            proc.kill();
        }
    }
}
pub struct Startup {
    child: Child,
    rx: Receiver<Vec<u8>>,
    pub log: String,
    pub status: Option<i32>,
}
#[cfg(windows)]
fn bash() -> Result<std::path::PathBuf> {
    let mut dirs = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute() && p.join("git.exe").is_file())
        .flat_map(|p| [p.join(".."), p.join("../..")])
        .collect::<Vec<_>>();
    for key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(dir) = std::env::var_os(key) {
            dirs.push(std::path::PathBuf::from(dir).join("Git"));
        }
    }
    dirs.into_iter()
        .map(|p| p.join("bin/bash.exe"))
        .find(|p| p.is_file())
        .context("Git Bash가 필요합니다.")
}
pub fn validate(file: &str) -> Result<()> {
    let path = file.replace('\\', "/");
    ensure!(
        !path.starts_with('/')
            && !path.contains(':')
            && !path.split('/').any(|x| x == "..")
            && !path.chars().any(char::is_control)
            && (path.ends_with(".sh") || cfg!(windows) && path.ends_with(".ps1")),
        "현재 저장소 안의 .sh 또는 Windows .ps1 상대 경로를 지정해 주세요."
    );
    Ok(())
}
impl Startup {
    pub fn run(project: &Path, root: &Path, file: &str, ctx: &egui::Context) -> Result<Self> {
        validate(file)?;
        let path = root
            .join(file.replace('\\', "/"))
            .canonicalize()
            .context("초기화 파일이 없습니다.")?;
        ensure!(
            path.is_file() && path.starts_with(root.canonicalize()?),
            "Worktree 안의 초기화 스크립트만 실행할 수 있습니다."
        );
        let norm = |path: &Path| -> Result<String> {
            let s = crate::git::cli_path(path)?;
            Ok(if cfg!(windows) && file.ends_with(".sh") {
                s.replace('\\', "/")
            } else {
                s.into()
            })
        };
        #[cfg(windows)]
        let mut cmd = if file.ends_with(".ps1") {
            let mut cmd = command("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-File", &norm(&path)?]);
            cmd
        } else {
            let mut cmd = command(bash()?);
            cmd.args(["--noprofile", "--norc", "-e", &norm(&path)?]);
            cmd
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut cmd = command(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()));
            cmd.args(["-l", "-e", &norm(&path)?]);
            cmd
        };
        let mut child = cmd
            .current_dir(root)
            .env("SUPERSET_ROOT_PATH", norm(project)?)
            .env("SUPERSET_WORKSPACE_PATH", norm(root)?)
            .env(
                "SUPERSET_WORKSPACE_NAME",
                root.file_name().unwrap_or_default(),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (tx, rx) = mpsc::sync_channel(128);
        let pipes: [Box<dyn Read + Send>; 2] = [
            Box::new(child.stdout.take().unwrap()),
            Box::new(child.stderr.take().unwrap()),
        ];
        for mut pipe in pipes {
            let wake = ctx.clone();
            let tx = tx.clone();
            thread::spawn(move || {
                let mut buf = [0; 4096];
                while let Ok(n) = pipe.read(&mut buf) {
                    if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                    wake.request_repaint();
                }
                wake.request_repaint();
            });
        }
        Ok(Self {
            child,
            rx,
            log: String::new(),
            status: None,
        })
    }
    pub fn poll(&mut self) -> Result<()> {
        for data in self.rx.try_iter().take(128) {
            self.log.push_str(&String::from_utf8_lossy(&data));
        }
        if self.log.len() > 500000 {
            self.log
                .drain(..self.log.ceil_char_boundary(self.log.len() - 500000));
        }
        if self.status.is_none()
            && let Some(exit) = self.child.try_wait()?
        {
            self.status = Some(exit.code().unwrap_or(-1));
        }
        Ok(())
    }
    pub fn stop(&mut self) {
        if self.status.is_none() && matches!(self.child.try_wait(), Ok(None)) {
            let id = self.child.id();
            if let Some(root) = processes(&[id]).first() {
                let _ = stop(&[id], root);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.status = Some(-1)
        }
    }
}
impl Drop for Startup {
    fn drop(&mut self) {
        self.stop()
    }
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn startup_scoped_success_failure_and_stop() -> Result<()> {
        let d = tempfile::tempdir()?;
        let p = d.path();
        assert!(validate("../outside.sh").is_err());
        std::os::unix::fs::symlink("/bin/sh", p.join("link.sh"))?;
        let ctx = egui::Context::default();
        assert!(Startup::run(p, p, "link.sh", &ctx).is_err());
        for code in [0, 9] {
            std::fs::write(
                p.join("run.sh"),
                format!("echo $SUPERSET_WORKSPACE_NAME\nexit {code}"),
            )?;
            let mut run = Startup::run(p, p, "run.sh", &ctx)?;
            for _ in 0..200 {
                run.poll()?;
                if run.status.is_some() && !run.log.is_empty() {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(run.status, Some(code));
            assert!(run.log.contains(p.file_name().unwrap().to_str().unwrap()));
        }
        std::fs::write(p.join("run.sh"), "sleep 30")?;
        let mut run = Startup::run(p, p, "run.sh", &ctx)?;
        run.stop();
        assert_eq!(run.status, Some(-1));
        Ok(())
    }
}
