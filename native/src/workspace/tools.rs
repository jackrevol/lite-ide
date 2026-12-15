use super::*;
use crate::jobs::{Job, Process};
use crate::storage::Preferences;
use crate::update;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn attachment_ui(ui: &mut Ui, path: &Path, text: &mut String) -> Result<()> {
    let mut files = ui
        .ctx()
        .input_mut(|i| std::mem::take(&mut i.raw.dropped_files))
        .into_iter()
        .filter_map(|f| f.path)
        .collect::<Vec<_>>();
    if ui.button("파일 첨부").clicked()
        && let Some(list) = rfd::FileDialog::new().pick_files()
    {
        files.extend(list);
    }
    let key = e::Id::new(("attachment-retry", path));
    if let Some(failed) = ui.data(|d| d.get_temp::<Vec<PathBuf>>(key)) {
        if files.is_empty()
            && ui
                .button(format!("{}개 재시도", failed.len()))
                .on_hover_text(
                    failed
                        .iter()
                        .map(|f| f.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
                .clicked()
        {
            files = failed;
        }
        if ui.small_button("취소").clicked() {
            ui.data_mut(|d| d.remove::<Vec<PathBuf>>(key));
        }
    }
    if !files.is_empty() {
        match attachments::stage(path, &files) {
            Ok(codes) => {
                ui.data_mut(|d| d.remove::<Vec<PathBuf>>(key));
                text.push_str(&codes.join(" "));
            }
            Err(err) => {
                ui.data_mut(|d| d.insert_temp(key, files));
                return Err(err);
            }
        }
    }
    ui.menu_button("첨부 목록", |ui| {
        let cache = key.with("history");
        let entries = ui.data(|d| d.get_temp::<Arc<Vec<(String, String)>>>(cache));
        let entries = if ui.is_sizing_pass() || entries.is_none() {
            match attachments::history(path) {
                Ok(files) => {
                    let value = Arc::new(files);
                    ui.data_mut(|d| d.insert_temp(cache, value.clone()));
                    value
                }
                Err(err) => {
                    ui.colored_label(RED, err.to_string());
                    return;
                }
            }
        } else {
            entries.unwrap_or_default()
        };
        if entries.is_empty() {
            ui.label("첨부된 파일이 없습니다.");
        }
        e::ScrollArea::vertical().max_height(220.).show(ui, |ui| {
            for (code, name) in entries.iter() {
                if ui.button(format!("{code}  {name}")).clicked() {
                    text.push_str(code);
                    ui.close();
                }
            }
        });
    });
    let paste = ui.input(|i| {
        let shortcut = i.events.iter().any(|event| matches!(event,e::Event::Key{key:e::Key::V,pressed:true,modifiers,..} if modifiers.command));
        shortcut && !i.events.iter().any(|event| matches!(event,e::Event::Paste(_)))
    });
    if ui.button("클립보드 이미지").clicked() {
        text.push_str(&attachments::clipboard(path)?);
    } else if paste && let Ok(code) = attachments::clipboard(path) {
        text.push_str(&code);
    }
    if !text.is_empty() {
        ui.data_mut(|d| d.remove::<Arc<Vec<(String, String)>>>(key.with("history")));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Panel {
    pub collapsed: std::collections::HashSet<String>,
    pub diffs: Vec<String>,
    pub ignored: Ignored,
    pub log: bool,
    pub processes: bool,
    pub search: Option<String>,
    pub history: Vec<String>,
    pub list: Vec<Process>,
    pub inspection: Option<Job<Vec<Process>>>,
    pub inspected: Option<Instant>,
    pub confirm: Option<Process>,
}
#[derive(Default, PartialEq, Copy, Clone)]
pub(super) enum Page {
    #[default]
    None,
    Jump,
    Settings,
    Clone,
    Graph,
    Usage,
}
#[derive(Default)]
pub(super) struct Tools {
    pub branches: Vec<String>,
    checked: Option<Instant>,
    auto_checked: bool,
    checking: Option<Job<Option<String>>>,
    newer: Option<String>,
    install: bool,
    installer: Option<Job<update::Ready>>,
    cancel: Arc<AtomicBool>,
    pub exiting: bool,
    pub page: Page,
    query: String,
    prefs: Preferences,
    pub message: String,
    pub job: Option<Job<String>>,
    pub url: String,
    pub parent: PathBuf,
    pub name: String,
    pub cloning: Option<Job<PathBuf>>,
    pub graph: Option<Job<git::graph::Graph>>,
    pub diagram: graph::Diagram,
}
impl Tools {
    pub fn open(&self) -> bool {
        self.page != Page::None
    }
}

impl Workspace {
    pub(super) fn start_script(&mut self, ctx: &e::Context) -> Result<()> {
        let tree = &mut self.trees[self.index];
        anyhow::ensure!(
            !tree.terminals.get(&Kind::Codex).is_some_and(|t| !t.closed),
            "Codex를 먼저 종료해 주세요."
        );
        tree.task.blocked = true;
        tree.panel.log = true;
        tree.tab = Tab::Terminal(Kind::Codex);
        self.dirty = true;
        tree.startup = None;
        tree.startup = Some(jobs::Startup::run(
            &tree.tree.project,
            &tree.tree.root,
            &tree.task.startup,
            ctx,
        )?);
        Ok(())
    }
    pub(super) fn startup_panel(&mut self, ui: &mut Ui) -> bool {
        let t = &mut self.trees[self.index];
        if !t.task.blocked && !t.panel.log {
            return false;
        }
        ui.heading("작업 초기화");
        ui.label(&t.task.startup);
        let mut run = false;
        ui.horizontal(|ui| {
            if let Some(job) = t.startup.as_mut()
                && job.status.is_none()
            {
                ui.spinner();
                if ui.button("중지").clicked() {
                    job.stop()
                }
            } else {
                run = ui.button("다시 실행").clicked();
                if ui
                    .button(if t.task.blocked {
                        "초기화 건너뛰기"
                    } else {
                        "닫기"
                    })
                    .clicked()
                {
                    t.task.blocked = false;
                    t.panel.log = false;
                    self.dirty = true;
                    ui.ctx().request_repaint();
                }
            }
        });
        if let Some(job) = &t.startup {
            if let Some(code) = job.status {
                ui.label(format!("종료 코드 {code}"));
            }
            e::ScrollArea::both()
                .stick_to_bottom(true)
                .show(ui, |ui| ui.monospace(&job.log));
        }
        if run {
            self.error = self.start_script(ui.ctx()).err().map(|e| e.to_string());
        }
        true
    }
    pub(super) fn poll_tools(&mut self, ctx: &e::Context) {
        if self.monitor.enabled {
            self.poll_update(ctx);
        }
        let selected = self.index;
        for i in 0..self.trees.len() {
            let s = &mut self.trees[i];
            if let Some(job) = s.startup.as_mut() {
                let running = job.status.is_none();
                if let Err(e) = job.poll() {
                    self.error = Some(e.to_string());
                }
                if running && job.status == Some(0) {
                    s.task.blocked = false;
                    s.panel.log = false;
                    self.dirty = true;
                }
                if running {
                    ctx.request_repaint_after(Duration::from_millis(150));
                }
            }
            if s.task.blocked {
                continue;
            }
            if s.reopen && s.task.thread.is_empty() {
                s.reopen = false;
            }
            if self.monitor.report.root.as_os_str().is_empty() || !self.monitor.error.is_empty() {
                continue;
            }
            if let Some(job) = &s.preparing {
                let Some(result) = job.poll() else { continue };
                if let Err(err) = result {
                    self.error = Some(format!("기존 Codex로 시작합니다 · {err}"));
                }
                s.cli_ready = true;
                s.preparing = None;
            }
            if s.reopen
                && !self.monitor.report.can_resume(&s.tree.root, &s.task.thread)
                && !s.validated
            {
                if let Some(job) = &s.verify {
                    let Some(result) = job.poll() else { continue };
                    s.verify = None;
                    s.validated = result.unwrap_or(false);
                    if !s.validated {
                        s.reopen = false;
                        self.dirty = true;
                        continue;
                    }
                } else {
                    let path = s.tree.root.clone();
                    let id = s.task.thread.clone();
                    s.verify = Some(Job::run(ctx, move || crate::codex::verify_thread(path, id)));
                    continue;
                }
            }
            let reopen = s.reopen;
            if !reopen && s.pending.is_none() {
                continue;
            }
            let (text, images) = s.pending.take().unwrap_or_default();
            s.reopen = false;
            self.index = i;
            if let Err(e) = self.launch(Kind::Codex, reopen, &text, &images, ctx) {
                self.error = Some(e.to_string());
                if !text.is_empty() {
                    self.trees[i].task.draft = text;
                    self.dirty = true;
                }
            }
            self.index = selected;
        }
        if self.dialog.is_none()
            && let Some(job) = &self.tools.cloning
            && let Some(result) = job.poll()
        {
            self.tools.cloning = None;
            match result.and_then(|p| self.open(&p)) {
                Ok(()) => self.tools.page = Page::None,
                Err(e) => self.tools.message = e.to_string(),
            }
        }
        if let Some(job) = &self.tools.job
            && let Some(result) = job.poll()
        {
            self.tools.message = result.unwrap_or_else(|e| e.to_string());
            self.tools.job = None;
        }
        if let Some(job) = &self.tools.graph
            && let Some(result) = job.poll()
        {
            match result {
                Ok(data) => {
                    self.tools.diagram.graph = data;
                    self.tools.diagram.locate = self.tools.diagram.track;
                    self.tools.message.clear();
                }
                Err(e) => self.tools.message = e.to_string(),
            }
            self.tools.graph = None;
        }
        if !self.monitor.enabled || self.dialog.is_some() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(e::Modifiers::COMMAND, e::Key::K)) {
            self.tools.page = Page::Jump;
            self.tools.query.clear();
        }
        if !self.tools.open()
            && !self.trees.is_empty()
            && ctx.input_mut(|i| i.consume_key(e::Modifiers::COMMAND, e::Key::N))
        {
            self.begin_creation();
        }
    }
    pub(super) fn tool_buttons(&mut self, ui: &mut Ui) {
        if !self.monitor.enabled {
            return;
        }
        if self.tools.newer.is_some() || self.tools.installer.is_some() {
            self.update_button(ui);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("빠른 이동").clicked() {
                self.tools.page = Page::Jump;
                self.tools.query.clear();
            }
            if ui.button("환경 설정").clicked() {
                self.tools.prefs = self.saved.preferences.clone();
                self.tools.page = Page::Settings;
                self.tools.message.clear();
            }
            if ui.button("복제").clicked() {
                self.tools.page = Page::Clone;
                self.tools.message.clear();
                if self.tools.parent.as_os_str().is_empty() {
                    self.tools.parent = std::env::home_dir().unwrap_or_default().join("Projects");
                }
            }
            if !self.trees.is_empty() && ui.button("Git 트리").clicked() {
                self.tools.message.clear();
                self.tools.page = Page::Graph;
                self.graph(ui.ctx(), false);
            }
            if ui.button("사용 내역").clicked() {
                self.tools.page = Page::Usage;
                self.tools.message.clear();
                self.tools.job = Some(Job::run(ui.ctx(), crate::usage::history));
            }
        });
    }
    fn graph(&mut self, ctx: &e::Context, fetch: bool) {
        let root = self.trees[self.index].tree.project.clone();
        self.tools.graph = Some(Job::run(ctx, move || git::graph::load(&root, fetch)));
    }
    pub(super) fn show_tools(&mut self, ctx: &e::Context) {
        if !self.tools.open() {
            return;
        }
        let mut close = false;
        let modal = e::Modal::new("tools".into()).show(ctx, |ui| self.tools_dialog(ui, &mut close));
        if close || modal.should_close() {
            self.tools.page = Page::None;
            ctx.request_repaint();
        }
    }
    fn tools_dialog(&mut self, ui: &mut Ui, close: &mut bool) {
        let ctx = &ui.ctx().clone();
        ui.set_width((ctx.content_rect().width() - 80.).min(780.));
        ui.horizontal(|ui| {
            ui.heading(match self.tools.page {
                Page::Settings => "환경 설정",
                Page::Jump => "빠른 이동",
                Page::Clone => "Git 저장소 복제",
                Page::Graph => "브랜치와 Worktree",
                Page::Usage => "API 환산 사용 내역",
                Page::None => "",
            });
            *close = ui.button("닫기").clicked();
            if self.tools.job.is_some()
                || self.tools.graph.is_some()
                || self.tools.cloning.is_some()
            {
                ui.spinner();
            }
        });
        ui.separator();
        match self.tools.page {
            Page::Jump => {
                let search = ui.add(
                    e::TextEdit::singleline(&mut self.tools.query)
                        .hint_text("프로젝트 · 작업 · 브랜치 검색"),
                );
                search.request_focus();
                let query = self.tools.query.to_lowercase();
                let mut index = None;
                e::ScrollArea::vertical().max_height(380.).show(ui, |ui| {
                    for (i, s) in self.trees.iter().enumerate() {
                        let title = format!(
                            "{}   {}   {}   {}",
                            file_name(&s.tree.project),
                            s.task.name,
                            file_name(&s.tree.root),
                            s.tree.branch
                        );
                        if title.to_lowercase().contains(&query)
                            && (ui.button(title).clicked()
                                || index.is_none() && ui.input(|i| i.key_pressed(e::Key::Enter)))
                        {
                            index = Some(i);
                        }
                    }
                });
                if let Some(i) = index {
                    self.error = self.select(i).err().map(|e| e.to_string());
                    *close = true;
                }
            }
            Page::Clone => {
                ui.label("HTTPS 또는 SSH 주소");
                if ui.text_edit_singleline(&mut self.tools.url).changed() {
                    self.tools.name = self
                        .tools
                        .url
                        .trim_end_matches('/')
                        .rsplit(['/', ':'])
                        .next()
                        .unwrap_or("")
                        .trim_end_matches(".git")
                        .into();
                }
                ui.horizontal(|ui| {
                    ui.label("폴더 이름");
                    ui.text_edit_singleline(&mut self.tools.name);
                });
                if ui.button(self.tools.parent.display().to_string()).clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    self.tools.parent = p;
                }
                if ui
                    .add_enabled(
                        self.tools.cloning.is_none(),
                        e::Button::new("복제하고 열기"),
                    )
                    .clicked()
                {
                    let (parent, url, name) = (
                        self.tools.parent.clone(),
                        self.tools.url.clone(),
                        self.tools.name.clone(),
                    );
                    self.tools.cloning =
                        Some(Job::run(ctx, move || git::clone_repo(&parent, &url, &name)));
                }
            }
            Page::Graph => {
                if ui
                    .add_enabled(self.tools.graph.is_none(), e::Button::new("원격 갱신"))
                    .clicked()
                {
                    self.graph(ctx, true);
                }
                if !self.tools.message.is_empty() {
                    ui.colored_label(RED, &self.tools.message);
                }
                self.tools.diagram.draw(ui);
            }
            Page::Settings => {
                let p = &mut self.tools.prefs;
                ui.horizontal(|ui| {
                    ui.checkbox(&mut p.light, "라이트 테마");
                    ui.checkbox(&mut p.hide_changes, "변경 패널 숨기기");
                    ui.checkbox(&mut p.auto_cli, "Codex CLI 자동 업데이트");
                });
                ui.horizontal(|ui| {
                    ui.label("완료 세션 보관 일수");
                    ui.add(e::DragValue::new(&mut p.retention).range(0..=3650));
                    ui.label("0은 계속 표시");
                });
                ui.horizontal(|ui| {
                    ui.label("브라우저");
                    for (value, label) in [
                        ("chrome", "Chrome"),
                        ("msedge", "Edge"),
                        ("disabled", "사용 안 함"),
                    ] {
                        ui.selectable_value(&mut p.browser, value.to_string(), label);
                    }
                    if ui.button("연결 확인").clicked() {
                        let browser = p.browser.clone();
                        self.tools.job = Some(Job::run(ctx, move || bridge::probe(&browser)));
                    }
                });
                ui.label(muted("브라우저 도구는 Node.js와 Playwright MCP를 사용합니다. 새 연결부터 적용됩니다."));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut p.enabled, "응답 대기 알림");
                    ui.checkbox(&mut p.sound_enabled, "알림음");
                    ui.add(e::Slider::new(&mut p.volume, 0..=100).text("음량"));
                });
                ui.horizontal_wrapped(|ui| {
                    for (id, label) in [
                        ("chime", "차임"),
                        ("bell", "벨"),
                        ("glass", "유리"),
                        ("pulse", "펄스"),
                        ("gentle", "잔잔한 알림"),
                    ] {
                        ui.selectable_value(&mut p.sound, id.into(), label);
                    }
                    if ui.button("사용자 음원").clicked()
                        && let Some(file) = rfd::FileDialog::new()
                            .add_filter("음원", &["wav", "mp3", "ogg"])
                            .pick_file()
                    {
                        p.custom = file;
                        p.sound = "custom".into();
                    }
                    if ui.button("미리 듣기").clicked() {
                        crate::desktop::sound(p);
                    }
                });
                let info = format!(
                    "Lite IDE {} · {} · {}",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                );
                ui.horizontal(|ui| {
                    ui.label(&info);
                    if ui.button("정보 복사").clicked() {
                        ctx.copy_text(info);
                    }
                });
                if ui.button("저장").clicked() {
                    if p.sound == "custom"
                        && let Some(dir) = &self.directory
                    {
                        match crate::desktop::save_sound(dir, &p.custom) {
                            Ok(target) => p.custom = target,
                            Err(err) => {
                                self.tools.message = err.to_string();
                                return;
                            }
                        }
                    }
                    self.saved.preferences = p.clone();
                    self.dirty = true;
                    *close = true;
                }
                self.update_button(ui);
            }
            Page::None | Page::Usage => {}
        }
        if !self.tools.message.is_empty()
            && matches!(self.tools.page, Page::Settings | Page::Clone | Page::Usage)
        {
            e::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.45)
                .show(ui, |ui| ui.monospace(&self.tools.message));
        }
    }
}

