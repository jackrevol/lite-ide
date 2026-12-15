pub mod bridge;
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

fn server() -> Command {
    let mut cmd = Command::new(executable());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(target_os = "macos")]
    cmd.env(
        "PATH",
        format!(
            "{}:/opt/homebrew/bin:/usr/local/bin",
            std::env::var("PATH").unwrap_or_default()
        ),
    );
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
            let data: Value = serde_json::from_str(msg.to_text()?)?;
            if data["id"].as_u64() != Some(self.seq) || data.get("method").is_some() {
                continue;
            }
            if let Some(error) = data["error"]["message"].as_str() {
                bail!("{error}")
            }
            return Ok(data["result"].clone());
        }
    }
}
#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub child: bool,
    pub running: bool,
    pub updated: i64,
}

#[derive(Default)]
pub struct Report {
    pub root: PathBuf,
    pub sessions: Vec<Session>,
    pub models: Vec<String>,
    pub efforts: std::collections::HashMap<String, Vec<String>>,
    pub quota: Vec<String>,
    pub error: String,
}

impl Report {
    pub fn can_resume(&self, root: &Path, id: &str) -> bool {
        self.root == root && valid_id(id) && self.sessions.iter().any(|s| !s.child && s.id == id)
    }
}

fn quota(data: &Value) -> Vec<String> {
    let mut lines = vec![];
    let buckets: Vec<&Value> = match data["rateLimitsByLimitId"].as_object() {
        Some(map) if !map.is_empty() => map.values().collect(),
        _ => vec![&data["rateLimits"]],
    };
    for bucket in buckets {
        for key in ["primary", "secondary"] {
            let Some(used) = bucket[key]["usedPercent"].as_f64() else {
                continue;
            };
            let label = match bucket[key]["windowDurationMins"].as_u64().unwrap_or(0) {
                0 => "한도".into(),
                n if n % 10080 == 0 => format!("{}주", n / 10080),
                n if n % 1440 == 0 => format!("{}일", n / 1440),
                n if n % 60 == 0 => format!("{}시간", n / 60),
                n => format!("{n}분"),
            };
            let reset = bucket[key]["resetsAt"]
                .as_i64()
                .and_then(|v| chrono::DateTime::from_timestamp(v, 0))
                .map(|v| {
                    format!(
                        " · {} 초기화",
                        v.with_timezone(&chrono::Local).format("%m/%d %H:%M")
                    )
                })
                .unwrap_or_default();
            let name = bucket["limitName"].as_str().unwrap_or("");
            lines.push(
                format!(
                    "{}  {} · {}% 남음{reset}",
                    name,
                    label,
                    (100. - used).clamp(0., 100.)
                )
                .trim()
                .into(),
            );
        }
    }
    if let Some(plan) = data["rateLimits"]["planType"].as_str() {
        lines.insert(0, plan.to_string());
    }
    if let Some(n) = data["rateLimitResetCredits"]["availableCount"].as_u64() {
        lines.push(format!("초기화권 {n}개"));
        let mut dates = data["rateLimitResetCredits"]["credits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["status"] == "available")
            .filter_map(|c| c["expiresAt"].as_i64())
            .filter(|v| *v > chrono::Local::now().timestamp())
            .collect::<Vec<_>>();
        dates.sort_unstable();
        for v in dates {
            if let Some(d) = chrono::DateTime::from_timestamp(v, 0) {
                lines.push(format!(
                    "{} 만료",
                    d.with_timezone(&chrono::Local).format("%m/%d %H:%M")
                ));
            }
        }
    }
    lines
}

fn sessions(data: &Value, root: &Path) -> Vec<Session> {
    let mut list = vec![];
    for entry in data["data"].as_array().into_iter().flatten() {
        let Some(id) = entry["id"].as_str().filter(|s| valid_id(s)) else {
            continue;
        };
        let Some(path) = entry["cwd"].as_str() else {
            continue;
        };
        if Path::new(path).canonicalize().as_deref().ok() != Some(root) {
            continue;
        }
        let child = entry["parentThreadId"].is_string() || entry["source"]["subAgent"].is_object();
        let running = entry["status"]["type"] == "active";
        let title = ["name", "agentNickname", "preview"]
            .iter()
            .filter_map(|key| entry[key].as_str())
            .find(|s| !s.trim().is_empty())
            .unwrap_or(id);
        list.push(Session {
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
            running,
        });
    }
    list
}

fn inspect(root: PathBuf, full: bool) -> Result<Report> {
    if full {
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
            .sort_by_key(|s| (!s.running, std::cmp::Reverse(s.updated)));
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
                Ok(data) => report.quota = quota(&data),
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
    next: Option<Instant>,
    full: Option<Instant>,
}
impl Monitor {
    pub fn fixture(&mut self, root: &Path) {
        self.enabled = true;
        self.report.root = root.to_owned();
        self.report.quota = vec!["5시간 · 72% 남음".into(), "1주 · 88% 남음".into()];
        self.report.models = vec!["fixture-model".into()];
        self.report.sessions = vec![Session {
            id: "00000000-aaaa-1111-2222-0123456789ab".into(),
            title: "한글 입력과 탭 전환 확인".into(),
            running: false,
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
            let wake = ctx.clone();
            thread::spawn(move || {
                let _ = tx.send(inspect(path, full));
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
    fn resumes_only_verified_parent_in_the_selected_worktree() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let parent = "00000000-aaaa-bbbb-cccc-123456789abc";
        let child = "00000000-aaaa-bbbb-cccc-123456789abd";
        let other = "00000000-aaaa-bbbb-cccc-123456789abe";
        let data = json!({"data":[
            {"id":parent,"cwd":root,"preview":"대화"},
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
    fn weekly_only() {
        assert_eq!(
            quota(
                &json!({"rateLimits":{"primary":null,"secondary":{"windowDurationMins":10080,"usedPercent":2}}})
            ),
            ["1주 · 98% 남음"]
        );
    }
    #[test]
    #[ignore = "실제 Codex 계정의 읽기 전용 조회"]
    fn live_monitor() -> Result<()> {
        let root = std::env::current_dir()?.parent().unwrap().canonicalize()?;
        let report = inspect(root, true)?;
        anyhow::ensure!(
            !report.models.is_empty() && !report.quota.is_empty(),
            "Codex 모델 또는 사용량 조회 실패 {}",
            report.error
        );
        println!(
            "모델 {}개, 한도 항목 {}개, 현재 경로 세션 {}개",
            report.models.len(),
            report.quota.len(),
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
                        json!({"threadId":id,"cwd":crate::git::cli_path(&root)?}),
                    )?;
                    client.call("turn/start",json!({"threadId":id,"input":[{"type":"text","text":text,"text_elements":[]}]}))?;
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
pub fn verify_thread(root: PathBuf, id: String) -> Result<bool> {
    if !valid_id(&id) {
        return Ok(false);
    }
    request(move |client| {
        let result = client.call("thread/read", json!({"threadId":id,"includeTurns":false}))?;
        let thread = &result["thread"];
        Ok(thread["id"] == id
            && thread["cwd"]
                .as_str()
                .and_then(|p| Path::new(p).canonicalize().ok())
                .as_ref()
                == Some(&root)
            && !thread["parentThreadId"].is_string()
            && !thread["source"]["subAgent"].is_object())
    })
}
