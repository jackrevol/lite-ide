use super::*;
use serde::Deserialize;
use std::{
    net::{Shutdown, TcpListener, TcpStream},
    sync::{Arc, Mutex, mpsc::Sender},
};
use tungstenite::{
    accept_hdr,
    handshake::server::{ErrorResponse, Request, Response},
    protocol::Role,
};

#[derive(Clone)]
struct Writer(Arc<Mutex<ChildStdin>>);
impl Read for Writer {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        unreachable!()
    }
}
impl Write for Writer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap().flush()
    }
}
struct Duplex(ChildStdout, Writer);
impl Read for Duplex {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}
impl Write for Duplex {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.1.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.1.flush()
    }
}

pub fn config(manifest: &Path, browser: &str) -> Result<Value> {
    let mut config = json!({"mcp_servers.lite_ide_attachments":{
        "command":crate::git::cli_path(&std::env::current_exe()?)?,
        "args":["--attachment-mcp",crate::git::cli_path(manifest)?],"enabled":true
    }});
    if browser != "disabled" {
        super::browser::validate(browser)?;
        config["mcp_servers.lite_ide_browser"] = json!({
            "command":crate::git::cli_path(&std::env::current_exe()?)?,
            "args":["--browser-mcp",browser,crate::git::cli_path(&manifest.with_extension("browser"))?],
            "enabled":true,"startup_timeout_sec":25,"tool_timeout_sec":60
        });
    }
    Ok(config)
}
fn binds_thread(request: &Value) -> bool {
    matches!(
        request["method"].as_str(),
        Some("thread/start" | "thread/resume")
    ) && request["params"].is_object()
}

fn inject(mut request: Value, config: &Value) -> Message {
    let target = &mut request["params"]["config"];
    if !target.is_object() {
        *target = json!({})
    }
    target
        .as_object_mut()
        .unwrap()
        .extend(config.as_object().unwrap().clone());
    Message::text(request.to_string())
}