impl TreeState {
    pub(super) fn terminal_tools(&mut self, kind: Kind, ui: &mut Ui) -> Result<()> {
        let t = self.terminals.get_mut(&kind).unwrap();
        ui.horizontal_wrapped(|ui| {
            if ui.button("출력 검색").clicked()
                || ui
                    .ctx()
                    .input_mut(|i| i.consume_key(e::Modifiers::COMMAND, e::Key::F))
            {
                self.panel.search = Some(String::new());
                self.panel.history = t.history();
                ui.memory_mut(|m| m.request_focus(ui.id().with("term-search")));
            }
            ui.toggle_value(&mut self.panel.processes, "프로세스");
            if !self.task.startup.is_empty()
                && self.startup.is_some()
                && ui.button("초기화 로그").clicked()
            {
                self.panel.log = true;
            }
        });
        if let Some(query) = &mut self.panel.search {
            let mut close = false;
            ui.horizontal(|ui| {
                let response = ui.add(
                    e::TextEdit::singleline(query)
                        .id(ui.id().with("term-search"))
                        .hint_text("출력에서 찾기"),
                );
                if query.is_empty() {
                    response.request_focus();
                }
                if ui.button("갱신").clicked() {
                    self.panel.history = t.history();
                }
                close = ui.button("닫기").clicked() || ui.input(|i| i.key_pressed(e::Key::Escape));
            });
            let needle = query.to_lowercase();
            let mut action = None;
            e::ScrollArea::vertical()
                .id_salt("terminal-find")
                .max_height(150.)
                .show(ui, |ui| {
                    for line in self
                        .panel
                        .history
                        .iter()
                        .rev()
                        .filter(|line| !line.is_empty() && line.to_lowercase().contains(&needle))
                        .take(200)
                    {
                        ui.horizontal_wrapped(|ui| {
                            if ui.small_button("복사").clicked() {
                                ui.ctx().copy_text(line.clone());
                            }
                            ui.monospace(line);
                            for word in line.split_whitespace().filter(|s| {
                                s.starts_with("http://")
                                    || s.starts_with("https://")
                                    || s.starts_with("file://")
                            }) {
                                if ui.small_button("열기").on_hover_text(word).clicked() {
                                    action = Some(word.to_string());
                                }
                            }
                        });
                    }
                });
            if let Some(target) = action {
                crate::desktop::open(&self.tree.root, &target, false)?;
            }
            if close {
                self.panel.search = None;
                self.panel.history.clear();
            }
        }
        if self.panel.processes {
            let roots: Vec<_> = self.terminals.values().filter_map(Terminal::pid).collect();
            let p = &mut self.panel;
            if let Some(job) = &p.inspection
                && let Some(data) = job.poll()
            {
                p.inspection = None;
                p.list = data?;
            }
            if p.inspection.is_none()
                && p.inspected
                    .is_none_or(|t| t.elapsed() > Duration::from_secs(4))
            {
                let ids = roots.clone();
                p.inspection = Some(Job::run(ui.ctx(), move || Ok(jobs::processes(&ids))));
                p.inspected = Some(Instant::now());
            }
            ui.ctx().request_repaint_after(Duration::from_secs(4));
            e::ScrollArea::vertical()
                .id_salt("processes")
                .max_height(130.)
                .show(ui, |ui| {
                    for item in &p.list {
                        ui.horizontal(|ui| {
                            ui.add_space((item.depth.min(10) * 9) as f32);
                            if ui.small_button("종료").clicked() {
                                p.confirm = Some(item.clone());
                            }
                            ui.add(
                                e::Label::new(format!(
                                    "{}  ← {}    {}",
                                    item.pid, item.parent, item.label
                                ))
                                .truncate(),
                            )
                            .on_hover_text(&item.label);
                        });
                    }
                });
            if let Some(process) = p.confirm.clone() {
                ui.label(format!("PID {}와 하위 프로세스를 종료할까요?", process.pid));
                if ui.button("하위 프로세스 포함 종료").clicked() {
                    p.confirm = None;
                    p.inspected = None;
                    jobs::stop(&roots, &process)?;
                } else if ui.button("취소").clicked() {
                    p.confirm = None;
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Ignored {
    dir: PathBuf,
    entries: Vec<(PathBuf, bool)>,
    count: usize,
    filter: String,
    pending: Option<Job<Vec<(PathBuf, bool)>>>,
}
impl Ignored {
    fn reload(&mut self, root: &Path, ctx: &e::Context) {
        let base = root.to_owned();
        let path = root.join(&self.dir);
        self.count = 200;
        self.entries.clear();
        self.pending = Some(Job::run(ctx, move || git::ignored(&base, &path)));
    }
    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        error: &mut Option<String>,
    ) -> Option<String> {
        let mut open = None;
        ui.collapsing("무시된 파일·폴더", |ui| {
            if let Some(job) = &self.pending
                && let Some(result) = job.poll()
            {
                self.pending = None;
                match result {
                    Ok(data) => self.entries = data,
                    Err(e) => *error = Some(e.to_string()),
                }
            }
            if self.count == 0 || ui.small_button("다시 읽기").clicked() {
                self.reload(root, ui.ctx());
            }
            if !self.dir.as_os_str().is_empty()
                && ui.button(format!("← {}", self.dir.display())).clicked()
            {
                self.dir.pop();
                self.reload(root, ui.ctx());
            }
            ui.add(e::TextEdit::singleline(&mut self.filter).hint_text("무시 파일 찾기"));
            let mut enter = None;
            e::ScrollArea::vertical()
                .id_salt("ignored")
                .max_height(195.)
                .show(ui, |ui| {
                    for (entry, is_dir) in self.entries.iter().take(self.count) {
                        if !self.filter.is_empty()
                            && !entry.to_string_lossy().contains(&self.filter)
                        {
                            continue;
                        }
                        let label =
                            format!("{} {}", if *is_dir { "▸" } else { "!!" }, file_name(entry));
                        if ui.add(e::Button::new(label).truncate()).clicked() {
                            if *is_dir {
                                enter = Some(entry.clone())
                            } else {
                                open = Some(entry.to_string_lossy().into_owned());
                            }
                        }
                    }
                    if self.count < self.entries.len() && ui.button("200개 더 보기").clicked() {
                        self.count += 200;
                    }
                });
            if let Some(path) = enter {
                self.dir = path;
                self.reload(root, ui.ctx());
            }
        });
        open
    }
}
impl Workspace {
    fn update_button(&mut self, ui: &mut Ui) {
        if self.tools.installer.is_some() {
            ui.spinner();
            ui.label("설치 파일 다운로드 및 검증 중");
            if ui.button("다운로드 취소").clicked() {
                self.tools.cancel.store(true, Ordering::Relaxed);
            }
        } else if self.tools.checking.is_some() {
            ui.label("업데이트 확인 중");
        } else if let Some(v) = &self.tools.newer {
            if ui
                .add_enabled(
                    self.tools.cloning.is_none() && self.creating.is_none(),
                    e::Button::new(format!("v{v} 설치 후 재시작")),
                )
                .clicked()
            {
                self.tools.install = true;
                ui.ctx().request_repaint();
            }
        } else if ui.button("업데이트 확인 및 설치").clicked() {
            self.tools.checking = Some(Job::run(ui.ctx(), update::latest));
            self.tools.install = true;
        }
    }
    fn poll_update(&mut self, ctx: &e::Context) {
        let t = &mut self.tools;
        if !t.auto_checked && t.checking.is_none() && t.checked.is_none() {
            t.checked = Some(Instant::now());
            ctx.request_repaint_after(Duration::from_secs(10));
        }
        if let Some(when) = t.checked
            && when.elapsed() >= Duration::from_secs(10)
            && t.checking.is_none()
        {
            t.checked = None;
            t.checking = Some(Job::run(ctx, update::latest));
        }
        if let Some(job) = &t.checking
            && let Some(result) = job.poll()
        {
            t.auto_checked = true;
            t.checked = None;
            t.checking = None;
            match result {
                Ok(v) => {
                    t.newer = v;
                    if t.newer.is_none() {
                        t.message = "최신 버전입니다.".into();
                        t.install = false;
                    }
                }
                Err(e) => {
                    if t.install {
                        t.message = e.to_string();
                    }
                    t.install = false;
                }
            }
        }
        if t.install
            && t.cloning.is_none()
            && self.creating.is_none()
            && let (Some(v), Some(dir)) = (&t.newer, &self.directory)
        {
            t.install = false;
            let path = dir.join("native-updates");
            let v = v.clone();
            t.cancel = Arc::default();
            let cancel = t.cancel.clone();
            t.installer = Some(Job::run(ctx, move || update::prepare(path, v, cancel)));
        }
        if let Some(job) = &t.installer
            && let Some(result) = job.poll()
        {
            t.installer = None;
            match result {
                Ok(ready) if !t.cancel.load(Ordering::Relaxed) => {
                    self.persist();
                    if let Err(err) = std::fs::write(ready.go, "go") {
                        self.error = Some(err.to_string())
                    } else {
                        self.tools.exiting = true;
                    }
                }
                Ok(_) => self.error = Some("설치를 취소했습니다.".into()),
                Err(e) => {
                    self.error = Some(e.to_string());
                    t.message = e.to_string();
                }
            }
        }
    }
}
