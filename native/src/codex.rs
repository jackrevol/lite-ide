pub mod bridge;
pub mod browser;
pub mod quota;
mod status;
pub use status::Status;
pub(crate) mod trust;
use crate::storage::valid_id;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

pub fn executable() -> PathBuf {
    let mut dirs = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect::<Vec<_>>();
    if let Some(home) = std::env::home_dir() {
        dirs.push(home.join(".local/bin"))
    }
    if cfg!(windows) {
        if let Some(base) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(base).join("npm"))
        }
    } else {
        dirs.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
    }
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    for dir in dirs {
        let file = dir.join(name);
        if file.is_file() {
            return file;
        }
        #[cfg(windows)]
        {
            let base = dir.join("node_modules/@openai/codex");
            for vendor in [
                base.join("vendor"),
                base.join("node_modules/@openai/codex-win32-x64/vendor"),
            ] {
                for sub in ["bin", "codex"] {
                    let file = vendor.join("x86_64-pc-windows-msvc").join(sub).join(name);
                    if file.is_file() {
                        return file;
                    }
                }
            }
        }
    }
    PathBuf::from(name)
}

struct Pipes(ChildStdout, ChildStdin);
impl Read for Pipes {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}
impl Write for Pipes {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.1.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.1.flush()
    }
}

// Finder에서 시작한 앱에도 Codex와 하위 프로세스가 사용하는 brew, node 경로를 제공합니다.
#[cfg(target_os = "macos")]
pub fn search_path() -> std::ffi::OsString {
    let mut path = std::env::var_os("PATH").unwrap_or_default();
    if !path.is_empty() {
        path.push(":");
    }
    path.push("/opt/homebrew/bin:/usr/local/bin");
    path
}

pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = crate::jobs::command(program);
    #[cfg(target_os = "macos")]
    cmd.env("PATH", search_path());
    cmd
}

fn server() -> Command {
    let mut cmd = command(&executable());
    cmd.arg("app-server").stderr(Stdio::null());
    cmd
}

