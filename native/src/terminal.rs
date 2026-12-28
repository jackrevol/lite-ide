mod copy;
pub use copy::Answers;
mod find;
mod ime;
mod wheel;
use anyhow::Result;
use egui::{Color32 as C, Event, ImeEvent, Key, Rect, vec2};
pub use find::Search;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
};
use vt100::{Color, Parser};
use wheel::Wheel;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Codex,
    Shell,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Shell => "셸",
        }
    }
    pub fn command(self) -> CommandBuilder {
        match self {
            Self::Shell => {
                #[cfg(windows)]
                let mut shell = CommandBuilder::new("powershell.exe");
                #[cfg(windows)]
                shell.arg("-NoLogo");
                #[cfg(not(windows))]
                let mut shell = CommandBuilder::new(
                    std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()),
                );
                #[cfg(not(windows))]
                shell.arg("-l");
                shell
            }
            Self::Codex => {
                let mut c = CommandBuilder::new(crate::codex::executable());
                #[cfg(target_os = "macos")]
                c.env("PATH", crate::codex::search_path());
                c.args(["--config", "tui.animations=false"]);
                c
            }
        }
    }
}

pub fn launch_codex(
    root: &Path,
    task: &crate::storage::Task,
    resume: Option<&str>,
    remote: bool,
    prompt: &str,
    images: &[std::path::PathBuf],
) -> Result<CommandBuilder> {
    let mut cmd = Kind::Codex.command();
    if let Some(id) = resume {
        anyhow::ensure!(
            crate::storage::valid_id(id),
            "Codex 대화 ID를 확인해 주세요."
        );
        cmd.get_argv_mut()
            .splice(1..1, ["resume".into(), id.into()]);
    } else {
        cmd.arg("--dangerously-bypass-approvals-and-sandbox");
    }
    if remote {
        cmd.args(["--remote", "unix://"])
    }
    cmd.args(["--cd", crate::git::cli_path(root)?]);
    cmd.args([
        "--config",
        "tui.alternate_screen=\"always\"",
        "--config",
        "tui.fullscreen_transcript=true",
        "--config",
        "tui.mouse_scroll_speed=1.0",
        "--config",
        "features.tui_workspace=false",
    ]);
    cmd.args([
        "--config",
        r#"tui.notifications=["approval-requested","plan-mode-prompt","async-question"]"#,
        "--config",
        r#"tui.notification_method="osc9""#,
        "--config",
        r#"tui.notification_condition="always""#,
    ]);
    if resume.is_none() {
        let agent = &task.agent;
        if agent.style == "delegated" {
            let mut fields = vec![
                "enabled=true".into(),
                "disable_native_tools=false".into(),
                "expose_spawn_agent_model_overrides=true".into(),
            ];
            if let Some(n) = agent.max_concurrent {
                fields.push(format!(
                    "max_concurrent_threads_per_session={}",
                    u64::from(n) + 1
                ));
            }
            let mut hint =
                "메인은 계획과 검수를 맡고 구현과 테스트는 서브에이전트에 위임하세요.".to_string();
            if !agent.model.is_empty() || !agent.effort.is_empty() {
                hint.push_str(" spawn_agent 호출에 fork_turns=none 을 사용하세요.");
            }
            if !agent.model.is_empty() {
                hint.push_str(&format!(" model={}", agent.model));
            }
            if !agent.effort.is_empty() {
                hint.push_str(&format!(" reasoning_effort={}", agent.effort));
            }
            for key in [
                "root_agent_usage_hint_text",
                "multi_agent_mode_hint_text",
                "usage_hint_text",
            ] {
                fields.push(format!("{key}={}", serde_json::to_string(&hint)?));
            }
            cmd.args([
                "--config",
                &format!("features.multi_agent_v2={{{}}}", fields.join(",")),
            ]);
        } else if agent.style == "single" {
            cmd.args(["--config","features.multi_agent=false","--config","features.multi_agent_v2={enabled=true,disable_native_tools=true,max_concurrent_threads_per_session=1}"]);
        }
        if !task.model.is_empty() && !task.model.starts_with('-') {
            cmd.args(["--model", &task.model]);
        }
        if !task.effort.is_empty() {
            cmd.args([
                "--config",
                &format!(
                    "model_reasoning_effort={}",
                    serde_json::to_string(&task.effort)?
                ),
            ]);
        }
        for path in images {
            cmd.arg("--image");
            cmd.arg(path);
        }
        if !prompt.trim().is_empty() {
            cmd.args(["--", prompt]);
        }
    }
    Ok(cmd)
}

#[derive(Default)]
struct Replies(
    Vec<u8>,
    Option<&'static str>,
    Option<(u16, u16, String)>,
    Vec<(String, String)>,
);
impl vt100::Callbacks for Replies {
    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        if let [b"8", _, url, ..] = params {
            let (row, col) = screen.cursor_position();
            if url.is_empty() {
                if let Some((r, c, target)) = self.2.take()
                    && (row, col) > (r, c)
                    && (r..row).all(|line| screen.row_wrapped(line))
                {
                    let label = screen.contents_between(r, c, row, col);
                    if self.3.len() >= 128 {
                        self.3.remove(0);
                    }
                    if !label.trim().is_empty() {
                        self.3.push((label, target));
                    }
                }
            } else if url.len() <= 4096 {
                self.2 = Some((row, col, String::from_utf8_lossy(url).to_string()));
            }
        }
        if let [b"9", body, ..] = params {
            let text = String::from_utf8_lossy(body);
            if text.starts_with("Question: ") {
                self.1 = Some("질문에 답변해 주세요.");
            }
            if text.starts_with("Plan mode prompt: ") {
                self.1 = Some("계획을 확인해 주세요.");
            }
            if [
                "Approval requested: ",
                "Approval requested by ",
                "Codex wants to edit ",
            ]
            .iter()
            .any(|s| text.starts_with(s))
            {
                self.1 = Some("승인을 기다리고 있습니다.");
            }
        }
    }
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if prefix.is_none() && c == 'n' && params == [&[6][..]] {
            let (row, col) = screen.cursor_position();
            self.0
                .extend_from_slice(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
        }
    }
}

