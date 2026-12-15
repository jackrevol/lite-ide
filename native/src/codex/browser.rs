// 고정 버전의 tools/list는 가벼운 Rust 프로세스에서 응답합니다.
// 실제 브라우저를 사용하는 동안에만 각 세션에 독립적인 Playwright를 연결합니다.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, SyncSender},
    thread,
    time::Duration,
};

const TOOLS: &str = include_str!("playwright-tools.json");

pub(super) fn validate(browser: &str) -> Result<()> {
    ensure!(
        matches!(browser, "chrome" | "msedge"),
        "브라우저 설정을 확인해 주세요."
    );
    Ok(())
}

pub(super) fn playwright(browser: &str, dir: &Path) -> Result<Command> {
    validate(browser)?;
    let mut args = vec![];
    let mut bins = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect::<Vec<_>>();
    #[cfg(not(windows))]
    bins.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    #[cfg(windows)]
    if let Some(base) = std::env::var_os("ProgramFiles") {
        bins.push(std::path::PathBuf::from(base).join("nodejs"));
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
    let mut child = crate::jobs::command(command);
    child.args(args);
    Ok(child)
}

enum Event {
    Client(Value),
    Server(u32, Value),
    Closed(u32),
    Exit,
}

struct Worker {
    child: Child,
    pending: Vec<Value>,
    close_id: Option<Value>,
    closed: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // stdin을 먼저 닫아 Playwright가 격리된 브라우저까지 정리하게 합니다.
        drop(self.child.stdin.take());
        for _ in 0..50 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Worker {
    fn start(browser: &str, dir: &Path, init: &Value, tx: SyncSender<Event>) -> Result<Self> {
        let child = playwright(browser, dir)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Playwright를 실행하지 못했습니다. Node.js와 npm 설치를 확인해 주세요.")?;
        let mut worker = Self {
            child,
            pending: vec![],
            close_id: None,
            closed: false,
        };
        let pid = worker.child.id();
        let output = worker.child.stdout.take().unwrap();
        let (ready, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut initialized = false;
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if !initialized {
                    if msg["id"] == "lite-ide-init" {
                        if ready.send(msg).is_err() {
                            return;
                        }
                        initialized = true;
                    }
                } else if tx.send(Event::Server(pid, msg)).is_err() {
                    return;
                }
            }
            drop(ready);
            let _ = tx.send(Event::Closed(pid));
        });
        worker.write(
            &json!({"jsonrpc":"2.0","method":"initialize","id":"lite-ide-init","params":init}),
        )?;
        let reply = rx.recv_timeout(Duration::from_secs(25)).map_err(|err| match err {
            mpsc::RecvTimeoutError::Timeout => anyhow::anyhow!("Playwright 초기화가 25초를 초과했습니다."),
            mpsc::RecvTimeoutError::Disconnected => anyhow::anyhow!("Playwright 시작에 실패했습니다. Node.js와 npm 설치 상태, 첫 실행 시 네트워크 연결을 확인해 주세요."),
        })?;
        ensure!(
            reply["result"].is_object(),
            "Playwright 초기화 실패 {}",
            reply["error"]
        );
        worker.write(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(worker)
    }

    fn write(&mut self, msg: &Value) -> Result<()> {
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(input, "{msg}")?;
        input.flush()?;
        Ok(())
    }

    fn forward(&mut self, msg: &Value) -> Result<()> {
        if let Some(id) = msg.get("id").filter(|_| msg.get("method").is_some()) {
            self.pending.push(id.clone());
            if msg["method"] == "tools/call" {
                self.closed = false;
                self.close_id = (msg["params"]["name"] == "browser_close").then(|| id.clone());
            }
        }
        self.write(msg)
    }

    fn finished(&mut self, reply: &Value) -> bool {
        let Some(id) = reply.get("id").filter(|_| reply.get("method").is_none()) else {
            return false;
        };
        self.pending.retain(|pending| pending != id);
        if self.close_id.as_ref() == Some(id) {
            self.close_id = None;
            self.closed = reply["result"].is_object() && reply["result"]["isError"] != true;
        }
        // 닫기와 동시에 요청한 목록 조회 등의 응답도 끝까지 전달합니다.
        self.closed && self.pending.is_empty()
    }
}

fn fail(id: &Value, reason: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":reason}})
}

pub fn serve(browser: &str, dir: &Path) -> Result<()> {
    validate(browser)?;
    let (tx, rx) = mpsc::sync_channel(16);
    let client = tx.clone();
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(msg) = serde_json::from_str(&line)
                && client.send(Event::Client(msg)).is_err()
            {
                return;
            }
        }
        let _ = client.send(Event::Exit);
    });
    let mut out = io::stdout().lock();
    let mut init = Value::Null;
    let mut worker: Option<Worker> = None;
    while let Ok(event) = rx.recv() {
        let reply = match event {
            Event::Exit => break,
            Event::Client(msg) => {
                let id = &msg["id"];
                match msg["method"].as_str() {
                    Some("initialize") => {
                        init = msg["params"].clone();
                        json!({"jsonrpc":"2.0","id":id,"result":{
                            "protocolVersion":init["protocolVersion"].as_str().unwrap_or("2024-11-05"),
                            "capabilities":{"tools":{"listChanged":true}},
                            "serverInfo":{"name":"lite-ide-browser","version":env!("CARGO_PKG_VERSION")}
                        }})
                    }
                    Some("ping") => json!({"jsonrpc":"2.0","id":id,"result":{}}),
                    Some("tools/list") if worker.is_none() => {
                        let tools: Value = serde_json::from_str(TOOLS)?;
                        json!({"jsonrpc":"2.0","id":id,"result":tools})
                    }
                    _ => {
                        if worker.is_none() && msg["method"] == "tools/call" && !id.is_null() {
                            match Worker::start(browser, dir, &init, tx.clone()) {
                                Ok(w) => worker = Some(w),
                                Err(err) => {
                                    writeln!(out, "{}", fail(id, &format!("{err:#}")))?;
                                    out.flush()?;
                                    continue;
                                }
                            }
                        }
                        if let Some(w) = &mut worker {
                            if let Err(err) = w.forward(&msg) {
                                for id in &w.pending {
                                    writeln!(out, "{}", fail(id, &err.to_string()))?;
                                }
                                out.flush()?;
                                worker = None;
                            }
                            continue;
                        }
                        if id.is_null() {
                            continue;
                        }
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                    }
                }
            }
            Event::Server(pid, msg) => {
                let Some(w) = worker.as_mut().filter(|w| w.child.id() == pid) else {
                    continue;
                };
                if w.finished(&msg) {
                    worker = None;
                }
                msg
            }
            Event::Closed(pid) => {
                if let Some(w) = worker.take_if(|w| w.child.id() == pid) {
                    for id in &w.pending {
                        writeln!(out, "{}", fail(id, "Playwright 연결이 종료되었습니다."))?;
                    }
                    out.flush()?;
                }
                continue;
            }
        };
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}
