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
    Reconnect(usize),
    Launch,
    Prompt,
    Composing,
    Input,
    Insert,
    InsertPreedit,
    InsertSymbol,
    InsertNext,
    InsertDone,
    Question,
    Answer(usize),
    Confirm,
    Diff(usize),
    Back,
    Ignored(usize),
    Shortcut(usize),
    Refocus(usize),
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
    prepared_packets: u64,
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
fn commit_with_key(events: &mut Vec<Event>, text: &str, key: &str) {
    events.push(Event::Ime(egui::ImeEvent::Commit(text.into())));
    #[cfg(target_os = "macos")]
    {
        // 한글을 확정한 키의 문자 이벤트가 생략되는 경우를 재현합니다.
        use crate::macos_ime::{Action, CommitKeys};
        let mut keys = CommitKeys::default();
        let start = events.len() - 1;
        keys.update(
            events,
            start,
            Action::from_text(key).map(|action| (1., action)),
        );
        keys.finish(events);
    }
    #[cfg(not(target_os = "macos"))]
    events.push(Event::Text(key.into()));
}

fn drag(ui: &mut EguiGlow, step: usize, from: Pos2, to: Pos2) {
    let pos = if step == 0 { from } else { to };
    let events = &mut ui.egui_winit.egui_input_mut().events;
    events.push(Event::PointerMoved(pos));
    if step != 1 {
        events.push(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: step == 0,
            modifiers: Modifiers::NONE,
        });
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
            step: if args.len() == 3 && std::env::var_os("LITE_NATIVE_UI_FIXTURE").is_some() {
                Step::Reconnect(0)
            } else {
                Step::Launch
            },
            args,
            commands: None,
            since: Instant::now(),
            prepared_packets: 0,
            packets: 0,
        })
    }
    pub fn prepare(&mut self, ws: &mut Workspace, ui: &mut EguiGlow) -> Result<()> {
        let ctx = ui.egui_ctx.clone();
        if let Step::Reconnect(i) = self.step {
            let point = |x, y| egui::pos2(ctx.content_rect().right() - x, y);
            match i {
                0 => ws.reconnect_fixture(true),
                2 => click(ui, point(18., 96.)),
                5..=7 => drag(ui, i - 5, point(150., 264.), point(150., 178.)),
                8 if egui::Popup::is_any_open(&ctx) => click(ui, point(18., 96.)),
                10..=12 => drag(ui, i - 10, point(137., 96.), point(65., 96.)),
                _ => {}
            }
            return Ok(());
        }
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
        self.prepared_packets = term.packets;
        ensure!(
            !term.text().contains("ANSWER_ERROR"),
            "질문 답변 키가 변경되었습니다. {}",
            term.text()
        );
        ensure!(!term.closed, "테스트 터미널이 종료되었습니다.");
        match self.step {
            Step::Prompt if term.text().contains("codex>") => {
                ui.egui_winit.egui_input_mut().events.extend([
                    Event::Ime(egui::ImeEvent::Enabled),
                    Event::Ime(egui::ImeEvent::Preedit("한".into())),
                ]);
                self.step = Step::Composing;
                ctx.request_repaint();
            }
            Step::Composing => {
                ensure!(
                    term.composing() && !term.text().contains("codex> 한"),
                    "한글 조합 중 조기 전송"
                );
                let events = &mut ui.egui_winit.egui_input_mut().events;
                events.push(Event::Ime(egui::ImeEvent::Disabled));
                commit_with_key(events, "한", "?");
                events.extend([
                    Event::Ime(egui::ImeEvent::Disabled),
                    Event::Ime(egui::ImeEvent::Preedit("글".into())),
                ]);
                #[cfg(not(target_os = "macos"))]
                commit_with_key(events, "글", "1");
                #[cfg(target_os = "macos")]
                crate::hangul::sample(events, &[Key::R, Key::M, Key::F, Key::Num1])?;
                events.extend([
                    Event::Text("23!_".into()),
                    key(Key::R, true),
                    Event::Ime(egui::ImeEvent::Commit("INPUT".into())),
                    key(Key::Enter, false),
                ]);
                self.step = Step::Input;
            }
            Step::Input if term.text().contains("OK") => {
                ensure!(
                    term.text().matches("RETRY").count() == 1
                        && term.text().matches("한?글123!_INPUT").count() == 1,
                    "Ctrl+R 또는 재연결 전후 입력 중복·누락"
                );
                ui.egui_winit
                    .egui_input_mut()
                    .events
                    .extend([Event::Text("/ime-insert".into()), key(Key::Enter, false)]);
                self.step = Step::Insert;
            }
            Step::Insert if term.text().contains("앞뒤") => {
                ui.egui_winit.egui_input_mut().events.extend([
                    Event::Ime(egui::ImeEvent::Enabled),
                    Event::Ime(egui::ImeEvent::Preedit("ㅎ".into())),
                    Event::Ime(egui::ImeEvent::Preedit("한".into())),
                ]);
                self.step = Step::InsertPreedit;
                ctx.request_repaint();
            }
            Step::InsertPreedit => {
                ui.egui_winit.egui_input_mut().events.extend([
                    Event::Ime(egui::ImeEvent::Disabled),
                    Event::Ime(egui::ImeEvent::Commit("한".into())),
                    Event::Text("?".into()),
                ]);
                self.step = Step::InsertSymbol;
                ctx.request_repaint();
            }
            Step::InsertSymbol => {
                ui.egui_winit
                    .egui_input_mut()
                    .events
                    .push(Event::Ime(egui::ImeEvent::Preedit("글".into())));
                self.step = Step::InsertNext;
                ctx.request_repaint();
            }
            Step::InsertNext => {
                let events = &mut ui.egui_winit.egui_input_mut().events;
                events.extend([
                    Event::Ime(egui::ImeEvent::Disabled),
                    Event::Ime(egui::ImeEvent::Commit("글".into())),
                ]);
                #[cfg(target_os = "macos")]
                {
                    use crate::macos_ime::{Action, CommitKeys};
                    let mut keys = CommitKeys::default();
                    let start = events.len() - 1;
                    keys.update(
                        events,
                        start,
                        Some((1., Action::Move(Key::ArrowLeft, Modifiers::NONE))),
                    );
                    keys.finish(events);
                }
                #[cfg(not(target_os = "macos"))]
                events.push(key(Key::ArrowLeft, false));
                events.push(key(Key::ArrowRight, false));
                self.step = Step::InsertDone;
            }
            Step::InsertDone if term.text().contains("앞한?글뒤") => {
                ui.egui_winit
                    .egui_input_mut()
                    .events
                    .extend([Event::Text("/question-keys".into()), key(Key::Enter, false)]);
                self.step = Step::Question;
            }
            Step::Question if term.text().contains("QUESTION_KEYS") => {
                self.step = Step::Answer(0);
                ctx.request_repaint();
            }
            Step::Answer(index) => {
                let events = &mut ui.egui_winit.egui_input_mut().events;
                let sequence = [
                    Key::ArrowDown,
                    Key::ArrowUp,
                    Key::ArrowRight,
                    Key::ArrowLeft,
                    Key::Tab,
                    Key::Tab,
                    Key::Escape,
                    Key::Num2,
                    Key::Space,
                    Key::Enter,
                    Key::Enter,
                ];
                let mut event = key(sequence[index], false);
                if let Event::Key { modifiers, .. } = &mut event {
                    modifiers.shift = index == 5 || index == 9;
                }
                events.push(event);
                if index == 7 {
                    events.push(Event::Text("2".into()));
                }
                if index == 8 {
                    events.push(Event::Text(" ".into()));
                }
                self.step = if index + 1 == sequence.len() {
                    Step::Confirm
                } else {
                    Step::Answer(index + 1)
                };
                ctx.request_repaint();
            }
            Step::Confirm if term.text().contains("ANSWER_OK") => {
                ui.egui_winit.egui_input_mut().events.extend([
                    Event::Ime(egui::ImeEvent::Commit("탭전".into())),
                    Event::Ime(egui::ImeEvent::Preedit("환".into())),
                ]);
                click(ui, ws.diff_button.context("변경된 파일이 없습니다.")?);
                self.step = Step::Diff(0);
            }
            Step::Diff(i) => {
                if i == 0 {
                    ui.egui_winit
                        .egui_input_mut()
                        .events
                        .push(Event::Ime(egui::ImeEvent::Disabled));
                }
                if i == 12 {
                    ensure!(
                        ws.tab() == Tab::Terminal(Kind::Codex),
                        "마지막 파일 탭 닫기 실패"
                    );
                    click(ui, ws.diff_button.context("변경 파일이 없습니다.")?);
                } else {
                    ensure!(ws.tab() == Tab::Diff, "파일 탭 전환 실패 {i}");
                    if i == 0 && ws.second_file.is_none() || i == 13 {
                        click(ui, ws.codex_button.context("Codex 탭이 없습니다.")?);
                        self.step = Step::Back;
                        return Ok(());
                    }
                    match i {
                        0 => click(ui, ws.second_file.unwrap()),
                        2 | 4 | 6 if ws.second_file.is_some() => {
                            let first = ws.diff_button.context("변경 파일 위치가 없습니다.")?;
                            let pos = match i {
                                2 => first,
                                4 => egui::pos2(18., 92.),
                                _ => first - egui::vec2(60., 29.),
                            };
                            ui.egui_winit
                                .egui_input_mut()
                                .events
                                .push(Event::PointerMoved(pos));
                        }
                        8 => click(
                            ui,
                            ws.active_close().context("파일 탭 닫기 버튼이 없습니다.")?,
                        ),
                        11 => {
                            ensure!(ws.first_file_active(), "인접 파일로 돌아오지 않았습니다.");
                            click(
                                ui,
                                ws.active_close().context("남은 탭 닫기 버튼이 없습니다.")?,
                            );
                        }
                        _ => {}
                    }
                }
                self.step = Step::Diff(i + 1);
            }
            Step::Ignored(i) => {
                let (folder, child, expanded) = ws.ignored_fixture();
                match i {
                    0 => ensure!(
                        !expanded && child.is_none(),
                        "무시 폴더가 기본으로 펼쳐졌습니다."
                    ),
                    2 => ui
                        .egui_winit
                        .egui_input_mut()
                        .events
                        .push(Event::PointerMoved(
                            folder.context("통합 목록에 무시 폴더가 없습니다.")?,
                        )),
                    4 => click(ui, folder.context("무시된 폴더가 없습니다.")?),
                    6 => {
                        ensure!(expanded, "무시된 폴더 펼치기 실패");
                        if child.is_none() {
                            ctx.request_repaint_after(Duration::from_millis(16));
                            return Ok(());
                        }
                    }
                    7 => click(ui, child.context("무시된 파일이 없습니다.")?),
                    9 => {
                        ensure!(ws.tab() == Tab::Diff, "무시된 파일 미리보기 실패");
                        click(ui, ws.active_close().context("미리보기 닫기 버튼 누락")?);
                    }
                    11 => click(ui, folder.context("폴더 접기 버튼이 없습니다.")?),
                    13 => ensure!(!expanded && child.is_none(), "무시된 폴더 접기 실패"),
                    14 => {
                        ensure!(
                            ws.first_file_active(),
                            "미리보기 닫기 후 이전 파일이 사라졌습니다."
                        );
                        click(ui, ws.codex_button.context("Codex 탭이 없습니다.")?);
                    }
                    16 => ensure!(
                        ws.tab() == Tab::Terminal(Kind::Codex),
                        "미리보기 후 터미널 복귀 실패"
                    ),
                    _ => {}
                }
                self.step = Step::Ignored(i + 1);
            }
            Step::Shortcut(i) => {
                ws.usage_fixture(i, &ctx);
                let mut event = match i {
                    0 | 1 => Some(key(Key::B, true)),
                    2 => Some(key(Key::Comma, false)),
                    6 | 11 | 16 | 21 | 37 => Some(key(Key::Escape, false)),
                    7 => Some(key(Key::N, true)),
                    12 => Some(key(Key::K, false)),
                    17 => Some(key(Key::F, true)),
                    18 => Some(Event::Text("codex>".into())),
                    19 | 20 => Some(key(Key::Enter, false)),
                    _ => None,
                };
                if let Some(Event::Key { modifiers, .. }) = &mut event {
                    if i <= 1 || i == 20 {
                        modifiers.shift = true;
                    }
                    if i == 2 || i == 12 {
                        modifiers.mac_cmd = true;
                        modifiers.command = true;
                    }
                }
                let raw = ui.egui_winit.egui_input_mut();
                raw.modifiers.shift = i == 20;
                raw.events.extend(event);
                match i {
                    8 => raw.events.extend([
                        Event::Text("입력을 확인합니다.".into()),
                        key(Key::Home, false),
                    ]),
                    9 => raw.events.extend([
                        Event::Ime(egui::ImeEvent::Enabled),
                        Event::Ime(egui::ImeEvent::Preedit("ㅎ".into())),
                        Event::Ime(egui::ImeEvent::Preedit("한".into())),
                    ]),
                    10 => {
                        #[cfg(not(target_os = "macos"))]
                        commit_with_key(&mut raw.events, "한글", "0");
                        #[cfg(target_os = "macos")]
                        crate::hangul::sample(
                            &mut raw.events,
                            &[Key::G, Key::K, Key::S, Key::R, Key::M, Key::F, Key::Num0],
                        )?;
                        raw.events.extend([
                            Event::Ime(egui::ImeEvent::Disabled),
                            Event::Text("01? ".into()),
                            key(Key::ArrowLeft, false),
                            key(Key::Backspace, false),
                        ]);
                    }
                    _ => {}
                }
            }
            Step::Refocus(i) => {
                match i {
                    0 => ui.egui_winit.egui_input_mut().events.extend([
                        Event::Ime(egui::ImeEvent::Commit("검".into())),
                        Event::Ime(egui::ImeEvent::Preedit("색".into())),
                        key(Key::F, true),
                    ]),
                    1 => {
                        ensure!(ctx.wants_keyboard_input(), "검색창 포커스 누락");
                        ui.egui_winit.egui_input_mut().events.extend([
                            Event::Ime(egui::ImeEvent::Commit("색".into())),
                            Event::Text("find-only".into()),
                            Event::Ime(egui::ImeEvent::Preedit("글".into())),
                        ]);
                    }
                    2 => {
                        // 다른 창에서 돌아온 직후, 닫히지 않은 메뉴와 검색 입력란이 있는 상태에서
                        // 터미널을 누르고 버튼을 놓기 전에 첫 글자를 입력합니다.
                        egui::Popup::open_id(&ctx, egui::Id::new("before-app-switch"));
                        ui.egui_winit
                            .egui_input_mut()
                            .events
                            .push(Event::WindowFocused(true));
                        click(ui, ctx.content_rect().center());
                        let events = &mut ui.egui_winit.egui_input_mut().events;
                        events.insert(events.len() - 1, Event::Text("FO".into()));
                        events.extend([key(Key::ArrowLeft, false), Event::Text("CUS_".into())]);
                    }
                    3 => {
                        ensure!(
                            !ctx.wants_keyboard_input(),
                            "터미널 클릭 후 검색창에 포커스가 남았습니다."
                        );
                        ui.egui_winit.egui_input_mut().events.extend([
                            Event::Ime(egui::ImeEvent::Commit("복".into())),
                            Event::Ime(egui::ImeEvent::Preedit("귀".into())),
                        ]);
                    }
                    4 => {
                        ensure!(term.composing(), "검색 후 터미널 클릭 시 입력 누락");
                        ui.egui_winit.egui_input_mut().events.extend([
                            Event::Ime(egui::ImeEvent::Disabled),
                            Event::WindowFocused(false),
                            Event::WindowFocused(true),
                            key(Key::Enter, false),
                        ]);
                        self.since = Instant::now();
                    }
                    _ => {
                        ensure!(!term.composing(), "창 전환 후 조합 상태가 남았습니다.");
                        let output = term.text();
                        ensure!(
                            !output.contains("find-only"),
                            "검색어가 터미널로 전송되었습니다."
                        );
                        if !output.contains("codex> 탭전환검색FOCUS_복귀\nOK") {
                            ensure!(
                                self.since.elapsed() < Duration::from_secs(3),
                                "탭·창 전환 후 한글 누락 또는 중복 · {output}"
                            );
                            return Ok(());
                        }
                        ui.egui_winit
                            .egui_input_mut()
                            .events
                            .push(key(Key::Escape, false));
                    }
                }
                self.step = if i < 5 {
                    Step::Refocus(i + 1)
                } else {
                    Step::Capture
                };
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

    fn screenshot(&self, ui: &EguiGlow, size: [u32; 2], view: &str) -> Result<()> {
        if let Some(path) = self.args.get(2) {
            let name = std::path::Path::new(path).with_extension(format!("{view}.png"));
            let pixels = ui.painter.read_screen_rgba(size);
            let mut encoder = png::Encoder::new(std::fs::File::create(name)?, size[0], size[1]);
            encoder.set_color(png::ColorType::Rgba);
            encoder.write_header()?.write_image_data(pixels.as_raw())?;
        }
        Ok(())
    }
    pub fn verify(&mut self, ws: &mut Workspace, ui: &EguiGlow, size: [u32; 2]) -> Result<bool> {
        match self.step {
            // prepare 이후 같은 프레임의 draw에서 받은 응답도 다음 단계에서 확인합니다.
            Step::Prompt
            | Step::Input
            | Step::Insert
            | Step::InsertDone
            | Step::Question
            | Step::Confirm
                if ws.codex()?.packets != self.prepared_packets =>
            {
                ui.egui_ctx.request_repaint();
            }
            Step::Composing => self.screenshot(ui, size, "ime")?,
            Step::InsertPreedit => self.screenshot(ui, size, "ime-insert")?,
            Step::InsertSymbol => self.screenshot(ui, size, "ime-symbol")?,
            Step::InsertNext => self.screenshot(ui, size, "ime-next")?,
            Step::Reconnect(i) => {
                if i == 4 {
                    ensure!(
                        egui::Popup::is_any_open(&ui.egui_ctx),
                        "저장소 목록 열기 실패"
                    );
                    self.screenshot(ui, size, "repositories")?;
                }
                if i == 8 {
                    ensure!(
                        ws.fixture_first_subrepo().as_deref() == Some("tools"),
                        "전체 저장소 드래그 실패"
                    );
                }
                if i == 13 {
                    ensure!(
                        ws.fixture_first_subrepo().as_deref() == Some("api"),
                        "서브레포 탭 드래그 실패"
                    );
                }
                if i < 13 {
                    self.step = Step::Reconnect(i + 1);
                } else {
                    self.screenshot(ui, size, "reconnect")?;
                    ws.reconnect_fixture(false);
                    self.step = Step::Launch;
                }
                ui.egui_ctx.request_repaint();
            }
            Step::Back => {
                ensure!(
                    !ws.codex()?.composing(),
                    "다른 탭에서 끝난 한글 조합이 터미널에 남았습니다."
                );
                ensure!(
                    ws.tab() == Tab::Terminal(Kind::Codex)
                        && ws.codex()?.text().contains("한?글123!_INPUT"),
                    "탭 복귀 후 출력 유실"
                );
                self.step = if std::env::var_os("LITE_NATIVE_UI_FIXTURE").is_some()
                    && self.args.len() == 3
                {
                    Step::Ignored(0)
                } else if self.args.len() == 3 {
                    Step::Shortcut(0)
                } else {
                    Step::Capture
                };
                ui.egui_ctx.request_repaint();
            }
            Step::Ignored(i) => {
                match i {
                    4 => self.screenshot(ui, size, "ignored")?,
                    9 => self.screenshot(ui, size, "ignored-folder")?,
                    17 => self.step = Step::Shortcut(0),
                    _ => {}
                }
                ui.egui_ctx.request_repaint();
            }
            Step::Shortcut(i) => {
                let expected = match i {
                    0 => "hidden",
                    2..=5 => "settings",
                    7..=10 => "new-task",
                    12..=15 => "jump",
                    17..=20 => "search",
                    24..=30 | 37 => "limits",
                    31..=36 => "history",
                    _ => "terminal",
                };
                let got = ws.fixture_view();
                ensure!(
                    got == expected,
                    "단축키 검사 {i} · 기대 {expected}, 실제 {got}"
                );
                if i == 9 || i == 10 {
                    let purpose = ws.fixture_purpose().context("목적 입력란이 없습니다.")?;
                    let expected = if i == 9 {
                        "한입력을 확인합니다."
                    } else {
                        "한글001 입력을 확인합니다."
                    };
                    ensure!(
                        purpose == expected,
                        "새 작업 한글 입력 실패 {i} · {purpose:?}"
                    );
                    if i == 9 {
                        self.screenshot(ui, size, "new-task-ime")?;
                    }
                }
                if (18..=20).contains(&i) {
                    let (current, total) =
                        ws.search_result().context("터미널 검색 결과가 없습니다.")?;
                    ensure!(
                        current == if i == 19 { 2 } else { 1 } && total >= 2,
                        "검색 결과 이동 실패 {i} · {current}/{total}"
                    );
                }
                if matches!(i, 5 | 10 | 15 | 20 | 30 | 36) {
                    self.screenshot(ui, size, expected)?;
                }
                self.step = if i < 41 {
                    Step::Shortcut(i + 1)
                } else {
                    Step::Refocus(0)
                };
                ui.egui_ctx.request_repaint();
            }
            Step::Refocus(_) => ui.egui_ctx.request_repaint_after(Duration::from_millis(20)),
            Step::Capture => {
                ensure!(ws.search_result().is_none(), "Esc로 터미널 검색 닫기 실패");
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
            Step::Diff(i) => {
                match i {
                    4 => self.screenshot(ui, size, "file-hover")?,
                    6 => self.screenshot(ui, size, "project-hover")?,
                    8 => self.screenshot(ui, size, "diff")?,
                    _ => {}
                }
                ui.egui_ctx.request_repaint();
            }
            _ => {}
        }
        Ok(false)
    }
}