// Codex의 여러 줄 입력란은 첫 줄에 ›, 이어지는 줄에 빈 여백이 있습니다.
// 현재 커서와 클릭 위치가 같은 입력란일 때만 클릭을 전달합니다.
fn in_prompt(screen: &vt100::Screen, row: u16) -> bool {
    if !screen.alternate_screen()
        || screen.hide_cursor()
        || screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None
        || screen.mouse_protocol_encoding() != vt100::MouseProtocolEncoding::Sgr
    {
        return false;
    }
    let cursor = screen.cursor_position().0;
    for r in (0..=row.max(cursor)).rev() {
        match screen.cell(r, 0).map(|cell| cell.contents()) {
            Some("›") => return r <= row.min(cursor),
            Some("" | " ") => {}
            _ => return false,
        }
    }
    false
}

fn navigation_key(key: Key, m: egui::Modifiers, application: bool) -> Option<String> {
    let key = match key {
        Key::ArrowLeft if m.mac_cmd => Key::Home,
        Key::ArrowRight if m.mac_cmd => Key::End,
        Key::ArrowUp | Key::ArrowDown if m.mac_cmd => return None,
        _ => key,
    };
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    let suffix = match key {
        Key::ArrowUp => "A",
        Key::ArrowDown => "B",
        Key::ArrowRight => "C",
        Key::ArrowLeft => "D",
        Key::Home => "H",
        Key::End => "F",
        Key::Insert => "2~",
        Key::Delete => "3~",
        Key::PageUp => "5~",
        Key::PageDown => "6~",
        Key::F1 => "P",
        Key::F2 => "Q",
        Key::F3 => "R",
        Key::F4 => "S",
        Key::F5 => "15~",
        Key::F6 => "17~",
        Key::F7 => "18~",
        Key::F8 => "19~",
        Key::F9 => "20~",
        Key::F10 => "21~",
        Key::F11 => "23~",
        Key::F12 => "24~",
        _ => return None,
    };
    Some(if let Some(number) = suffix.strip_suffix('~') {
        if modifier == 1 {
            format!("\x1b[{suffix}")
        } else {
            format!("\x1b[{number};{modifier}~")
        }
    } else if modifier != 1 {
        format!("\x1b[1;{modifier}{suffix}")
    } else if application || matches!(key, Key::F1 | Key::F2 | Key::F3 | Key::F4) {
        format!("\x1bO{suffix}")
    } else {
        format!("\x1b[{suffix}")
    })
}

// PTY 커서에서 시작해 아직 터미널에 반영되지 않은 셀 뒤에 화면 커서를 둡니다.
fn ime_layout(area: Rect, cell: egui::Vec2, mut start: egui::Pos2, width: f32) -> (Rect, Rect) {
    if start.x + width > area.right() && start.y + 2. * cell.y <= area.bottom() {
        start = egui::pos2(area.left(), start.y + cell.y);
    }
    start.x = start.x.min(area.right() - width);
    let preview = Rect::from_min_size(start, vec2(width, cell.y));
    // 삽입점 오른쪽 글자의 첫 획을 가리지 않도록 셀 경계 직전에 그립니다.
    let caret = Rect::from_min_size(
        egui::pos2((preview.right() - 1.).max(area.left()), preview.top()),
        vec2(1., cell.y),
    );
    (preview, caret)
}

pub struct Terminal {
    foreground: Arc<AtomicBool>,
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    inbox: Receiver<Vec<u8>>,
    parser: Parser<Replies>,
    wheel: Wheel,
    composition: String,
    ime_ended: bool,
    echo: ime::Echo,
    pub answers: Answers,
    pub closed: bool,
    pub packets: u64,
    pub waiting: bool,
    selection: Option<((u16, u16), (u16, u16))>,
    root: std::path::PathBuf,
    hovered_path: Option<(String, bool, f64)>,
}