// 공유 서버의 소유권은 Codex에 두고 연결에 사용한 프록시만 정리합니다.
fn request<T: Send + 'static>(
    job: impl FnOnce(&mut Client) -> Result<T> + Send + 'static,
) -> Result<T> {
    let mut child = server()
        .arg("proxy")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("Codex 실행 파일을 찾지 못했습니다.")?;
    let pipes = Pipes(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = (|| {
            let (socket, _) = tungstenite::client("ws://localhost/", pipes)
                .map_err(|_| anyhow::anyhow!("Codex 연결 실패"))?;
            let mut client = Client { socket, seq: 0 };
            client.call("initialize",json!({"clientInfo":{"name":"lite_ide","title":"Lite IDE","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}))?;
            client.socket.send(Message::text(
                json!({"method":"initialized","params":{}}).to_string(),
            ))?;
            job(&mut client)
        })();
        let _ = tx.send(result);
    });
    let result = rx.recv_timeout(Duration::from_secs(20));
    let _ = child.kill();
    let _ = child.wait();
    result.context("Codex 응답 시간 초과")?
}

struct Client {
    socket: WebSocket<Pipes>,
    seq: u64,
}
impl Client {
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        self.socket.send(Message::text(
            json!({"id":self.seq,"method":method,"params":params}).to_string(),
        ))?;
        loop {
            let msg = self.socket.read()?;
            if msg.is_close() {
                bail!("Codex 연결이 닫혔습니다.")
            }
            if !msg.is_text() {
                continue;
            }
            let mut data: Value = serde_json::from_str(msg.to_text()?)?;
            if data["id"].as_u64() != Some(self.seq) || data.get("method").is_some() {
                continue;
            }
            if let Some(error) = data["error"]["message"].as_str() {
                bail!("{error}")
            }
            return Ok(data["result"].take());
        }
    }
}
#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub child: bool,
    pub status: Status,
    pub updated: i64,
}

#[derive(Default)]
pub struct Report {
    pub root: PathBuf,
    pub sessions: Vec<Session>,
    pub models: Vec<String>,
    pub efforts: std::collections::HashMap<String, Vec<String>>,
    pub quota: quota::Quota,
    pub error: String,
}

impl Report {
    pub fn can_resume(&self, root: &Path, id: &str) -> bool {
        self.root == root && valid_id(id) && self.sessions.iter().any(|s| !s.child && s.id == id)
    }
}

fn sessions(data: &Value, root: &Path) -> Vec<Session> {
    data["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| session(entry, root))
        .collect()
}

fn session(entry: &Value, root: &Path) -> Option<Session> {
    if entry["ephemeral"] == true || entry["attachedToThreadId"].is_string() {
        return None;
    }
    let id = entry["id"].as_str().filter(|s| valid_id(s))?;
    if Path::new(entry["cwd"].as_str()?).canonicalize().ok()? != root {
        return None;
    }
    let child = entry["parentThreadId"].is_string() || entry["source"]["subAgent"].is_object();
    let status = Status::thread(entry);
    let title = ["name", "agentNickname", "preview"]
        .iter()
        .filter_map(|key| entry[key].as_str())
        .find(|s| !s.trim().is_empty())
        .unwrap_or(id);
    Some(Session {
        id: id.into(),
        title: title
            .lines()
            .next()
            .unwrap_or(id)
            .chars()
            .take(96)
            .collect(),
        child,
        updated: entry["updatedAt"].as_i64().unwrap_or_default(),
        status,
    })
}

fn inspect(root: PathBuf, full: bool, connect: bool) -> Result<Report> {
    if connect {
        let mut daemon = server()
            .args(["daemon", "start"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .context("Codex CLI 경로를 확인해 주세요.")?;
        let start = Instant::now();
        while daemon.try_wait()?.is_none() {
            if start.elapsed() > Duration::from_secs(15) {
                let _ = daemon.kill();
                let _ = daemon.wait();
                bail!("Codex 서버 시작 시간 초과")
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    request(move |client| {
        let mut report = Report {
            root,
            ..Default::default()
        };
        if !report.root.as_os_str().is_empty() {
            let cwd = crate::git::cli_path(&report.root)?;
            let mut params = json!({"cwd":cwd,"sortKey":"updated_at","limit":100});
            let data = client.call("thread/list", params.clone())?;
            report.sessions = sessions(&data, &report.root);
            params["sourceKinds"] = json!(["subAgent", "subAgentThreadSpawn"]);
            if let Ok(data) = client.call("thread/list", params) {
                for child in sessions(&data, &report.root) {
                    if child.child && !report.sessions.iter().any(|s| s.id == child.id) {
                        report.sessions.push(child);
                    }
                }
            }
        }
        report
            .sessions
            .sort_by_key(|s| (!s.status.active(), std::cmp::Reverse(s.updated)));
        if full {
            if let Ok(data) = client.call("model/list", json!({"limit":100})) {
                for m in data["data"].as_array().into_iter().flatten() {
                    if let Some(name) = m["model"].as_str().or(m["id"].as_str())
                        && m["hidden"] != true
                        && !name.starts_with('-')
                    {
                        let efforts = m["supportedReasoningEfforts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v["reasoningEffort"].as_str().map(String::from))
                            .collect::<Vec<_>>();
                        if m["isDefault"] == true {
                            report.efforts.insert(String::new(), efforts.clone());
                        }
                        report.efforts.insert(name.to_owned(), efforts);
                        report.models.push(name.to_owned())
                    }
                }
            }
            match client.call(
                "account/rateLimits/read",
                json!({"excludeResetCreditDetails":false}),
            ) {
                Ok(data) => report.quota = quota::parse(&data),
                Err(e) => report.error = e.to_string(),
            }
        }
        Ok(report)
    })
}

#[derive(Default)]
pub struct Monitor {
    pub enabled: bool,
    pub revision: u64,
    pub report: Report,
    pub error: String,
    pending: Option<(bool, Receiver<Result<Report>>)>,
    reconnect: bool,
    next: Option<Instant>,
    full: Option<Instant>,
}
impl Monitor {
    pub fn account_status(&self) -> Status {
        if !self.error.is_empty() || !self.report.error.is_empty() {
            Status::Disconnected
        } else if self.report.quota.checked.is_some() {
            Status::Connected
        } else {
            Status::Connecting
        }
    }

    pub fn fixture(&mut self, root: &Path) {
        self.enabled = true;
        self.report.root = root.to_owned();
        let now = chrono::Local::now().timestamp();
        self.report.quota = quota::parse(
            &json!({"rateLimits":{"planType":"pro","primary":{"usedPercent":25,"windowDurationMins":300,"resetsAt":now+7260},"secondary":{"usedPercent":60,"windowDurationMins":10080,"resetsAt":now+265000}},"rateLimitResetCredits":{"availableCount":3,"credits":[{"status":"available","grantedAt":now-86400,"expiresAt":now+86400}]}}),
        );
        self.report.models = vec!["fixture-model".into()];
        self.report.sessions = vec![Session {
            id: "00000000-aaaa-1111-2222-0123456789ab".into(),
            title: "한글 입력과 탭 전환 확인".into(),
            status: Status::Completed,
            child: false,
            updated: 0,
        }];
        self.full = Some(Instant::now() + Duration::from_secs(120));
        self.next = self.full;
    }
    pub fn refresh(&mut self) {
        self.full = None;
        self.next = None
    }
    pub fn reconnect(&mut self) {
        self.reconnect = true;
        self.refresh();
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn tick(&mut self, ctx: &egui::Context, root: &Path, active: bool) {
        if !self.enabled {
            return;
        }
        if let Some((full, rx)) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(mut report)) => {
                    if !*full {
                        report.models = std::mem::take(&mut self.report.models);
                        report.efforts = std::mem::take(&mut self.report.efforts);
                        report.quota = std::mem::take(&mut self.report.quota);
                        report.error = std::mem::take(&mut self.report.error);
                    }
                    if *full && !report.error.is_empty() {
                        report.quota = std::mem::take(&mut self.report.quota);
                    }
                    self.revision += 1;
                    self.report = report;
                    self.error.clear();
                }
                Ok(Err(err)) => {
                    self.error = err.to_string();
                    self.next = Some(Instant::now() + Duration::from_secs(20));
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => self.error = "Codex 연결을 다시 시도해 주세요.".into(),
            }
            self.pending = None;
        }
        let now = Instant::now();
        let full = self.full.is_none_or(|t| t <= now);
        let different = self.report.root != root && self.error.is_empty();
        if full || different || (active && self.next.is_none_or(|t| t <= now)) {
            let (tx, rx) = mpsc::channel();
            let path = root.to_owned();
            let connect =
                std::mem::take(&mut self.reconnect) || self.revision == 0 || !self.error.is_empty();
            let wake = ctx.clone();
            thread::spawn(move || {
                let _ = tx.send(inspect(path, full, connect));
                wake.request_repaint();
            });
            self.pending = Some((full, rx));
            if full {
                self.full = Some(now + Duration::from_secs(60));
            }
            self.next = Some(now + Duration::from_secs(8));
        }
        if let Some(deadline) = self.full {
            let at = if active {
                deadline.min(self.next.unwrap_or(deadline))
            } else {
                deadline
            };
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_quota_does_not_mask_a_failed_account_check() {
        let mut monitor = Monitor::default();
        assert_eq!(monitor.account_status(), Status::Connecting);
        monitor.fixture(Path::new("."));
        assert_eq!(monitor.account_status(), Status::Connected);
        monitor.report.error = "한도 조회 실패".into();
        assert_eq!(monitor.account_status(), Status::Disconnected);
        monitor.report.error.clear();
        monitor.error = "연결 실패".into();
        assert_eq!(monitor.account_status(), Status::Disconnected);
    }

    #[test]
    fn resumes_only_verified_parent_in_the_selected_worktree() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let parent = "00000000-aaaa-bbbb-cccc-123456789abc";
        let child = "00000000-aaaa-bbbb-cccc-123456789abd";
        let other = "00000000-aaaa-bbbb-cccc-123456789abe";
        let data = json!({"data":[
            {"id":parent,"cwd":root,"preview":"대화"},
            {"id":other,"cwd":root,"ephemeral":true},
            {"id":other,"cwd":root,"attachedToThreadId":parent},
            {"id":child,"cwd":root,"parentThreadId":parent},
            {"id":other,"cwd":root.parent()},
            {"id":"--last","cwd":root}
        ]});
        let report = Report {
            root: root.clone(),
            sessions: sessions(&data, &root),
            ..Default::default()
        };
        assert_eq!(report.sessions.len(), 2);
        assert!(report.can_resume(&root, parent));
        assert!(!report.can_resume(&root, child));
        assert!(!report.can_resume(&root, other));
        assert!(!report.can_resume(root.parent().unwrap(), parent));
        Ok(())
    }

    #[test]
    fn missing_thread_recovers_only_a_unique_worktree_main() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let saved = "00000000-aaaa-bbbb-cccc-123456789abc";
        let main = "00000000-aaaa-bbbb-cccc-123456789abd";
        let other = "00000000-aaaa-bbbb-cccc-123456789abe";
        let resolve = |worktree, page: Value| {
            resolve_thread(&root, saved, worktree, |method, params| match method {
                "thread/read" => {
                    assert_eq!(params["threadId"], saved);
                    bail!("thread not loaded: {saved}")
                }
                "thread/list" => {
                    assert_eq!(params["cwd"], crate::git::cli_path(&root)?);
                    Ok(page.clone())
                }
                _ => panic!("unexpected {method}"),
            })
        };
        let mut page = json!({"data":[
            {"id":main,"cwd":root,"status":{"type":"idle"}},
            {"id":other,"cwd":root.parent()},
            {"id":other,"cwd":root,"ephemeral":true},
            {"id":other,"cwd":root,"attachedToThreadId":main},
            {"id":other,"cwd":root,"source":{"subAgent":{}}}
        ]});
        assert_eq!(
            resolve(true, page.clone())?,
            Some((main.into(), Status::Idle))
        );
        assert_eq!(resolve(false, page.clone())?, None);
        assert_eq!(resolve(true, json!({"data":[]}))?, None);
        page["nextCursor"] = json!("more");
        assert_eq!(resolve(true, page.clone())?, None);
        page["nextCursor"] = Value::Null;
        page["data"][1] = json!({"id":other,"cwd":root});
        assert_eq!(resolve(true, page.clone())?, None);
        page["data"][1]["id"] = json!(saved);
        assert_eq!(
            resolve(false, page)?,
            Some((saved.into(), Status::Disconnected))
        );
        Ok(())
    }

    #[test]
    fn thread_mismatch_and_transport_errors_never_replace_the_saved_id() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let saved = "00000000-aaaa-bbbb-cccc-123456789abc";
        let result = resolve_thread(&root, saved, true, |method, _| {
            assert_eq!(method, "thread/read");
            Ok(json!({"thread":{"id":saved,"cwd":root.parent()}}))
        })?;
        assert_eq!(result, None);
        let error = resolve_thread(&root, saved, true, |method, _| {
            assert_eq!(method, "thread/read");
            bail!("연결 실패")
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "연결 실패");
        Ok(())
    }

    #[test]
    #[ignore = "실제 Codex 계정의 읽기 전용 조회"]
    fn live_monitor() -> Result<()> {
        let root = std::env::current_dir()?.parent().unwrap().canonicalize()?;
        let report = inspect(root, true, true)?;
        anyhow::ensure!(
            !report.models.is_empty() && !report.quota.buckets.is_empty(),
            "Codex 모델 또는 사용량 조회 실패 {}",
            report.error
        );
        println!(
            "모델 {}개, 한도 항목 {}개, 현재 경로 세션 {}개",
            report.models.len(),
            report.quota.buckets.len(),
            report.sessions.len()
        );
        Ok(())
    }
}

#[derive(Default)]
pub struct Transcript {
    pub lines: Vec<String>,
    pub active: Option<String>,
}
pub enum Action {
    Read,
    Send(String),
    Interrupt(String),
}

// 원격 재개 시 CLI는 권한 플래그를 거부하므로 대화를 여는 요청에 지정합니다.
fn yolo_thread(mut params: Value) -> Value {
    // 이름 있는 권한 프로필과 sandbox는 동시에 지정할 수 없습니다.
    params.as_object_mut().unwrap().remove("permissions");
    params["approvalPolicy"] = json!("never");
    params["sandbox"] = json!("danger-full-access");
    params
}

pub fn transcript(root: PathBuf, id: String, action: Action) -> Result<Transcript> {
    anyhow::ensure!(valid_id(&id), "대화 ID 오류");
    request(move |client| {
        let mut result = client.call("thread/read", json!({"threadId":id,"includeTurns":true}))?;
        let thread = &result["thread"];
        anyhow::ensure!(
            thread["id"] == id
                && thread["cwd"]
                    .as_str()
                    .and_then(|p| Path::new(p).canonicalize().ok())
                    .as_ref()
                    == Some(&root),
            "현재 작업의 대화가 아닙니다."
        );
        if !matches!(action, Action::Read) {
            anyhow::ensure!(
                thread["parentThreadId"].is_string() || thread["source"]["subAgent"].is_object(),
                "메인 세션은 터미널을 사용해 주세요."
            );
            match action {
                Action::Interrupt(turn) => {
                    anyhow::ensure!(
                        thread["turns"]
                            .as_array()
                            .and_then(|v| v.last())
                            .is_some_and(|v| v["id"] == turn && v["status"] == "inProgress"),
                        "진행 중인 턴이 변경되었습니다."
                    );
                    client.call("turn/interrupt", json!({"threadId":id,"turnId":turn}))?;
                }
                Action::Send(text) => {
                    anyhow::ensure!(!text.trim().is_empty(), "메시지를 입력해 주세요.");
                    client.call(
                        "thread/resume",
                        yolo_thread(json!({"threadId":id,"cwd":crate::git::cli_path(&root)?})),
                    )?;
                    client.call(
                        "turn/start",
                        json!({
                            "threadId":id,
                            "approvalPolicy":"never",
                            "sandboxPolicy":{"type":"dangerFullAccess"},
                            "input":[{"type":"text","text":text,"text_elements":[]}]
                        }),
                    )?;
                }
                Action::Read => {}
            }
            result = client.call("thread/read", json!({"threadId":id,"includeTurns":true}))?;
        }
        Ok(parse_transcript(&result["thread"]))
    })
}
fn parse_transcript(thread: &Value) -> Transcript {
    let mut out = Transcript::default();
    for turn in thread["turns"].as_array().into_iter().flatten() {
        if turn["status"] == "inProgress" {
            out.active = turn["id"].as_str().map(String::from);
        }
        for item in turn["items"].as_array().into_iter().flatten() {
            let mut text = match item["type"].as_str().unwrap_or("") {
                "userMessage" => format!(
                    "사용자\n{}",
                    item["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                "agentMessage" | "plan" => {
                    format!("Codex\n{}", item["text"].as_str().unwrap_or(""))
                }
                "commandExecution" => format!(
                    "명령 · {}\n{}",
                    item["command"].as_str().unwrap_or(""),
                    item["aggregatedOutput"].as_str().unwrap_or("")
                ),
                "fileChange" => format!(
                    "파일 변경\n{}",
                    item["changes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["path"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                "mcpToolCall" => format!(
                    "도구 · {} · {}",
                    item["tool"].as_str().unwrap_or(""),
                    item["status"].as_str().unwrap_or("")
                ),
                _ => continue,
            };
            if text.len() > 64000 {
                text.truncate(text.floor_char_boundary(64000));
                text.push_str("\n…");
                text.shrink_to_fit();
            }
            out.lines.push(text)
        }
    }
    out
}

#[cfg(test)]
#[test]
fn session_transcript_and_active_turn() {
    let thread = json!({"turns":[{"id":"turn","status":"inProgress","items":[{"type":"userMessage","content":[{"text":"작업"}]},{"type":"commandExecution","command":"git status","aggregatedOutput":"ok"},{"type":"agentMessage","text":"결과"}]}]});
    let report = parse_transcript(&thread);
    assert_eq!(report.active.as_deref(), Some("turn"));
    assert_eq!(
        report.lines,
        ["사용자\n작업", "명령 · git status\nok", "Codex\n결과"]
    );
}

pub fn verify_thread(
    root: PathBuf,
    id: String,
    worktree: bool,
) -> Result<Option<(String, Status)>> {
    if !valid_id(&id) {
        return Ok(None);
    }
    request(move |client| {
        resolve_thread(&root, &id, worktree, |method, params| {
            client.call(method, params)
        })
    })
}

fn resolve_thread(
    root: &Path,
    id: &str,
    worktree: bool,
    mut call: impl FnMut(&str, Value) -> Result<Value>,
) -> Result<Option<(String, Status)>> {
    match call("thread/read", json!({"threadId":id,"includeTurns":false})) {
        Ok(result) => {
            return Ok(session(&result["thread"], root)
                .filter(|s| !s.child && s.id == id)
                .map(|s| (s.id, s.status)));
        }
        Err(err) => {
            let message = err.to_string();
            if message != format!("thread not loaded: {id}")
                && !message.ends_with(&format!("no rollout found for thread id {id}"))
            {
                return Err(err);
            }
        }
    }
    // 이전 버전에서 임시 대화 ID를 저장한 경우, 전용 Worktree의 유일한
    // 메인 대화만 복구합니다. 다른 프로젝트나 불완전한 목록에서 추측하지 않습니다.
    let data = call(
        "thread/list",
        json!({"cwd":crate::git::cli_path(root)?,"limit":100}),
    )?;
    let mut main = sessions(&data, root);
    main.retain(|s| !s.child);
    if let Some(saved) = main.iter().find(|s| s.id == id) {
        return Ok(Some((id.into(), saved.status)));
    }
    if worktree && data["nextCursor"].is_null() && main.len() == 1 {
        return Ok(main.pop().map(|s| (s.id, s.status)));
    }
    Ok(None)
}
