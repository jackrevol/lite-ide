// 숨김 창에서도 실제 렌더러와 PTY를 사용합니다. 테스트 입력은 이 창의 egui 큐에만 넣습니다.
use crate::{
    terminal::Kind,
    workspace::{Tab, Workspace},
};
use anyhow::{Context, Result, ensure};
use egui::{Event, Key, Modifiers, Pos2};
use egui_glow::EguiGlow;
use std::{
    ffi::OsString,
    io::{self, BufRead},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

enum Step {
    Launch,
    Prompt,
    Input,
    Diff,
    Back,
    Capture,
    Idle,
    Streaming,
    Stop,
}
pub struct Benchmark {
    args: Vec<OsString>,
    step: Step,
    commands: Option<Receiver<String>>,
    since: Instant,
    packets: u64,
}
fn key(key: Key, ctrl: bool) -> Event {
    Event::Key {
        key,
        pressed: true,
        physical_key: None,
        repeat: false,
        modifiers: Modifiers {
            ctrl,
            ..Default::default()
        },
    }
}
fn click(ui: &mut EguiGlow, pos: Pos2) {
    let events = &mut ui.egui_winit.egui_input_mut().events;
    events.push(Event::PointerMoved(pos));
    for pressed in [true, false] {
        events.push(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        })
    }
}
impl Benchmark {
    pub fn new(args: Vec<OsString>) -> Result<Self> {
        ensure!(
            (2..=3).contains(&args.len()),
            "--benchmark <worktree> <node> <fixture> [png]"
        );
        Ok(Self {
            args,
            step: Step::Launch,
            commands: None,
            since: Instant::now(),
            packets: 0,
        })
    }
    pub fn prepare(&mut self, ws: &mut Workspace, ui: &mut EguiGlow) -> Result<()> {
        let ctx = ui.egui_ctx.clone();
        if matches!(self.step, Step::Launch) {
            if std::env::var_os("LITE_NATIVE_UI_FIXTURE").is_some() {
                ws.fixture();
            }
            let mut command = portable_pty::CommandBuilder::new(&self.args[0]);
            command.arg(&self.args[1]);
            command.args(["start", "", "[]", ""]);
            ws.start(Kind::Codex, command, &ctx)?;
            let (tx, rx) = mpsc::channel();
            self.commands = Some(rx);
            let wake = ctx.clone();
            thread::spawn(move || {
                for s in io::stdin().lock().lines().map_while(Result::ok) {
                    if tx.send(s).is_err() {
                        return;
                    }
                    wake.request_repaint();
                }
                let _ = tx.send("stop".into());
                wake.request_repaint();
            });
            self.step = Step::Prompt;
        }
        let input = self.commands.as_ref().and_then(|rx| rx.try_recv().ok());
        let term = ws.codex()?;
        ensure!(!term.closed, "테스트 터미널이 종료되었습니다.");
        match self.step {
            Step::Prompt if term.text().contains("codex>") => {
                ui.egui_winit.egui_input_mut().events.extend([
                    Event::Ime(egui::ImeEvent::Commit("검증_INPUT".into())),
                    key(Key::Enter, false),
                ]);
                self.step = Step::Input;
            }
            Step::Input if term.text().contains("OK") => {
                ensure!(
                    term.text().matches("검증_INPUT").count() == 1,
                    "한글 입력 중복 또는 누락"
                );
                click(ui, ws.diff_button.context("변경된 파일이 없습니다.")?);
                self.step = Step::Diff;
            }
            Step::Diff => {
                ensure!(ws.tab() == Tab::Diff, "파일 탭 전환 실패");
                click(ui, ws.codex_button.context("Codex 탭이 없습니다.")?);
                self.step = Step::Back;
            }
            Step::Idle if input.as_deref() == Some("start") => {
                self.packets = term.packets;
                ui.egui_winit
                    .egui_input_mut()
                    .events
                    .extend([Event::Text("/slow".into()), key(Key::Enter, false)]);
                self.step = Step::Streaming;
            }
            Step::Streaming if input.as_deref() == Some("stop") => {
                ui.egui_winit
                    .egui_input_mut()
                    .events
                    .push(key(Key::C, true));
                self.step = Step::Stop;
            }
            _ => {}
        }
        ensure!(
            self.since.elapsed() < Duration::from_secs(90),
            "숨김 테스트 시간 초과"
        );
        Ok(())
    }

    pub fn verify(&mut self, ws: &mut Workspace, ui: &EguiGlow, size: [u32; 2]) -> Result<bool> {
        match self.step {
            Step::Back => {
                ensure!(
                    ws.tab() == Tab::Terminal(Kind::Codex)
                        && ws.codex()?.text().contains("검증_INPUT"),
                    "탭 복귀 후 출력 유실"
                );
                self.step = Step::Capture;
                ui.egui_ctx.request_repaint();
            }
            Step::Capture => {
                if let Some(path) = self.args.get(2) {
                    let pixels = ui.painter.read_screen_rgba(size);
                    ensure!(
                        pixels.pixels.iter().any(|p| p.g() > 160),
                        "렌더링 검증 실패"
                    );
                    let mut encoder =
                        png::Encoder::new(std::fs::File::create(path)?, size[0], size[1]);
                    encoder.set_color(png::ColorType::Rgba);
                    encoder.write_header()?.write_image_data(pixels.as_raw())?;
                }
                println!("READY {} {}", size[0], size[1]);
                self.step = Step::Idle;
            }
            Step::Stop if ws.codex()?.text().contains("INTERRUPTED") => {
                println!("DONE {}", ws.codex()?.packets - self.packets);
                return Ok(true);
            }
            Step::Diff => ui.egui_ctx.request_repaint(),
            _ => {}
        }
        Ok(false)
    }
}