impl Terminal {
    pub fn open(root: &Path, mut command: CommandBuilder, ctx: egui::Context) -> Result<Self> {
        let pair = native_pty_system().openpty(PtySize {
            rows: 36,
            cols: 96,
            ..Default::default()
        })?;
        command.cwd(crate::git::cli_path(root)?);
        // Codex가 비대화형 명령 실행용으로 설정한 값은 새 대화형 PTY에 넘기지 않습니다.
        if command.get_env("CODEX_CI").is_some_and(|v| v == "1") {
            command.env_remove("NO_COLOR");
            command.env_remove("CODEX_CI");
        }
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let (tx, inbox) = mpsc::sync_channel(64);
        let foreground = Arc::new(AtomicBool::new(true));
        let visible = foreground.clone();
        thread::spawn(move || {
            let mut buf = [0; 16384];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            return;
                        }
                        // 즉시 요청은 egui가 두 번 그립니다. PTY 출력은 한 프레임에 모읍니다.
                        let ms = if visible.load(Ordering::Relaxed) {
                            16
                        } else {
                            100
                        };
                        ctx.request_repaint_after(std::time::Duration::from_millis(ms));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            drop(tx);
            ctx.request_repaint();
        });
        let parser =
            Parser::new_with_callbacks(36.try_into()?, 96.try_into()?, 10_000, Replies::default());
        Ok(Self {
            foreground,
            master: pair.master,
            writer,
            inbox,
            child,
            parser,
            wheel: Wheel::default(),
            composition: String::new(),
            ime_ended: false,
            echo: Default::default(),
            answers: Default::default(),
            closed: false,
            packets: 0,
            waiting: false,
            selection: None,
            root: root.to_owned(),
            hovered_path: None,
        })
    }

    pub fn set_foreground(&mut self, visible: bool) {
        if !visible {
            self.echo.clear();
        }
        self.foreground.store(visible, Ordering::Relaxed);
    }
    // 화면에만 보이던 한글을 원래 PTY의 현재 삽입 위치에 한 번만 반영합니다.
    // Enter는 보내지 않으며, 취소된 조합이나 다른 입력기의 후보는 확정하지 않습니다.
    pub fn blur(&mut self) -> Result<Option<String>> {
        self.echo.clear();
        self.ime_ended = false;
        if !self.closed && crate::ime::hangul(&self.composition) {
            self.writer.write_all(self.composition.as_bytes())?;
            return Ok(Some(std::mem::take(&mut self.composition)));
        }
        self.composition.clear();
        Ok(None)
    }
    pub fn receive(&mut self) -> Result<()> {
        let previous = self.packets;
        // Windows에서는 프로세스 종료를 확인한 뒤에도 ConPTY의 마지막 출력이 도착할 수 있습니다.
        loop {
            match self.inbox.try_recv() {
                Ok(buf) => {
                    self.packets += 1;
                    self.parser.process(&buf);
                    let replies = &mut self.parser.callbacks_mut().0;
                    if !replies.is_empty() {
                        if !self.closed {
                            self.writer.write_all(replies)?;
                        }
                        replies.clear()
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    // ConPTY는 자식이 종료되어도 마스터가 열려 있으면 EOF를 보내지 않을 수 있습니다.
                    #[cfg(windows)]
                    if !self.closed && self.child.try_wait()?.is_some() {
                        self.closed = true;
                    }
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !self.closed {
                        self.closed = true;
                        self.child.try_wait()?;
                    }
                    break;
                }
            }
        }
        if previous != self.packets {
            self.echo.sync(self.parser.screen());
        }
        Ok(())
    }
    pub fn alert(&mut self) -> Option<&'static str> {
        let msg = self.parser.callbacks_mut().1.take()?;
        if self.waiting {
            return None;
        }
        self.waiting = true;
        Some(msg)
    }
    pub fn running_pid(&mut self) -> Option<u32> {
        if self.child.try_wait().ok()?.is_some() {
            return None;
        }
        self.child.process_id()
    }
    pub fn pid(&self) -> Option<u32> {
        if self.closed {
            None
        } else {
            self.child.process_id()
        }
    }
    pub fn text(&self) -> String {
        self.parser.screen().contents()
    }
    pub fn composing(&self) -> bool {
        !self.ime_ended && !self.composition.is_empty()
    }
    pub fn route(
        &mut self,
        ctx: &egui::Context,
        event: &Event,
        modifiers: egui::Modifiers,
        kind: Kind,
    ) -> Result<()> {
        if let Event::Key {
            key,
            modifiers: m,
            pressed: true,
            ..
        } = event
        {
            if m.mac_cmd && *key == Key::A {
                let (rows, cols) = self.parser.screen().size();
                self.selection = Some(((0, 0), (rows.get() - 1, cols.get() - 1)));
                return Ok(());
            }
            if *key == Key::Enter && (kind == Kind::Shell || m.mac_cmd || m.alt) {
                return self.input(&Event::Text(if m.alt { "\x1b\r" } else { "\r" }.into()));
            }
            if m.shift && matches!(key, Key::PageUp | Key::PageDown) {
                let screen = self.parser.screen_mut();
                let n = screen.size().0.get() as isize;
                screen.set_scrollback(
                    screen
                        .scrollback()
                        .saturating_add_signed(if *key == Key::PageUp { n } else { -n }),
                );
                return Ok(());
            }
        }
        let copy_key = matches!(event,Event::Key{key:Key::C,modifiers:m,pressed:true,..} if m.ctrl || m.mac_cmd);
        if copy_key || matches!(event, Event::Copy) {
            if let Some((a, b)) = self.selection {
                ctx.copy_text(self.copy_text(Some((a.min(b), a.max(b)))));
                return Ok(());
            }
            if modifiers.shift || matches!(event,Event::Key{modifiers:m,..} if m.shift||m.mac_cmd) {
                return Ok(());
            }
        }
        if matches!(event, Event::Key{key:Key::V,modifiers:m,pressed:true,..} if m.ctrl || m.mac_cmd)
        {
            if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                return self.input(&Event::Paste(text));
            }
            return Ok(());
        }
        self.write_input(event, kind == Kind::Codex)
    }
    pub fn input(&mut self, event: &Event) -> Result<()> {
        self.write_input(event, false)
    }
    fn write_input(&mut self, event: &Event, codex: bool) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        // winit은 확정 문자열 직전에도 Disabled를 보냅니다. 다음 확정 또는
        // 포커스 이동이 도착할 때까지 조합을 보존하고 방향키 잠금만 풉니다.
        if !self.composition.is_empty()
            && (matches!(event, Event::Text(_) | Event::Paste(_))
                || self.ime_ended && matches!(event, Event::Key { pressed: true, .. }))
        {
            self.blur()?;
        }
        let screen = self.parser.screen();
        let text = match event {
            Event::Ime(ImeEvent::Preedit(s)) => {
                self.ime_ended = false;
                self.composition.clone_from(s);
                return Ok(());
            }
            Event::Ime(ImeEvent::Disabled) => {
                if crate::ime::hangul(&self.composition) {
                    self.ime_ended = true;
                } else {
                    self.composition.clear();
                }
                return Ok(());
            }
            Event::Ime(ImeEvent::Commit(s)) if s.is_empty() => return Ok(()),
            Event::Ime(ImeEvent::Commit(s)) | Event::Text(s) => {
                self.ime_ended = false;
                self.composition.clear();
                s.clone()
            }
            Event::Paste(s) => {
                self.composition.clear();
                let value = s
                    .replace("\r\n", "\r")
                    .replace('\n', "\r")
                    .replace('\x1b', "");
                if screen.bracketed_paste() {
                    format!("\x1b[200~{value}\x1b[201~")
                } else {
                    value
                }
            }
            Event::Cut if cfg!(windows) => "\x18".into(),
            Event::Copy if !cfg!(target_os = "macos") => "\x03".into(),
            Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } if self.composition.is_empty()
                // macOS 입력기가 직접 처리한 방향키는 winit이 전달하지 않습니다.
                // 앱까지 전달된 이동 명령은 남은 조합 표시 때문에 차단하지 않습니다.
                || (cfg!(target_os = "macos")
                    && matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End)) =>
            {
                if let Some(sequence) = navigation_key(*key, *m, screen.application_cursor()) {
                    sequence
                } else if m.ctrl
                    && !m.shift
                    && !m.alt
                    && !m.mac_cmd
                    && key.name().len() == 1
                    && key.name().as_bytes()[0].is_ascii_alphabetic()
                {
                    ((key.name().as_bytes()[0] & 31) as char).to_string()
                } else {
                    match key {
                        Key::Enter if cfg!(windows) && (m.ctrl || m.shift) => {
                            let modifier = u8::from(m.ctrl) * 8 + u8::from(m.shift) * 16;
                            self.waiting = false;
                            self.echo.clear();
                            self.writer.write_all(
                                format!(
                                    "\x1b[13;28;13;1;{modifier};1_\x1b[13;28;13;0;{modifier};1_"
                                )
                                .as_bytes(),
                            )?;
                            return Ok(());
                        }
                        Key::Enter if m.ctrl && m.shift => "\x1b[13;6u",
                        Key::Enter if m.ctrl => "\x1b[13;5u",
                        Key::Enter if m.shift => "\x1b[13;2u",
                        Key::Enter => "\r",
                        Key::Tab if m.shift => "\x1b[Z",
                        Key::Tab => "\t",
                        Key::Escape if m.alt => "\x1b\x1b",
                        Key::Escape => "\x1b",
                        Key::Backspace if m.alt => "\x1b\x7f",

                        Key::Backspace if m.ctrl => "\x08",
                        Key::Backspace => "\x7f",
                        Key::Space if m.ctrl => "\x00",
                        Key::Num2 if m.ctrl && m.shift => "\x00",
                        Key::Num3 if m.ctrl => "\x1b",
                        Key::Num4 if m.ctrl => "\x1c",
                        Key::Num5 if m.ctrl => "\x1d",
                        Key::Num6 if m.ctrl => "\x1e",
                        Key::Num7 | Key::Minus if m.ctrl => "\x1f",
                        Key::Num8 if m.ctrl => "\x7f",
                        Key::OpenBracket if m.ctrl => "\x1b",
                        Key::Backslash if m.ctrl => "\x1c",
                        Key::CloseBracket if m.ctrl => "\x1d",
                        _ => return Ok(()),
                    }
                    .into()
                }
            }
            _ => return Ok(()),
        };
        if text == "\r" || text == "\x03" {
            self.waiting = false;
        }
        self.parser.screen_mut().set_scrollback(0);
        self.writer.write_all(text.as_bytes())?;
        if codex && matches!(event, Event::Ime(ImeEvent::Commit(_)) | Event::Text(_)) {
            self.echo
                .sent(self.parser.screen(), &text, matches!(event, Event::Ime(_)));
        } else if matches!(
            event,
            Event::Key {
                key: Key::ArrowLeft | Key::ArrowRight,
                ..
            }
        ) {
            self.echo.move_cursor(self.parser.screen());
        } else {
            self.echo.clear();
        }
        Ok(())
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, kind: Kind) -> Result<()> {
        let (area, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        let area = area.shrink2(vec2(2., 5.));
        let cell = vec2(8., 20.);
        let rows = (area.height() / cell.y).clamp(2., 300.) as u16;
        let cols = (area.width() / cell.x).clamp(10., 500.) as u16;
        let size = (rows.try_into()?, cols.try_into()?);
        if self.parser.screen().size() != size {
            self.echo.clear();
            if !self.closed {
                self.master.resize(PtySize {
                    rows,
                    cols,
                    ..Default::default()
                })?;
            }
            self.parser.set_size(size.0, size.1);
        }
        let point = |p: egui::Pos2| {
            (
                ((p.y - area.min.y) / cell.y).clamp(0., (rows - 1) as f32) as u16,
                ((p.x - area.min.x) / cell.x).clamp(0., (cols - 1) as f32) as u16,
            )
        };
        if response.drag_started()
            && let Some(pos) = ui.input(|i| i.pointer.press_origin())
        {
            self.selection = Some((point(pos), point(pos)));
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((_, end)) = &mut self.selection
        {
            *end = point(pos);
        }
        if response.clicked() {
            self.selection = None;
        }
        let selected = self.selection.map(|(a, b)| (a.min(b), a.max(b)));
        if ui.is_enabled() && response.hovered() {
            if let Some(pos) = response.hover_pos() {
                let (row, col) = point(pos);
                let screen = self.parser.screen();
                let now = ui.input(|i| i.time);
                let target = link_at(screen, row, col, &self.parser.callbacks().3, |path| {
                    // 같은 단어 위에서 매 프레임 파일 시스템을 조회하지 않습니다.
                    if let Some((last, valid, time)) = &self.hovered_path
                        && last == path
                        && now - time < 0.5
                    {
                        return *valid;
                    }
                    let valid = crate::desktop::is_terminal_path(&self.root, path);
                    self.hovered_path = Some((path.to_owned(), valid, now));
                    valid
                });
                if let Some(target) = target {
                    response
                        .clone()
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(&target);
                    if response.clicked() {
                        crate::desktop::open_link(&self.root, &target)?;
                    }
                } else if kind == Kind::Codex
                    && !self.closed
                    && response.clicked_by(egui::PointerButton::Primary)
                    && ui.input(|i| i.modifiers.is_none())
                    && area.contains(pos)
                    && in_prompt(screen, row)
                {
                    let (x, y) = (col + 1, row + 1);
                    self.writer
                        .write_all(format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m").as_bytes())?;
                    self.echo.move_cursor(screen);
                }
                let steps = ui.input(|i| {
                    self.wheel
                        .steps(&i.events, cell.y, screen.alternate_screen())
                });
                if steps != 0 {
                    let screen = self.parser.screen_mut();
                    if !screen.alternate_screen() {
                        screen.set_scrollback(screen.scrollback().saturating_add_signed(steps));
                    } else if !self.closed {
                        wheel::report(screen, self.writer.as_mut(), row, col, steps)?;
                    }
                }
            }
        } else {
            self.wheel = Wheel::default();
        }
        if response.clicked() || response.drag_started() {
            ui.memory_mut(|m| m.stop_text_input());
        }
        let screen = self.parser.screen();
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0, ui.visuals().extreme_bg_color);
        let dark = ui.visuals().dark_mode;
        let font = egui::FontId::monospace(13.);
        // 같은 프레임의 반복 문자는 레이아웃을 공유하고 각 셀의 색상만 적용합니다.
        let mut glyphs = std::collections::HashMap::new();
        let position = |r: u16, c: u16| area.min + vec2(c as f32 * cell.x, r as f32 * cell.y);
        let (y, x) = screen.cursor_position();
        let editing = ui.is_enabled()
            && !self.closed
            && screen.scrollback() == 0
            && !ui.ctx().wants_keyboard_input();
        if !editing {
            self.echo.clear();
        }
        let pending = self.echo.preview();
        let composition = self.composition.as_str();
        let inserting = editing && (!pending.is_empty() || !composition.is_empty());
        let width = if inserting {
            use unicode_width::UnicodeWidthStr;
            (pending.width() + composition.width()) as f32 * cell.x
        } else {
            0.
        };
        let (preview, cursor) = ime_layout(area, cell, position(y, x), width);
        for r in 0..rows {
            for c in 0..cols {
                let Some(ch) = screen.cell(r, c) else {
                    continue;
                };
                if ch.is_wide_continuation()
                    || (!ch.has_contents() && ch.bgcolor() == Color::Default && !ch.inverse())
                {
                    continue;
                }
                let mut fg = color(ch.fgcolor(), ui.visuals().text_color(), dark);
                let mut bg = color(ch.bgcolor(), C::TRANSPARENT, dark);
                if ch.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                    if fg == C::TRANSPARENT {
                        fg = ui.visuals().extreme_bg_color;
                    }
                }
                let mut pos = position(r, c);
                // 조합 중에도 뒤쪽 글자와 속성을 그대로 유지하고 표시 위치만 옮깁니다.
                if inserting && r == y && c >= x && preview.top() == pos.y {
                    pos.x += width;
                }
                let rect =
                    Rect::from_min_size(pos, vec2(if ch.is_wide() { 16. } else { 8. }, cell.y));
                if bg != C::TRANSPARENT {
                    painter.rect_filled(rect, 0, bg);
                }
                if ch.underline() {
                    painter.line_segment([rect.left_bottom(), rect.right_bottom()], (1., fg));
                }
                if ch.has_contents() && ch.contents() != " " {
                    let tint = if ch.dim() {
                        fg.gamma_multiply(0.65)
                    } else {
                        fg
                    };
                    let glyph = glyphs.entry(ch.contents()).or_insert_with(|| {
                        painter.layout_no_wrap(
                            ch.contents().to_owned(),
                            font.clone(),
                            C::PLACEHOLDER,
                        )
                    });
                    let pos =
                        egui::Align2::LEFT_CENTER.anchor_size(rect.left_center(), glyph.size());
                    painter.galley(pos.min, glyph.clone(), tint);
                }
            }
            if let Some(((a, b), (y, x))) = selected
                && r >= a
                && r <= y
            {
                let left = if r == a { b } else { 0 };
                let right = if r == y { x + 1 } else { cols };
                painter.rect_filled(
                    Rect::from_min_max(position(r, left), position(r + 1, right)),
                    0,
                    C::from_rgba_unmultiplied(99, 118, 169, if dark { 85 } else { 51 }),
                );
            }
        }
        if editing {
            let tint = if dark {
                C::from_rgb(161, 180, 238)
            } else {
                C::from_rgb(82, 102, 140)
            };
            if inserting {
                let bg = screen.cell(y, x).map_or(Color::Default, |ch| ch.bgcolor());
                let input_bg = color(bg, ui.visuals().extreme_bg_color, dark);
                painter.rect_filled(preview, 0, input_bg);
                let mut pos = preview.left_center();
                // 확정된 글자와 조합 글자 모두 터미널과 같은 셀 간격을 사용합니다.
                for ch in pending.chars() {
                    painter.text(
                        pos,
                        egui::Align2::LEFT_CENTER,
                        ch,
                        font.clone(),
                        ui.visuals().text_color(),
                    );
                    pos.x +=
                        unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1) as f32 * cell.x;
                }
                if !composition.is_empty() {
                    painter.text(
                        pos,
                        egui::Align2::LEFT_CENTER,
                        composition,
                        font,
                        ui.visuals().text_color(),
                    );
                }
            }
            // egui-winit은 OS의 후보 창 위치에 rect를 사용합니다.
            ui.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    rect: cursor,
                    cursor_rect: cursor,
                })
            });
            if inserting || !screen.hide_cursor() {
                painter.rect_filled(cursor.shrink2(vec2(0., 1.)), 0, tint);
            }
        }
        Ok(())
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn color(value: Color, default: C, dark: bool) -> C {
    match value {
        Color::Default => default,
        Color::Rgb(r, g, b) => C::from_rgb(r, g, b),
        Color::Idx(i @ 0..=15) => {
            let rgb = if dark {
                [
                    0x18181b, 0xe58b88, 0x94c79b, 0xd6be89, 0x91b2e4, 0xc29fd6, 0x8fc7d0, 0xe4e4e7,
                    0x828994, 0xff9499, 0x91efb5, 0xffda93, 0xa4caff, 0xe8c6ff, 0x8eeff6, 0xffffff,
                ]
            } else {
                [
                    0x27272a, 0xb53e3e, 0x357743, 0x8e6d20, 0x365f9d, 0x8655a1, 0x267785, 0xf4f4f5,
                    0x666670, 0x9a2828, 0x29673d, 0x785719, 0x2f5194, 0x75389a, 0x266a7b, 0xffffff,
                ]
            }[i as usize];
            C::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
        }
        Color::Idx(i @ 16..=231) => {
            let n = i - 16;
            let v = |x: u8| if x == 0 { 0 } else { 55 + x * 40 };
            C::from_rgb(v(n / 36), v(n / 6 % 6), v(n % 6))
        }
        Color::Idx(i) => C::from_gray(8 + 10 * (i - 232)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(term: &mut Terminal, marker: &str) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            term.receive()?;
            if term.text().contains(marker) {
                return Ok(());
            }
            anyhow::ensure!(
                !term.closed && Instant::now() < deadline,
                "터미널 출력 대기 실패 {marker}"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn ime_caret_follows_the_preview_and_stays_inside_the_terminal() {
        let area = Rect::from_min_size(egui::Pos2::ZERO, vec2(80., 60.));
        let cell = vec2(8., 20.);
        let pos = egui::pos2(16., 0.);
        assert_eq!(ime_layout(area, cell, pos, 0.).1.right_top(), pos);
        assert_eq!(ime_layout(area, cell, area.min, 0.).1.min, area.min);
        for (start, end) in [
            (pos, egui::pos2(32., 0.)),
            (egui::pos2(72., 0.), egui::pos2(16., 20.)),
            (egui::pos2(72., 40.), egui::pos2(80., 40.)),
        ] {
            let (preview, caret) = ime_layout(area, cell, start, 16.);
            assert_eq!(caret.right_top(), end);
            assert_eq!(caret.right_top(), preview.right_top());
            assert!(area.contains_rect(caret));
        }
    }

    #[cfg(unix)]
    #[test]
    fn ime_insertion_keeps_caret_and_suffix_aligned_across_redraws() -> Result<()> {
        let ctx = egui::Context::default();
        crate::workspace::style(&ctx);
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", "read input"]);
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, ctx.clone())?;
        // PTY 출력을 직접 단계별로 반영해 각 프레임의 커서와 뒤 글자 위치를 비교합니다.
        let render = |term: &mut Terminal| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600., 200.))),
                ..Default::default()
            };
            let frame = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| term.draw(ui, Kind::Codex).unwrap());
            });
            let caret = frame.platform_output.ime.unwrap().cursor_rect;
            let suffix = frame.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == "뒤" => Some(t.pos.x),
                _ => None,
            });
            (caret.right(), suffix)
        };
        render(&mut term);
        term.parser.process("앞뒤\x1b[2D".as_bytes());
        let (base, suffix) = render(&mut term);
        assert_eq!(suffix, Some(base));
        for s in ["ㅎ", "한", "", "한"] {
            term.input(&Event::Ime(ImeEvent::Preedit(s.into())))?;
            let x = if s.is_empty() { base } else { base + 16. };
            assert_eq!(render(&mut term), (x, Some(x)));
        }
        term.route(
            &ctx,
            &Event::Ime(ImeEvent::Commit("한?".into())),
            egui::Modifiers::NONE,
            Kind::Codex,
        )?;
        let end = base + 24.;
        for redraw in ["", "\r앞한뒤\x1b[2D", "\r앞한?뒤\x1b[2D"] {
            term.parser.process(redraw.as_bytes());
            term.echo.sync(term.parser.screen());
            assert_eq!(render(&mut term), (end, Some(end)));
        }
        term.parser.process(b"\x1b[D");
        assert_eq!(render(&mut term), (end - 8., Some(end)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn blur_writes_only_uncancelled_hangul_once_without_submitting() -> Result<()> {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", "read input"]);
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, egui::Context::default())?;
        let written = tempfile::NamedTempFile::new()?;
        term.writer = Box::new(written.reopen()?);
        let mark = |s: &str| Event::Ime(ImeEvent::Preedit(s.into()));
        term.input(&mark("한"))?;
        term.input(&mark(""))?;
        assert!(term.blur()?.is_none());
        for text in ["拼音", "한\r", "글\x1b[D"] {
            term.input(&mark(text))?;
            assert!(term.blur()?.is_none());
        }
        term.input(&mark("한"))?;
        term.input(&Event::Ime(ImeEvent::Disabled))?;
        assert!(std::fs::read(written.path())?.is_empty());
        term.input(&Event::Ime(ImeEvent::Commit("한".into())))?;
        assert!(term.blur()?.is_none());
        term.input(&mark("글"))?;
        assert_eq!(term.blur()?.as_deref(), Some("글"));
        assert!(term.blur()?.is_none());
        term.input(&mark("ㅋ"))?;
        term.input(&Event::Ime(ImeEvent::Disabled))?;
        term.input(&Event::Text("!".into()))?;
        term.input(&mark("끝"))?;
        term.input(&Event::Paste("붙임".into()))?;
        assert_eq!(std::fs::read(written.path())?, "한글ㅋ!끝붙임".as_bytes());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn only_plain_clicks_in_the_active_codex_prompt_move_the_cursor() -> Result<()> {
        use egui::{Modifiers, PointerButton, Pos2, RawInput, pos2};
        let ctx = egui::Context::default();
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", "read input"]);
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, ctx.clone())?;
        let written = tempfile::NamedTempFile::new()?;
        term.writer = Box::new(written.reopen()?);
        let frame = |term: &mut Terminal, kind, events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 200.))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| term.draw(ui, kind).unwrap());
            });
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let click = |pos| {
            vec![
                Event::PointerMoved(pos),
                button(pos, true),
                button(pos, false),
            ]
        };
        let pos = pos2(100., 100.);
        frame(&mut term, Kind::Codex, vec![]);
        term.parser.process(
            "\x1b[?1049h\x1b[5;1H› 첫 번째 문장입니다\r\n  두 번째 줄\r\n─────\x1b[6;5H".as_bytes(),
        );
        frame(&mut term, Kind::Codex, click(pos));
        term.parser.process(b"\x1b[?1003h\x1b[?1006h");
        frame(&mut term, Kind::Shell, click(pos));
        frame(&mut term, Kind::Codex, click(pos2(100., 60.)));
        frame(&mut term, Kind::Codex, click(pos2(100., 140.)));
        frame(
            &mut term,
            Kind::Codex,
            vec![Event::PointerMoved(pos), button(pos, true)],
        );
        let end = pos2(140., 100.);
        frame(&mut term, Kind::Codex, vec![Event::PointerMoved(end)]);
        frame(&mut term, Kind::Codex, vec![button(end, false)]);
        assert!(term.selection.is_some());
        assert!(std::fs::read(written.path())?.is_empty());
        frame(&mut term, Kind::Codex, click(pos));
        assert_eq!(
            std::fs::read(written.path())?,
            b"\x1b[<0;12;5M\x1b[<0;12;5m"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn trackpad_and_wheel_scroll_the_rendered_terminal_once() -> Result<()> {
        use egui::{MouseWheelUnit, Pos2, RawInput};
        let ctx = egui::Context::default();
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", "read input"]);
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, ctx.clone())?;
        let render = |term: &mut Terminal, unit, dy| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 200.))),
                events: vec![
                    Event::PointerMoved(egui::pos2(100., 100.)),
                    Event::MouseWheel {
                        unit,
                        delta: vec2(0., dy),
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| term.draw(ui, Kind::Codex).unwrap());
            });
            term.parser.screen().scrollback()
        };
        render(&mut term, MouseWheelUnit::Point, 0.);
        term.parser.process("line\r\n".repeat(50).as_bytes());
        for _ in 0..19 {
            assert_eq!(render(&mut term, MouseWheelUnit::Point, 1.), 0);
        }
        assert_eq!(render(&mut term, MouseWheelUnit::Point, 1.), 1);
        assert_eq!(render(&mut term, MouseWheelUnit::Line, 1.), 2);
        assert_eq!(render(&mut term, MouseWheelUnit::Point, 0.), 2);
        assert_eq!(render(&mut term, MouseWheelUnit::Line, -1.), 1);

        // Codex와 같은 대체 화면에서 실제 렌더러가 PTY에 쓰는 바이트를 검사합니다.
        let written = tempfile::NamedTempFile::new()?;
        term.writer = Box::new(written.reopen()?);
        term.parser
            .process(b"\x1b[?1049h\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h");
        render(&mut term, MouseWheelUnit::Line, 1.);
        render(&mut term, MouseWheelUnit::Point, -10.);
        render(&mut term, MouseWheelUnit::Point, -10.);
        render(&mut term, MouseWheelUnit::Point, 0.);
        let bytes = std::fs::read(written.path())?;
        assert_eq!(bytes, b"\x1b[<64;12;5M\x1b[<65;12;5M");
        Ok(())
    }

    #[test]
    fn resume_keeps_the_exact_id_and_never_resends_the_prompt() -> Result<()> {
        let task = crate::storage::Task {
            thread: "aaaaaaab-1111-2222-3333-444444444444".into(),
            ..Default::default()
        };
        let cmd = launch_codex(
            &std::env::temp_dir(),
            &task,
            Some(&task.thread),
            true,
            "DO_NOT_SEND",
            &[],
        )?;
        assert_eq!(cmd.get_argv()[1], "resume");
        assert_eq!(cmd.get_argv()[2], task.thread.as_str());
        assert!(!cmd.get_argv().iter().any(|arg| arg == "DO_NOT_SEND"));
        let flag = "--dangerously-bypass-approvals-and-sandbox";
        assert!(!cmd.get_argv().iter().any(|arg| arg == flag));
        let start = launch_codex(&std::env::temp_dir(), &task, None, false, "새 대화", &[])?;
        assert!(start.get_argv().iter().any(|arg| arg == flag));
        for command in [&cmd, &start] {
            assert!(
                command
                    .get_argv()
                    .iter()
                    .any(|arg| arg == "tui.mouse_scroll_speed=1.0")
            );
        }
        Ok(())
    }
    #[test]
    fn xterm_navigation_keeps_modifiers_and_cursor_modes() {
        for (key, m, app, code) in [
            (Key::ArrowDown, egui::Modifiers::NONE, false, "\x1b[B"),
            (Key::ArrowDown, egui::Modifiers::NONE, true, "\x1bOB"),
            (Key::ArrowLeft, egui::Modifiers::CTRL, true, "\x1b[1;5D"),
            (Key::ArrowRight, egui::Modifiers::SHIFT, false, "\x1b[1;2C"),
            (Key::ArrowLeft, egui::Modifiers::MAC_CMD, false, "\x1b[H"),
            (Key::ArrowRight, egui::Modifiers::MAC_CMD, false, "\x1b[F"),
            (Key::Home, egui::Modifiers::ALT, false, "\x1b[1;3H"),
            (Key::Delete, egui::Modifiers::CTRL, false, "\x1b[3;5~"),
            (Key::F1, egui::Modifiers::NONE, false, "\x1bOP"),
            (Key::F12, egui::Modifiers::NONE, false, "\x1b[24~"),
        ] {
            assert_eq!(navigation_key(key, m, app).as_deref(), Some(code));
        }
    }
    #[test]
    fn split_utf8_color_and_cursor_report() {
        let mut p = Parser::new_with_callbacks(
            24.try_into().unwrap(),
            80.try_into().unwrap(),
            64,
            Replies::default(),
        );
        for byte in "\x1b[32m한글\x1b[0m\x1b[6n".as_bytes() {
            p.process(&[*byte]);
        }
        assert_eq!(p.screen().contents(), "한글");
        assert_eq!(p.screen().cell(0, 0).unwrap().fgcolor(), Color::Idx(2));
        assert_eq!(p.callbacks().0, b"\x1b[1;5R");
    }

    #[cfg(windows)]
    #[test]
    fn conpty_accepts_input_and_exits() -> Result<()> {
        let mut cmd = CommandBuilder::new("cmd.exe");
        cmd.args(["/D", "/Q"]);
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, egui::Context::default())?;
        term.input(&Event::Text(
            "echo native-%PROCESSOR_ARCHITECTURE%\r".into(),
        ))?;
        wait_for(&mut term, "native-AMD64")?;
        term.input(&Event::Text("exit\r".into()))?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn codex_parent_does_not_disable_interactive_colors() -> Result<()> {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.env("CODEX_CI", "1");
        cmd.env("NO_COLOR", "1");
        cmd.env("TERM", "dumb");
        cmd.args([
            "-c",
            r#"
            if [ -t 1 ] && [ "$TERM" = xterm-256color ] && [ "$COLORTERM" = truecolor ] &&
               [ -z "$NO_COLOR" ] && [ -z "$CODEX_CI" ]; then
                printf '\033[32mG\033[38;5;196mR\033[38;2;20;50;200mB\033[0m'
            fi
            printf 'done'
        "#,
        ]);
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, egui::Context::default())?;
        wait_for(&mut term, "done")?;
        let fg = |col| term.parser.screen().cell(0, col).unwrap().fgcolor();
        assert_eq!(fg(0), Color::Idx(2));
        assert_eq!(fg(1), Color::Idx(196));
        assert_eq!(fg(2), Color::Rgb(20, 50, 200));
        assert_eq!(fg(3), Color::Default);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn interactive_shell_accepts_input_and_exits() -> Result<()> {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args([
            "-c",
            "printf 'ready\\n'; read answer; printf 'received=%s\\n' \"$answer\"",
        ]);
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, egui::Context::default())?;
        wait_for(&mut term, "ready")?;
        term.input(&Event::Text("한글123\r".into()))?;
        wait_for(&mut term, "received=한글123")?;
        Ok(())
    }

    #[test]
    #[ignore = "로컬 Codex CLI가 필요한 통합 테스트"]
    fn installed_codex_uses_pty() -> Result<()> {
        let mut cmd = Kind::Codex.command();
        cmd.arg("--version");
        let mut term = Terminal::open(&std::env::temp_dir(), cmd, egui::Context::default())?;
        wait_for(&mut term, "codex-cli")
    }
}