#[derive(Deserialize)]
struct BindReply {
    id: Value,
    result: BindResult,
}
#[derive(Deserialize)]
struct BindResult {
    thread: BoundThread,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoundThread {
    id: String,
    cwd: PathBuf,
    parent_thread_id: Option<String>,
    #[serde(default)]
    status: Value,
    turns: Option<Vec<status::Turn>>,
}

fn binding(text: &str, ids: &Mutex<Vec<Value>>, root: &Path) -> Option<Event> {
    if !text.contains("\"thread\"") || ids.lock().unwrap().is_empty() {
        return None;
    }
    let reply: BindReply = serde_json::from_str(text).ok()?;
    {
        let mut queue = ids.lock().unwrap();
        let index = queue.iter().position(|id| id == &reply.id)?;
        queue.remove(index);
    }
    let t = reply.result.thread;
    if t.parent_thread_id.is_some() || !valid_id(&t.id) || t.cwd.canonicalize().ok()? != root {
        return None;
    }
    let turn = t
        .turns
        .as_deref()
        .and_then(|v| v.last())
        .map_or(&Value::Null, |last| &last.status);
    Some(Event::Bound(t.id, Status::read(&t.status, turn)))
}

fn forward_reply<W: Write + Read>(socket: &mut WebSocket<W>, msg: Message) -> Result<()> {
    // 대형 대화 응답은 서버 프레임으로 직접 기록합니다. 세션마다 가장 큰 응답 크기의
    // Vec이 송신 큐에 남지 않도록 합니다. send는 매번 송신 큐를 비우고 반환합니다.
    if let Message::Text(text) = &msg
        && text.len() >= 128 * 1024
    {
        use tungstenite::protocol::frame::{
            Frame,
            coding::{Data, OpCode},
        };
        let frame = Frame::message(text.clone(), OpCode::Data(Data::Text), true);
        frame.format(socket.get_mut())?;
        socket.get_mut().flush()?;
    } else {
        socket.send(msg)?;
    }
    Ok(())
}

pub enum Event {
    Bound(String, Status),
    Changed(String, Status),
}
pub struct Bridge {
    pub events: Receiver<Result<Event>>,
    stop: Arc<Mutex<Option<TcpStream>>>,
    cancel: Sender<()>,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.cancel.send(());
        if let Some(socket) = self.stop.lock().unwrap().take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

impl Bridge {
    pub fn start(
        cmd: &mut portable_pty::CommandBuilder,
        root: PathBuf,
        config: Value,
        ctx: egui::Context,
    ) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let mut random = [0u8; 32];
        getrandom::fill(&mut random)?;
        use base64::Engine;
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
        let index = if cmd.get_argv().get(1).is_some_and(|a| a == "resume") {
            3
        } else {
            1
        };
        cmd.get_argv_mut().splice(
            index..index,
            [
                "--remote".into(),
                format!("ws://{}", listener.local_addr()?).into(),
                "--remote-auth-token-env".into(),
                "LITE_IDE_CODEX_TERMINAL_TOKEN".into(),
            ],
        );
        cmd.env("LITE_IDE_CODEX_TERMINAL_TOKEN", &token);
        let (tx, events) = mpsc::channel();
        let (cancel, stopped) = mpsc::channel();
        let stop = Arc::new(Mutex::new(None));
        let socket = stop.clone();
        listener.set_nonblocking(true)?;
        thread::spawn(move || {
            let result = (|| -> Result<()> {
                let started = Instant::now();
                loop {
                    if stopped.try_recv().is_ok() {
                        return Ok(());
                    }
                    anyhow::ensure!(
                        started.elapsed() < Duration::from_secs(45),
                        "Codex 터미널 연결 시간 초과"
                    );
                    let tcp = match listener.accept() {
                        Ok((tcp, _)) => tcp,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(20));
                            continue;
                        }
                        Err(e) => return Err(e.into()),
                    };
                    tcp.set_nonblocking(false)?;
                    tcp.set_read_timeout(Some(Duration::from_secs(3)))?;
                    let auth = format!("Bearer {token}");
                    #[allow(clippy::result_large_err)]
                    let check = |req: &Request, resp: Response| {
                        if req
                            .headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            == Some(auth.as_str())
                        {
                            Ok(resp)
                        } else {
                            let mut err = ErrorResponse::new(None);
                            *err.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
                            Err(err)
                        }
                    };
                    let Ok(mut client) = accept_hdr(tcp, check) else {
                        continue;
                    };
                    client.get_ref().set_read_timeout(None)?;
                    *socket.lock().unwrap() = Some(client.get_ref().try_clone()?);
                    if stopped.try_recv().is_ok() {
                        return Ok(());
                    }
                    let mut proxy = server()
                        .arg("proxy")
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()?;
                    let write = Writer(Arc::new(Mutex::new(proxy.stdin.take().unwrap())));
                    let duplex = Duplex(proxy.stdout.take().unwrap(), write.clone());
                    let send_id = tx.clone();
                    let wake = ctx.clone();
                    let stream = client.get_ref().try_clone()?;
                    let Ok((mut daemon, _)) = tungstenite::client("ws://localhost/", duplex) else {
                        let _ = proxy.kill();
                        let _ = proxy.wait();
                        anyhow::bail!("서버 연결 실패")
                    };
                    let trust =
                        trust::WorktreeTrust::registered(&root).map(|t| Arc::new(Mutex::new(t)));
                    let replies = trust.clone();
                    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
                    let ids = requests.clone();
                    let reader = thread::spawn(move || -> Result<()> {
                        let mut output = WebSocket::from_raw_socket(stream, Role::Server, None);
                        let result = (|| -> Result<()> {
                            loop {
                                let msg = daemon.read()?;
                                if msg.is_close() {
                                    break;
                                }
                                if let Message::Text(text) = &msg
                                    && let Some((id, state)) = Status::notification(text)
                                {
                                    let _ = send_id.send(Ok(Event::Changed(id, state)));
                                    wake.request_repaint();
                                }
                                if let Message::Text(text) = &msg
                                    && let Some(event) = binding(text, &ids, &root)
                                {
                                    let _ = send_id.send(Ok(event));
                                    wake.request_repaint();
                                }
                                let adjusted = replies
                                    .as_ref()
                                    .and_then(|t| t.lock().unwrap().response(&msg));
                                forward_reply(&mut output, adjusted.unwrap_or(msg))?;
                            }
                            Ok(())
                        })();
                        let _ = output.get_ref().shutdown(Shutdown::Both);
                        result
                    });
                    let mut output = WebSocket::from_raw_socket(write, Role::Client, None);
                    while let Ok(mut msg) = client.read() {
                        if let Message::Text(text) = &msg
                            && let Ok(request) = serde_json::from_str::<Value>(text)
                        {
                            if let Some(t) = &trust {
                                t.lock().unwrap().track(&request);
                            }
                            if binds_thread(&request) {
                                if let Some(id) = request.get("id") {
                                    let mut queue = requests.lock().unwrap();
                                    if queue.len() >= 32 {
                                        queue.remove(0);
                                    }
                                    queue.push(id.clone());
                                }
                                msg = inject(request, &config);
                            }
                        }
                        if msg.is_close() || output.send(msg).is_err() {
                            break;
                        }
                    }
                    let _ = proxy.kill();
                    let _ = proxy.wait();
                    let _ = reader.join();
                    return Ok(());
                }
            })();
            if let Err(e) = result {
                let _ = tx.send(Err(e));
                ctx.request_repaint();
            }
        });
        Ok(Self {
            events,
            stop,
            cancel,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_reconnect_preserves_the_entire_message_and_final_status() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let id = "00000000-aaaa-bbbb-cccc-123456789abc";
        let queue = Mutex::new(vec![json!(17)]);
        let body = "긴 대화 내용과 줄바꿈\n".repeat(65536);
        let text = json!({"id":17,"result":{"thread":{
            "id":id,"cwd":root,"status":{"type":"active"},
            "turns":[{"status":"completed","items":[{"text":body}]},{"status":"inProgress"}]
        }}})
        .to_string();
        assert!(matches!(binding(&text, &queue, &root),
            Some(Event::Bound(bound, Status::Running)) if bound == id));
        assert!(binding(&text, &queue, &root).is_none());
        let messages = [
            Message::text("이전"),
            Message::text(text),
            Message::text("다음"),
        ];
        let mut output =
            WebSocket::from_raw_socket(std::io::Cursor::new(Vec::new()), Role::Server, None);
        for msg in &messages {
            forward_reply(&mut output, msg.clone())?;
        }
        let mut bytes = output.into_inner();
        bytes.set_position(0);
        let mut input = WebSocket::from_raw_socket(bytes, Role::Client, None);
        for expected in messages {
            assert_eq!(input.read()?, expected);
        }
        Ok(())
    }

    #[test]
    fn binding_rejects_wrong_worktree_or_child_and_preserves_waiting() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let id = "00000000-aaaa-bbbb-cccc-123456789abc";
        let bind = |cwd: &Path, parent: Value| {
            let text = json!({"id":"resume","result":{"thread":{
                "id":id,"cwd":cwd,"parentThreadId":parent,
                "status":{"type":"active","activeFlags":["waitingOnApproval"]}
            }}})
            .to_string();
            binding(&text, &Mutex::new(vec![json!("resume")]), &root)
        };
        assert!(bind(&root, json!(id)).is_none());
        assert!(bind(root.parent().unwrap(), Value::Null).is_none());
        assert!(matches!(
            bind(&root, Value::Null),
            Some(Event::Bound(_, Status::Waiting))
        ));
        Ok(())
    }

