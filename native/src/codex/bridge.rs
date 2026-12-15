use super::*;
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

pub fn browser_config(browser: &str, dir: &Path) -> Result<Value> {
    anyhow::ensure!(
        matches!(browser, "chrome" | "msedge"),
        "브라우저 자동 연결이 꺼져 있습니다."
    );
    let mut args = vec![];
    let mut bins = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect::<Vec<_>>();
    #[cfg(not(windows))]
    bins.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    #[cfg(windows)]
    if let Some(base) = std::env::var_os("ProgramFiles") {
        bins.push(PathBuf::from(base).join("nodejs"));
    }
    let node = if cfg!(windows) { "node.exe" } else { "node" };
    let mut command = bins
        .iter()
        .map(|dir| dir.join(node))
        .find(|p| p.is_file())
        .unwrap_or_else(|| node.into());
    let local = std::env::current_exe()?
        .ancestors()
        .filter(|p| p.join("native/Cargo.toml").is_file() && p.join("scripts/native.mjs").is_file())
        .map(|dir| dir.join("node_modules/@playwright/mcp/cli.js"))
        .find(|p| p.is_file());
    if let Some(cli) = local {
        args.push(crate::git::cli_path(&cli)?.to_owned());
    } else {
        let npx = bins
            .iter()
            .flat_map(|dir| {
                [
                    dir.join("node_modules/npm/bin/npx-cli.js"),
                    dir.join("../lib/node_modules/npm/bin/npx-cli.js"),
                ]
            })
            .find(|p| p.is_file());
        if let Some(npx) = npx {
            args.push(crate::git::cli_path(&npx)?.to_owned());
        } else {
            command = if cfg!(windows) {
                "npx.cmd".into()
            } else {
                "npx".into()
            };
        }
        args.extend(["--yes".into(), "@playwright/mcp@0.0.85".into()]);
    }
    args.extend(
        [
            "--browser",
            browser,
            "--headless",
            "--isolated",
            "--output-dir",
            crate::git::cli_path(dir)?,
        ]
        .map(String::from),
    );
    Ok(
        json!({"command":command,"args":args,"enabled":true,"startup_timeout_sec":25,"tool_timeout_sec":60}),
    )
}
pub fn config(manifest: &Path, browser: &str) -> Result<Value> {
    let mut config = json!({"mcp_servers.lite_ide_attachments":{
        "command":crate::git::cli_path(&std::env::current_exe()?)?,
        "args":["--attachment-mcp",crate::git::cli_path(manifest)?],"enabled":true
    }});
    if browser != "disabled" {
        config["mcp_servers.lite_ide_browser"] =
            browser_config(browser, &manifest.with_extension("browser"))?;
    }
    Ok(config)
}
fn inject(msg: Message, config: &Value) -> Message {
    if let Message::Text(ref text) = msg
        && let Ok(mut obj) = serde_json::from_str::<Value>(text)
        && matches!(
            obj["method"].as_str(),
            Some("thread/start" | "thread/resume")
        )
        && obj["params"].is_object()
    {
        let target = &mut obj["params"]["config"];
        if !target.is_object() {
            *target = json!({})
        }
        target
            .as_object_mut()
            .unwrap()
            .extend(config.as_object().unwrap().clone());
        return Message::text(obj.to_string());
    }
    msg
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
                                    && text.contains("\"thread\"")
                                    && let Ok(obj) = serde_json::from_str::<Value>(text)
                                {
                                    let tracked = {
                                        let mut queue = ids.lock().unwrap();
                                        if let Some(index) =
                                            queue.iter().position(|id| id == &obj["id"])
                                        {
                                            queue.remove(index);
                                            true
                                        } else {
                                            false
                                        }
                                    };
                                    let thread = &obj["result"]["thread"];
                                    if let (Some(id), Some(cwd)) =
                                        (thread["id"].as_str(), thread["cwd"].as_str())
                                        && tracked
                                        && valid_id(id)
                                        && Path::new(cwd).canonicalize().ok().as_ref()
                                            == Some(&root)
                                        && !thread["parentThreadId"].is_string()
                                    {
                                        let _ = send_id.send(Ok(Event::Bound(
                                            id.into(),
                                            Status::thread(thread),
                                        )));
                                        wake.request_repaint();
                                    }
                                }
                                let adjusted = replies
                                    .as_ref()
                                    .and_then(|t| t.lock().unwrap().response(&msg));
                                output.send(adjusted.unwrap_or(msg))?;
                            }
                            Ok(())
                        })();
                        let _ = output.get_ref().shutdown(Shutdown::Both);
                        result
                    });
                    let mut output = WebSocket::from_raw_socket(write, Role::Client, None);
                    while let Ok(msg) = client.read() {
                        if let Message::Text(text) = &msg
                            && let Ok(request) = serde_json::from_str::<Value>(text)
                        {
                            if let Some(t) = &trust {
                                t.lock().unwrap().track(&request);
                            }
                            if matches!(
                                request["method"].as_str(),
                                Some("thread/start" | "thread/resume")
                            ) && let Some(id) = request.get("id")
                            {
                                let mut queue = requests.lock().unwrap();
                                if queue.len() >= 32 {
                                    queue.remove(0);
                                }
                                queue.push(id.clone());
                            }
                        }
                        if msg.is_close() || output.send(inject(msg, &config)).is_err() {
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
    fn attaches_only_to_thread_configuration() {
        let cfg = json!({"mcp_servers.local":{"enabled":true}});
        for name in ["thread/start", "thread/resume", "turn/start"] {
            let request = json!({"method":name,"params":{"config":{"preserve":true}}});
            let response = inject(Message::text(request.to_string()), &cfg);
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
    let cfg = browser_config(browser, dir.path())?;
    let mut child = crate::jobs::command(cfg["command"].as_str().unwrap())
        .args(
            cfg["args"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str),
        )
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