#[cfg(test)]
#[test]
#[ignore = "별도 설정 폴더로 설치된 Codex 시작 화면을 확인합니다."]
fn codex_start_screen() -> Result<()> {
    use std::time::{Duration, Instant};
    let path = std::env::temp_dir().join(format!("lite-native-codex-{}", std::process::id()));
    std::fs::create_dir(&path)?;
    let result = (|| -> Result<()> {
        let mut cmd = Kind::Codex.command();
        cmd.env("CODEX_HOME", &path);
        for name in ["OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_ACCESS_TOKEN"] {
            cmd.env_remove(name);
        }
        cmd.args(["--config", "check_for_update_on_startup=false"]);
        let mut term = Terminal::open(&path, cmd, egui::Context::default())?;
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            term.receive()?;
            let screen = term.text();
            if !term.closed
                && screen.contains("Codex")
                && (screen.contains("Sign in")
                    || screen.contains("OpenAI")
                    || screen.contains("Welcome"))
            {
                return Ok(());
            }
            anyhow::ensure!(
                !term.closed && Instant::now() < deadline,
                "Codex 초기 화면 표시 실패"
            );
            thread::sleep(Duration::from_millis(50));
        }
    })();
    std::fs::remove_dir_all(&path)?;
    result
}

fn link_at(
    screen: &vt100::Screen,
    row: u16,
    col: u16,
    osc: &[(String, String)],
    is_path: impl FnOnce(&str) -> bool,
) -> Option<String> {
    // 자동 줄바꿈된 경로만 연결합니다. 명시적으로 개행된 출력은 별도 줄입니다.
    let (rows, cols) = screen.size();
    let mut first = row;
    let mut last = row;
    while first > 0 && screen.row_wrapped(first - 1) {
        first -= 1;
    }
    while last + 1 < rows.get() && screen.row_wrapped(last) {
        last += 1;
    }
    let line = screen.contents_between(first, 0, last, cols.get());
    let before = screen.contents_between(first, 0, row, col);
    find_link(&line, before.len(), osc, is_path)
}