    #[test]
    fn browser_uses_the_lazy_entrypoint_only_when_enabled() -> Result<()> {
        let path = Path::new("task.json");
        let key = "mcp_servers.lite_ide_browser";
        assert!(config(path, "disabled")?.get(key).is_none());
        assert!(config(path, "unknown").is_err());
        for browser in ["chrome", "msedge"] {
            let cfg = config(path, browser)?;
            assert_eq!(
                cfg[key]["command"],
                cfg["mcp_servers.lite_ide_attachments"]["command"]
            );
            assert_eq!(
                cfg[key]["args"],
                json!(["--browser-mcp", browser, "task.browser"])
            );
        }
        Ok(())
    }

    #[test]
    fn attaches_only_to_thread_configuration() {
        let cfg = json!({"mcp_servers.local":{"enabled":true}});
        for name in ["thread/start", "thread/resume", "turn/start"] {
            let request = json!({"method":name,"params":{"config":{"preserve":true}}});
            let response = if binds_thread(&request) {
                inject(request, &cfg)
            } else {
                Message::text(request.to_string())
            };
            let obj: Value = serde_json::from_str(response.to_text().unwrap()).unwrap();
            assert_eq!(obj["params"]["config"]["preserve"], true);
            assert_eq!(
                obj["params"]["config"]["mcp_servers.local"].is_object(),
                name != "turn/start"
            );
        }
    }
}

