use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};

struct Client(Child, Receiver<String>);

impl Drop for Client {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

impl Client {
    fn open(dir: &Path, browser: &str, path: Option<&Path>) -> Result<Self> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lite-ide-native"));
        if let Some(path) = path {
            cmd.env("PATH", path);
        }
        let mut child = cmd
            .args(["--browser-mcp", browser])
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut client = Self(child, rx);
        client.call("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}))?;
        writeln!(
            client.0.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )?;
        Ok(client)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        writeln!(
            self.0.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","method":method,"params":params,"id":method})
        )?;
        loop {
            let line = self
                .1
                .recv_timeout(Duration::from_secs(30))
                .context("MCP 응답 시간 초과")?;
            let reply: Value = serde_json::from_str(&line)?;
            if reply["id"] != method {
                continue;
            }
            ensure!(
                reply["error"].is_null() && reply["result"]["isError"] != true,
                "{reply}"
            );
            return Ok(reply["result"].clone());
        }
    }
}

#[cfg(unix)]
#[test]
fn discovery_never_runs_node_and_a_failed_start_can_retry() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir()?;
    let node = dir.path().join("node");
    fs::write(&node, "#!/bin/sh\necho start >> \"$0.log\"\nexit 1\n")?;
    fs::set_permissions(&node, fs::Permissions::from_mode(0o755))?;
    // CI에는 node_modules가 없어도 가짜 node로 npx 진입점을 실행합니다.
    let npm = dir.path().join("node_modules/npm/bin");
    fs::create_dir_all(&npm)?;
    fs::write(npm.join("npx-cli.js"), "")?;
    let log = node.with_extension("log");
    let mut client = Client::open(dir.path(), "msedge", Some(dir.path()))?;
    for i in 0..2 {
        let tools = client.call("tools/list", json!({}))?;
        assert!(
            tools["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "browser_navigate")
        );
        client.call("ping", json!({}))?;
        if i == 0 {
            assert!(!log.exists());
        }
        let err = client
            .call(
                "tools/call",
                json!({"name":"browser_snapshot","arguments":{}}),
            )
            .unwrap_err();
        assert!(err.to_string().contains("Playwright"));
        assert_eq!(fs::read_to_string(&log)?.lines().count(), i + 1);
    }
    Ok(())
}

#[test]
#[ignore = "로컬 Chrome과 Playwright MCP 필요"]
fn browser_probe_reopens_and_matches_the_pinned_catalog() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut client = Client::open(dir.path(), "chrome", None)?;
    let catalog = client.call("tools/list", json!({}))?;
    for _ in 0..2 {
        client.call(
            "tools/call",
            json!({"name":"browser_navigate","arguments":{"url":"about:blank"}}),
        )?;
        assert_eq!(catalog, client.call("tools/list", json!({}))?);
        client.call("tools/call", json!({"name":"browser_close","arguments":{}}))?;
        client.call("ping", json!({}))?;
    }
    Ok(())
}