fn find_link(
    line: &str,
    offset: usize,
    osc: &[(String, String)],
    is_path: impl FnOnce(&str) -> bool,
) -> Option<String> {
    if offset >= line.len() {
        return None;
    }
    for (text, url) in osc.iter().rev() {
        if line
            .match_indices(text)
            .any(|(start, _)| (start..start + text.len()).contains(&offset))
        {
            return Some(url.clone());
        }
    }
    let left = line.get(..offset)?;
    let right = line.get(offset..)?;
    let enclosed = [('(', ')'), ('"', '"'), ('\'', '\''), ('`', '`'), ('<', '>')]
        .into_iter()
        .find_map(|(open, close)| {
            let start = left.rfind(open)? + 1;
            if left[start..].contains(close) || open == close && left.matches(open).count() % 2 == 0
            {
                return None;
            }
            Some(&line[start..offset + right.find(close)?])
        });
    let candidate = enclosed
        .unwrap_or_else(|| {
            let start = left.rfind(' ').map_or(0, |i| i + 1);
            let end = offset + right.find(' ').unwrap_or(right.len());
            &line[start..end]
        })
        .trim_matches(['<', '>', '"', '\'', '`', ',', '(', ')']);
    if ["https://", "http://", "file://"]
        .iter()
        .any(|s| candidate.starts_with(s))
    {
        return Some(candidate.into());
    }
    let mut target = candidate
        .rsplit_once("#L")
        .filter(|(_, line)| line.parse::<u32>().is_ok())
        .map_or(candidate, |(path, _)| path);
    for _ in 0..2 {
        if let Some((name, n)) = target.rsplit_once(':')
            && n.parse::<u32>().is_ok()
        {
            target = name;
        }
    }
    (!matches!(target, "" | "." | "..") && is_path(target)).then(|| target.into())
}

