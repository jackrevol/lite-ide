use super::*;
use crate::terminal::Answers;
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
    // TUI가 메인 대화 직후 같은 폴더에서 여는 임시 대화는 복원 대상이 아닙니다.
    matches!(
        request["method"].as_str(),
        Some("thread/start" | "thread/resume")
    ) && request["params"].is_object()
        && request["params"]["ephemeral"] != true
        && !request["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("temporary-structured-"))
}

fn inject(mut request: Value, config: &Value) -> Message {
    request["params"] = yolo_thread(request["params"].take());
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
    #[serde(default)]
    ephemeral: bool,
    parent_thread_id: Option<String>,
    attached_to_thread_id: Option<String>,
    #[serde(default)]
    source: Value,
    #[serde(default)]
    status: Value,
    turns: Option<Vec<BoundTurn>>,
}

#[derive(Deserialize)]
struct BoundTurn {
    #[serde(default)]
    status: Value,
    #[serde(default)]
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
}

impl Item {
    fn answer(self) -> Option<String> {
        match self.kind.as_deref()? {
            "agentMessage" | "plan" => self.text,
            _ => None,
        }
    }
}

fn answer_event(text: &str) -> Option<Event> {
    if !text.contains("item/agentMessage/delta")
        && !(text.contains("item/completed")
            && (text.contains("agentMessage") || text.contains("plan")))
    {
        return None;
    }
    #[derive(Deserialize)]
    #[serde(tag = "method", content = "params", rename_all_fields = "camelCase")]
    enum Notice {
        #[serde(rename = "item/agentMessage/delta")]
        Delta {
            thread_id: String,
            item_id: String,
            delta: String,
        },
        #[serde(rename = "item/completed")]
        Done { thread_id: String, item: Item },
    }
    match serde_json::from_str(text).ok()? {
        Notice::Delta {
            thread_id,
            item_id,
            delta,
        } => Some(Event::AnswerDelta(thread_id, item_id, delta)),
        Notice::Done { thread_id, item } => Some(Event::Answer(thread_id, item.answer()?)),
    }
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
    if t.ephemeral
        || t.parent_thread_id.is_some()
        || t.attached_to_thread_id.is_some()
        || t.source["subAgent"].is_object()
        || !valid_id(&t.id)
        || t.cwd.canonicalize().ok()? != root
    {
        return None;
    }
    let turn = t
        .turns
        .as_deref()
        .and_then(|v| v.last())
        .map_or(&Value::Null, |last| &last.status);
    let state = Status::read(&t.status, turn);
    let mut answers = Answers::default();
    for turn in t.turns.into_iter().flatten() {
        for text in turn.items.into_iter().filter_map(Item::answer) {
            answers.push(&text);
        }
    }
    Some(Event::Bound(t.id, state, answers))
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
    Connecting,
    Connected,
    Disconnected,
    Bound(String, Status, Answers),
    Answer(String, String),
    AnswerDelta(String, String, String),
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
        Self::listen(cmd, ctx, move |client, tx, ctx| {
            relay(client, &root, &config, tx, ctx)
        })
    }

    fn listen(
        cmd: &mut portable_pty::CommandBuilder,
        ctx: egui::Context,
        mut connect: impl FnMut(
            WebSocket<TcpStream>,
            &Sender<Result<Event>>,
            &egui::Context,
        ) -> Result<()>
        + Send
        + 'static,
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
                let mut first = true;
                let started = Instant::now();
                loop {
                    if stopped.try_recv().is_ok() {
                        return Ok(());
                    }
                    anyhow::ensure!(
                        !first || started.elapsed() < Duration::from_secs(45),
                        "Codex 터미널 연결 시간 초과"
                    );
                    let tcp = match listener.accept() {
                        Ok((tcp, _)) => tcp,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if stopped
                                .recv_timeout(Duration::from_millis(if first { 20 } else { 100 }))
                                .is_ok()
                            {
                                return Ok(());
                            }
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
                    let Ok(client) = accept_hdr(tcp, check) else {
                        continue;
                    };
                    client.get_ref().set_read_timeout(None)?;
                    *socket.lock().unwrap() = Some(client.get_ref().try_clone()?);
                    if stopped.try_recv().is_ok() {
                        return Ok(());
                    }
                    // 자동 재시도와 Ctrl+R은 같은 주소와 토큰으로 새 연결을 엽니다.
                    // 최초 접속 제한은 이미 실행 중인 터미널에 적용하지 않습니다.
                    first = false;
                    let _ = tx.send(Ok(Event::Connecting));
                    ctx.request_repaint();
                    let result = connect(client, &tx, &ctx);
                    socket.lock().unwrap().take();
                    if stopped.try_recv().is_ok() {
                        return Ok(());
                    }
                    let _ = tx.send(Ok(Event::Disconnected));
                    if let Err(e) = result {
                        let _ = tx.send(Err(e));
                    }
                    ctx.request_repaint();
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

fn relay(
    mut client: WebSocket<TcpStream>,
    root: &Path,
    config: &Value,
    tx: &Sender<Result<Event>>,
    ctx: &egui::Context,
) -> Result<()> {
    let stream = client.get_ref().try_clone()?;
    let mut proxy = server()
        .arg("proxy")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let write = Writer(Arc::new(Mutex::new(proxy.stdin.take().unwrap())));
    let duplex = Duplex(proxy.stdout.take().unwrap(), write.clone());

    let trust = trust::WorktreeTrust::registered(root).map(Mutex::new);
    let requests = Mutex::new(Vec::<Value>::new());
    let (ready, connected) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(|| {
            let ready = ready;
            let mut output = WebSocket::from_raw_socket(stream, Role::Server, None);
            let result = (|| -> Result<()> {
                let (mut daemon, _) = tungstenite::client("ws://localhost/", duplex)
                    .map_err(|_| anyhow::anyhow!("서버 연결 실패"))?;
                ready.send(())?;
                loop {
                    let msg = daemon.read()?;
                    if msg.is_close() {
                        break;
                    }
                    if let Message::Text(text) = &msg
                        && let Some((id, state)) = Status::notification(text)
                    {
                        let _ = tx.send(Ok(Event::Changed(id, state)));
                        ctx.request_repaint();
                    }
                    if let Message::Text(text) = &msg
                        && let Some(event) = answer_event(text)
                    {
                        let _ = tx.send(Ok(event));
                    }
                    if let Message::Text(text) = &msg
                        && let Some(event) = binding(text, &requests, root)
                    {
                        let _ = tx.send(Ok(event));
                        ctx.request_repaint();
                    }
                    let adjusted = trust
                        .as_ref()
                        .and_then(|t| t.lock().unwrap().response(&msg));
                    forward_reply(&mut output, adjusted.unwrap_or(msg))?;
                }
                Ok(())
            })();
            let _ = output.get_ref().shutdown(Shutdown::Both);
            result
        });
        // 프록시가 핸드셰이크에 응답하지 않아도 다음 재시도를 막지 않습니다.
        let result = connected.recv_timeout(Duration::from_secs(5));
        if result.is_ok() {
            let mut output = WebSocket::from_raw_socket(write, Role::Client, None);
            while let Ok(mut msg) = client.read() {
                let mut initialized = false;
                if let Message::Text(text) = &msg
                    && let Ok(request) = serde_json::from_str::<Value>(text)
                {
                    initialized = request["method"] == "initialized";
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
                        msg = inject(request, config);
                    }
                }
                if msg.is_close() || output.send(msg).is_err() {
                    break;
                }
                if initialized {
                    let _ = tx.send(Ok(Event::Connected));
                    ctx.request_repaint();
                }
            }
        }
        let _ = client.get_ref().shutdown(Shutdown::Both);
        let _ = proxy.kill();
        let _ = proxy.wait();
        result.context("Codex 서버 연결 실패")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_source_uses_agent_text_and_ignores_tool_output() {
        let delta = json!({"method":"item/agentMessage/delta","params":{
            "threadId":"main","itemId":"answer","delta":"첫 문장"
        }});
        assert!(matches!(answer_event(&delta.to_string()),
            Some(Event::AnswerDelta(thread, item, text)) if thread == "main" && item == "answer" && text == "첫 문장"));
        let mut done = json!({"method":"item/completed","params":{
            "threadId":"main","item":{"type":"agentMessage","text":"첫 문장\n다음 문장"}
        }});
        assert!(matches!(answer_event(&done.to_string()),
            Some(Event::Answer(thread, text)) if thread == "main" && text == "첫 문장\n다음 문장"));
        done["params"]["item"]["type"] = json!("commandExecution");
        done["params"]["item"]["text"] = json!("agentMessage");
        assert!(answer_event(&done.to_string()).is_none());
    }

    #[test]
    fn resume_restores_only_answer_text_for_copy() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let reply = json!({"id":4,"result":{"thread":{
            "id":"00000000-aaaa-bbbb-cccc-123456789abc","cwd":root,
            "turns":[{"status":"completed","items":[
                {"type":"userMessage","content":[{"text":"요청"}]},
                {"type":"commandExecution","aggregatedOutput":"실행 결과"},
                {"type":"agentMessage","text":"문단 하나\n\n문단 둘"}
            ]}]
        }}});
        let mut expected = Answers::default();
        expected.push("문단 하나\n\n문단 둘");
        let event = binding(&reply.to_string(), &Mutex::new(vec![json!(4)]), &root);
        assert!(
            matches!(event, Some(Event::Bound(_, Status::Completed, answers)) if answers == expected)
        );
        Ok(())
    }

    #[test]
    fn same_terminal_retries_after_disconnect_and_failed_proxy() -> Result<()> {
        use tungstenite::client::IntoClientRequest;
        let mut cmd = portable_pty::CommandBuilder::new("codex");
        let mut attempt = 0;
        let bridge = Bridge::listen(
            &mut cmd,
            egui::Context::default(),
            move |mut client, _, _| {
                attempt += 1;
                if attempt == 2 {
                    anyhow::bail!("서버 연결 실패");
                }
                client.send(Message::text(attempt.to_string()))?;
                if attempt == 3 {
                    let input = client.read()?;
                    client.send(input)?;
                    let _ = client.read();
                }
                Ok(())
            },
        )?;
        let addr = cmd.get_argv()[2].to_string_lossy();
        let token = cmd
            .get_env("LITE_IDE_CODEX_TERMINAL_TOKEN")
            .unwrap()
            .to_string_lossy();
        let connect = |token: &str| -> Result<_> {
            let mut req = addr.as_ref().into_client_request()?;
            req.headers_mut()
                .insert("Authorization", format!("Bearer {token}").parse()?);
            let tcp = TcpStream::connect(addr.trim_start_matches("ws://"))?;
            tcp.set_read_timeout(Some(Duration::from_secs(3)))?;
            Ok(tungstenite::client(req, tcp)
                .map_err(|e| anyhow::anyhow!("{e}"))?
                .0)
        };
        let mut first = connect(&token)?;
        assert_eq!(first.read()?, Message::text("1"));
        assert!(first.read().is_err());
        assert!(connect("invalid").is_err());
        assert!(connect(&token)?.read().is_err());
        let mut retry = connect(&token)?;
        assert_eq!(retry.read()?, Message::text("3"));
        let draft = Message::text("다시 입력");
        retry.send(draft.clone())?;
        assert_eq!(retry.read()?, draft);
        drop(bridge);
        assert!(retry.read().is_err());
        Ok(())
    }

    #[test]
    fn temporary_structured_thread_cannot_replace_the_main_session() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let main = "00000000-aaaa-bbbb-cccc-123456789abc";
        let temp = "00000000-aaaa-bbbb-cccc-123456789abd";
        for request in [
            json!({"id":"temporary-structured-123","method":"thread/start","params":{}}),
            json!({"id":2,"method":"thread/start","params":{"ephemeral":true}}),
        ] {
            assert!(!binds_thread(&request));
        }
        let ids = Mutex::new(vec![json!(1), json!(2)]);
        let reply = |id, thread: &str, ephemeral| {
            json!({"id":id,"result":{"thread":{
                "id":thread,"cwd":root,"ephemeral":ephemeral,"status":{"type":"active"}
            }}})
            .to_string()
        };
        assert!(matches!(
            binding(&reply(1, main, false), &ids, &root),
            Some(Event::Bound(id, Status::Running, _)) if id == main
        ));
        assert!(binding(&reply(2, temp, true), &ids, &root).is_none());
        assert!(ids.lock().unwrap().is_empty());
        Ok(())
    }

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
            Some(Event::Bound(bound, Status::Running, _)) if bound == id));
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
            Some(Event::Bound(_, Status::Waiting, _))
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
    fn yolo_and_attachments_apply_when_opening_main_threads() {
        let cfg = json!({"mcp_servers.local":{"enabled":true}});
        for name in ["thread/start", "thread/resume", "turn/start"] {
            let request = json!({"method":name,"params":{
                "config":{"preserve":true},"permissions":"profile","approvalPolicy":"on-request"
            }});
            let response = if binds_thread(&request) {
                inject(request, &cfg)
            } else {
                Message::text(request.to_string())
            };
            let obj: Value = serde_json::from_str(response.to_text().unwrap()).unwrap();
            assert_eq!(obj["params"]["config"]["preserve"], true);
            if name != "turn/start" {
                assert_eq!(obj["params"]["approvalPolicy"], "never");
                assert_eq!(obj["params"]["sandbox"], "danger-full-access");
                assert!(obj["params"].get("permissions").is_none());
            } else {
                assert_eq!(obj["params"]["permissions"], "profile");
                assert_eq!(obj["params"]["approvalPolicy"], "on-request");
            }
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
    let mut cmd = portable_pty::CommandBuilder::new("codex");
    let cwd = std::env::current_dir()?;
    let root = crate::git::worktrees(&cwd)?
        .into_iter()
        .filter(|t| cwd.starts_with(&t.root))
        .max_by_key(|t| t.root.components().count())
        .unwrap()
        .root;
    let bridge = Bridge::start(&mut cmd, root.clone(), json!({}), egui::Context::default())?;
    read_only_rpc(&cmd, &root)?;
    read_only_rpc(&cmd, &root)?;
    for _ in 0..2 {
        let next = || bridge.events.recv_timeout(Duration::from_secs(3));
        assert!(matches!(next()??, Event::Connecting));
        assert!(matches!(next()??, Event::Connected));
        assert!(matches!(next()??, Event::Disconnected));
    }
    Ok(())
}

#[cfg(test)]
fn read_only_rpc(cmd: &portable_pty::CommandBuilder, root: &Path) -> Result<()> {
    use tungstenite::client::IntoClientRequest;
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
        socket.send(Message::text(json!({"id":id,"method":"config/read","params":{"cwd":crate::git::cli_path(root)?,"includeLayers":true}}).to_string()))?;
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
    if replies[0].get(crate::git::cli_path(root)?).is_some() || !root.join(".git").is_file() {
        assert!(replies[0] == replies[1]);
    }
    Ok(())
}