pub fn probe(browser: &str) -> Result<String> {
    use std::io::{BufRead, BufReader};
    let dir = tempfile::tempdir()?;
    let mut child = super::browser::playwright(browser, dir.path())?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let outcome = (|| -> Result<()> {
            writeln!(
                stdin,
                "{}",
                json!({"id":1,"jsonrpc":"2.0","method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"lite-ide","version":"1.0.0"}}})
            )?;
            for line in lines {
                let Ok(data) = serde_json::from_str::<Value>(&line?) else {
                    continue;
                };
                anyhow::ensure!(
                    data["error"].is_null() && data["result"]["isError"] != true,
                    "브라우저 실행 실패 {}",
                    data["result"]["content"][0]["text"]
                );
                match data["id"].as_u64() {
                    Some(1) => {
                        writeln!(
                            stdin,
                            "{}",
                            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
                        )?;
                        writeln!(
                            stdin,
                            "{}",
                            json!({"id":2,"jsonrpc":"2.0","method":"tools/call","params":{"name":"browser_navigate","arguments":{"url":"about:blank"}}})
                        )?;
                    }
                    Some(2) => writeln!(
                        stdin,
                        "{}",
                        json!({"id":3,"jsonrpc":"2.0","method":"tools/call","params":{"name":"browser_close","arguments":{}}})
                    )?,
                    Some(3) => return Ok(()),
                    _ => {}
                }
            }
            anyhow::bail!("브라우저 도구가 종료되었습니다.")
        })();
        let _ = tx.send(outcome);
    });
    let result = rx.recv_timeout(Duration::from_secs(30));
    let _ = child.kill();
    let _ = child.wait();
    result.context("브라우저 연결 시간 초과")??;
    Ok(format!("{browser} 백그라운드 연결 확인 완료"))
}
#[cfg(test)]
#[test]
#[ignore = "로컬 Chrome과 Playwright MCP 필요"]
fn browser_probe() -> Result<()> {
    probe("chrome")?;
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "로컬 Codex 연결"]
fn authenticated_proxy_handles_read_only_rpc() -> Result<()> {
    use tungstenite::client::IntoClientRequest;
    let mut cmd = portable_pty::CommandBuilder::new("codex");
    let cwd = std::env::current_dir()?;
    let root = crate::git::worktrees(&cwd)?
        .into_iter()
        .filter(|t| cwd.starts_with(&t.root))
        .max_by_key(|t| t.root.components().count())
        .unwrap()
        .root;
    let _bridge = Bridge::start(&mut cmd, root.clone(), json!({}), egui::Context::default())?;
    let addr = cmd.get_argv()[2].to_string_lossy();
    let mut req = addr.as_ref().into_client_request()?;
    let token = cmd
        .get_env("LITE_IDE_CODEX_TERMINAL_TOKEN")
        .unwrap()
        .to_string_lossy();
    let tcp = TcpStream::connect(addr.trim_start_matches("ws://"))?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
    assert!(tungstenite::client(req.clone(), tcp).is_err());
    req.headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse()?);
    let tcp = TcpStream::connect(addr.trim_start_matches("ws://"))?;
    tcp.set_read_timeout(Some(Duration::from_secs(8)))?;
    let (mut socket, _) = tungstenite::client(req, tcp).map_err(|e| anyhow::anyhow!("{e}"))?;
    socket.send(Message::text(json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"lite_ide_test","version":"1.0.0"}}}).to_string()))?;
    let data: Value = serde_json::from_str(socket.read()?.to_text()?)?;
    anyhow::ensure!(data["result"].is_object(), "초기화 실패 {}", data["error"]);
    socket.send(Message::text(
        json!({"method":"initialized","params":{}}).to_string(),
    ))?;
    socket.send(Message::text(
        json!({"id":2,"method":"model/list","params":{"limit":2}}).to_string(),
    ))?;
    loop {
        let msg = socket.read()?;
        let data: Value = serde_json::from_str(msg.to_text()?)?;
        if data["id"] == 2 {
            assert!(data["result"]["data"].is_array());
            break;
        }
    }
    let mut replies = Vec::new();
    for id in ["ordinary-config-read", "tui-project-trust-read-probe"] {
        socket.send(Message::text(json!({"id":id,"method":"config/read","params":{"cwd":crate::git::cli_path(&root)?,"includeLayers":true}}).to_string()))?;
        loop {
            let data: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            if data["id"] == id {
                anyhow::ensure!(data["result"]["config"].is_object(), "설정 조회 실패");
                replies.push(data["result"]["config"]["projects"].clone());
                break;
            }
        }
    }
    // 기존 명시적 선택이나 원본 저장소 자체의 조회는 그대로 유지해야 합니다.
    if replies[0].get(crate::git::cli_path(&root)?).is_some() || !root.join(".git").is_file() {
        assert!(replies[0] == replies[1]);
    }
    Ok(())
}