#[cfg(test)]
fn test_path(target: &str) -> bool {
    crate::desktop::is_terminal_path(Path::new("."), target)
}

#[cfg(test)]
#[test]
fn fragmented_osc_and_links() {
    let mut p = Parser::new_with_callbacks(
        12.try_into().unwrap(),
        80.try_into().unwrap(),
        64,
        Replies::default(),
    );
    for c in b"\x1b]9;Question: test\x07\x1b]8;;https://example.com\x07example\x1b]8;;\x07" {
        p.process(&[*c]);
    }
    assert!(p.callbacks().1.is_some());
    assert_eq!(
        find_link("example", 1, &p.callbacks().3, test_path).as_deref(),
        Some("https://example.com")
    );
    assert_eq!(
        find_link("문서 (보고서 자료.pdf:15)", 11, &[], test_path).as_deref(),
        Some("보고서 자료.pdf")
    );
    assert!(find_link("x.exe", 0, &[], test_path).is_none());
}

#[cfg(test)]
#[test]
fn worktree_links_include_folders_config_and_html() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    std::fs::create_dir(root.join("build"))?;
    std::fs::write(root.join(".env.local"), "MODE=test")?;
    let is_path = |s: &str| crate::desktop::is_terminal_path(root, s);
    for (line, target) in [
        ("build", "build"),
        ("`build/`", "build/"),
        (".env.local:1", ".env.local"),
        ("(build/결과 보고서.HTML#L10)", "build/결과 보고서.HTML"),
        ("build/index.htm:2:1", "build/index.htm"),
    ] {
        assert_eq!(find_link(line, 2, &[], is_path).as_deref(), Some(target));
    }
    for word in ["문장", "missing/", ".", ""] {
        assert!(find_link(word, 0, &[], is_path).is_none());
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn external_document_links_survive_wrapping_and_spaces() {
    let mut parser = vt100::Parser::new(6.try_into().unwrap(), 16.try_into().unwrap(), 0);
    parser.process("경로 \"../outside/회의 자료.pdf\"\r\n다음 줄".as_bytes());
    for (row, col) in [(0, 7), (1, 2)] {
        assert_eq!(
            link_at(parser.screen(), row, col, &[], test_path).as_deref(),
            Some("../outside/회의 자료.pdf")
        );
    }
    assert!(link_at(parser.screen(), 2, 2, &[], test_path).is_none());
    assert_eq!(
        find_link("~/Documents/code.rs#L23", 5, &[], test_path).as_deref(),
        Some("~/Documents/code.rs")
    );
    assert_eq!(
        find_link("../code.ts:10:2", 4, &[], test_path).as_deref(),
        Some("../code.ts")
    );
}
