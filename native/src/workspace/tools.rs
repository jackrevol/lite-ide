use super::*;
use crate::jobs::{Job, Process};
use crate::storage::Preferences;
use crate::update;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn build_label() -> &'static str {
    option_env!("GITHUB_SHA")
        .and_then(|sha| sha.get(..8))
        .unwrap_or("로컬 빌드")
}

pub(super) fn attachment_ui(ui: &mut Ui, path: &Path, text: &mut String) -> Result<()> {
    place_icon(ui, Icon::Paperclip);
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
    e::Popup::menu(&icon(ui, Icon::History, "첨부 목록")).show(|ui| {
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
    if icon(ui, Icon::Copy, "클립보드 이미지").clicked() {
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
    pub diffs: Vec<String>,
    pub log: bool,
    pub processes: bool,
    pub search: Option<crate::terminal::Search>,
    pub list: Vec<Process>,
    pub inspection: Option<Job<Vec<Process>>>,
    pub inspected: Option<Instant>,
    pub confirm: Option<Process>,
}
#[derive(Default, PartialEq, Copy, Clone)]
pub(super) enum Page {
    #[default]
    None,
    Project,
    Jump,
    Settings,
    Usage,
}
#[derive(Default)]
pub(super) struct Tools {
    pub history: Option<crate::usage::History>,
    pub history_error: bool,
    pub period: usize,
    monthly_job: Option<Job<crate::usage::History>>,
    next_history: Option<Instant>,
    pub settings_tab: usize,
    pub project_form: Option<(PathBuf, Task)>,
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
}
impl Tools {
    pub(super) fn refresh_history(&mut self, ctx: &e::Context) {
        if self.monthly_job.is_none() {
            self.next_history = Some(Instant::now() + Duration::from_secs(60));
            self.monthly_job = Some(Job::run(ctx, crate::usage::history));
        }
    }
    pub fn has_update(&self) -> bool {
        self.newer.is_some() || self.installer.is_some()
    }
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
        // 새 작업은 복제가 끝난 뒤 프로젝트 목록을 재사용합니다. 초기화 재실행은
        // 스크립트에서 새 저장소가 추가될 수 있어 전체를 다시 확인합니다.
        let rescan = tree.rescan || tree.scanned || tree.task.subrepos_checked;
        tree.invalidate_repos();
        tree.rescan = rescan;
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
        if self.monitor.enabled && self.directory.is_some() {
            if !cfg!(hangul_preview) {
                self.poll_update(ctx);
            }
            if self
                .tools
                .next_history
                .is_none_or(|when| when <= Instant::now())
            {
                self.tools.refresh_history(ctx);
            }
            if self.tools.monthly_job.is_none()
                && let Some(when) = self.tools.next_history
            {
                ctx.request_repaint_after(when.saturating_duration_since(Instant::now()));
            }
            if let Some(job) = &self.tools.monthly_job
                && let Some(result) = job.poll()
            {
                self.tools.monthly_job = None;
                self.tools.history_error = result.is_err();
                if let Ok(data) = result {
                    self.tools.history = Some(data);
                }
            }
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
            if s.task.thread.is_empty() {
                s.restore = None;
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
            let action = match s.next_launch(ctx, &self.monitor.report, i == selected) {
                Ok(Some(action)) => action,
                Ok(None) => continue,
                Err(err) => {
                    s.resume_error = Some(err.to_string());
                    s.restore = None;
                    self.dirty = true;
                    continue;
                }
            };
            let reopen = s.restore.take().is_some();
            self.index = i;
            if let Err(e) = self.launch(Kind::Codex, action, ctx) {
                if reopen {
                    self.trees[i].resume_error = Some(e.to_string());
                } else {
                    self.error = Some(e.to_string());
                }
                self.trees[i].task.pending_request = None;
                self.dirty = true;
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
    }
    pub(super) fn open_page(&mut self, page: Page, ctx: &e::Context) {
        self.tools.message.clear();
        self.tools.page = page;
        match page {
            Page::Settings => {
                self.tools.prefs = self.saved.preferences.clone();
                self.tools.settings_tab = 0;
                self.tools.project_form = self
                    .trees
                    .get(self.index)
                    .and_then(|s| self.trees.iter().find(|t| t.tree.root == s.tree.project))
                    .map(|t| (t.tree.root.clone(), t.task.clone()));
            }
            Page::Jump => self.tools.query.clear(),
            Page::Usage => {
                self.tools.period = 0;
                if self.directory.is_some() {
                    self.tools.refresh_history(ctx);
                }
            }
            Page::Project if self.tools.parent.as_os_str().is_empty() => {
                self.tools.parent = std::env::home_dir().unwrap_or_default().join("Projects")
            }
            _ => {}
        }
        ctx.request_repaint();
    }
    pub(super) fn show_tools(&mut self, ctx: &e::Context) {
        if !self.tools.open() {
            return;
        }
        let mut close = false;
        let modal = e::Modal::new("tools".into())
            .frame(Frame::window(&ctx.style()))
            .show(ctx, |ui| self.tools_dialog(ui, &mut close));
        if close || modal.should_close() {
            self.tools.page = Page::None;
            ctx.request_repaint();
        }
    }
    fn inactive_task_settings(&mut self, ui: &mut Ui) {
        let mut records = self.inactive_tasks().peekable();
        if records.peek().is_none() {
            return;
        }
        ui.separator();
        let mut forget = None;
        ui.collapsing("이전 작업 기록", |ui| {
            ui.label(muted(
                "현재 Worktree 목록에 없는 작업입니다. 폴더를 옮기거나 삭제한 경우, 또는 프로젝트를 열지 못한 경우에 기록이 남을 수 있습니다.",
            ));
            for (path, task) in records {
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("기록 정리…").clicked() {
                        forget = Some(path.clone());
                    }
                    if !task.draft.is_empty() {
                        ui.label(muted("초안 있음"));
                    }
                    let name = if task.name.is_empty() {
                        file_name(path)
                    } else {
                        task.name.clone()
                    };
                    ui.add(e::Label::new(&name).truncate()).on_hover_text(name);
                });
                ui.label(muted(path.display().to_string()));
            }
        });
        if let Some(path) = forget {
            self.dialog = Some(Dialog::Forget(path));
        }
    }
    fn settings_content(&mut self, ui: &mut Ui, tab: usize, save: &mut bool) {
        let ctx = &ui.ctx().clone();
        ui.set_width(ui.available_width());
        let p = &mut self.tools.prefs;
        match tab {
            0 => {
                #[cfg(hangul_preview)]
                ui.horizontal_wrapped(|ui| {
                    ui.label(Text::new("한글 입력 방식").strong());
                    for (value, label) in [(true, "내장 두벌식"), (false, "시스템 기본")]
                    {
                        if ui
                            .selectable_value(&mut p.builtin_hangul, value, label)
                            .changed()
                        {
                            self.saved.preferences.builtin_hangul = value;
                            self.dirty = true;
                        }
                    }
                });
                ui.label(Text::new("화면").strong());
                ui.horizontal_wrapped(|ui| {
                    ui.label(muted("테마"));
                    e::ComboBox::from_id_salt("theme")
                        .selected_text(if p.light { "라이트" } else { "다크" })
                        .show_ui(ui, |ui| {
                            for (light, label) in [(false, "다크"), (true, "라이트")] {
                                if ui.selectable_value(&mut p.light, light, label).clicked() {
                                    self.saved.preferences.light = light;
                                    self.dirty = true;
                                }
                            }
                        });
                    ui.label(muted("자동 정리 기간 (일)"));
                    ui.add(e::DragValue::new(&mut p.retention).range(0..=3650));
                    if ui.button("정리 기간 저장").clicked() {
                        self.saved.preferences.retention = p.retention;
                        self.dirty = true;
                        self.tools.message = "정리 기간을 저장했습니다.".into();
                    }
                });
                ui.label(muted(
                    "종료 후 설정한 기간이 지나면 세션 탭을 숨깁니다. 0일은 자동 정리를 끕니다.",
                ));
                ui.separator();
                ui.label(Text::new("Codex 응답 대기 알림").strong());
                ui.label(muted("Codex가 질문·승인·계획 확인을 기다리면 알려드립니다. 운영체제의 알림 설정이 적용됩니다."));
                ui.columns(2, |cols| {
                    cols[0].checkbox(&mut p.enabled, "데스크톱 알림 사용");
                    cols[1].checkbox(&mut p.sound_enabled, "알림 소리 사용");
                    cols[0].label(muted("알림음"));
                    cols[1].label(muted(format!("알림음 볼륨 · {}%", p.volume)));
                    let sounds = [
                        ("chime", "차임"),
                        ("bell", "벨"),
                        ("glass", "유리"),
                        ("pulse", "펄스"),
                        ("gentle", "잔잔한 알림"),
                        ("custom", "사용자 음원"),
                    ];
                    e::ComboBox::from_id_salt("sounds")
                        .width(cols[0].available_width())
                        .selected_text(
                            sounds
                                .iter()
                                .find(|(id, _)| *id == p.sound)
                                .map_or("차임", |v| v.1),
                        )
                        .show_ui(&mut cols[0], |ui| {
                            for (id, label) in sounds {
                                if id != "custom" || !p.custom.as_os_str().is_empty() {
                                    ui.selectable_value(&mut p.sound, id.into(), label);
                                }
                            }
                        });
                    cols[1].spacing_mut().slider_width = cols[1].available_width() - 8.;
                    cols[1].add(e::Slider::new(&mut p.volume, 0..=100).show_value(false));
                });
                ui.horizontal(|ui| {
                    ui.label(muted("WAV, MP3, OGG · 최대 10MB"));
                    ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                        *save = chrome::primary(ui, "알림 설정 저장").clicked();
                        if ui.button("미리듣기").clicked() {
                            crate::desktop::sound(p);
                        }
                        if ui.button("음원 파일 선택").clicked()
                            && let Some(file) = rfd::FileDialog::new()
                                .add_filter("음원", &["wav", "mp3", "ogg"])
                                .pick_file()
                        {
                            p.custom = file;
                            p.sound = "custom".into();
                        }
                    });
                });
                ui.separator();
                ui.label(Text::new("앱 업데이트").strong());
                if !cfg!(hangul_preview)
                    && ui
                        .checkbox(&mut p.auto_cli, "Codex CLI 자동 업데이트")
                        .changed()
                {
                    self.saved.preferences.auto_cli = p.auto_cli;
                    self.dirty = true;
                }
                ui.horizontal(|ui| {
                    ui.label(muted(format!(
                        "현재 버전 {} · {}",
                        env!("CARGO_PKG_VERSION"),
                        build_label()
                    )));
                    ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                        self.update_button(ui)
                    });
                });
                self.inactive_task_settings(ui);
            }
            1 => {
                ui.label(Text::new("Codex 브라우저").strong());
                ui.horizontal(|ui| {
                    ui.label("브라우저");
                    for (value, label) in [
                        ("chrome", "Chrome"),
                        ("msedge", "Edge"),
                        ("disabled", "사용 안 함"),
                    ] {
                        ui.selectable_value(&mut p.browser, value.to_string(), label);
                    }
                    if ui
                        .add_enabled(p.browser != "disabled", e::Button::new("연결 확인"))
                        .clicked()
                    {
                        let browser = p.browser.clone();
                        self.tools.job = Some(Job::run(ctx, move || bridge::probe(&browser)));
                    }
                });
                ui.label(muted("브라우저를 처음 사용할 때 Playwright를 실행합니다. 설정은 새 연결부터 적용됩니다."));

                if ui.button("브라우저 설정 저장").clicked() {
                    self.saved.preferences.browser = p.browser.clone();
                    self.dirty = true;
                    self.tools.message = "브라우저 설정을 저장했습니다.".into();
                }
            }
            2 => {
                ui.label(Text::new("새 작업 기본값").strong());
                if let Some((project, form)) = &mut self.tools.project_form {
                    e::ComboBox::from_id_salt("settings-project")
                        .selected_text(file_name(project))
                        .show_ui(ui, |ui| {
                            for t in self.trees.iter().filter(|t| t.tree.root == t.tree.project) {
                                if ui
                                    .selectable_label(
                                        *project == t.tree.root,
                                        file_name(&t.tree.root),
                                    )
                                    .clicked()
                                {
                                    *project = t.tree.root.clone();
                                    *form = t.task.clone();
                                }
                            }
                        });
                    tasks::model_options(ui, form, &self.monitor.report);
                    tasks::advanced(ui, form, &self.monitor.report, true);
                } else {
                    ui.label("먼저 프로젝트를 열어 주세요.");
                }
            }
            _ => {
                let info = format!(
                    "Lite IDE {} · {} · {} · {}",
                    env!("CARGO_PKG_VERSION"),
                    build_label(),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                );
                ui.horizontal(|ui| {
                    ui.label(&info);
                    if ui.button("정보 복사").clicked() {
                        ctx.copy_text(info);
                    }
                });

                ui.label(muted("Rust · egui"));
                if ui.button("GitHub 저장소 열기").clicked()
                    && let Err(err) = crate::desktop::open_link(
                        Path::new("."),
                        "https://github.com/jackrevol/lite-ide",
                    )
                {
                    self.tools.message = err.to_string();
                }
            }
        }
    }
    fn tools_dialog(&mut self, ui: &mut Ui, close: &mut bool) {
        let ctx = &ui.ctx().clone();
        let width = match self.tools.page {
            Page::Project => 488.,
            Page::Usage => 458.,
            Page::Settings => 648.,
            _ => 620.,
        };
        ui.set_width((ctx.content_rect().width() - 86.).min(width));
        if self.tools.page == Page::Settings {
            ui.set_max_height((ctx.content_rect().height() - 85.).min(620.));
        }
        ui.horizontal(|ui| {
            ui.heading(match self.tools.page {
                Page::Project => "프로젝트 추가",
                Page::Settings => "설정",
                Page::Jump => "빠른 이동",
                Page::Usage => "Codex 사용 가치",
                Page::None => "",
            });
            if self.tools.job.is_some() || self.tools.cloning.is_some() {
                ui.spinner();
            }
            ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                *close = ui.add(e::Button::new("닫기").frame(false)).clicked();
            });
        });
        ui.separator();
        match self.tools.page {
            Page::Jump => {
                let search = editor::line(ui, "jump", &mut self.tools.query, |edit| {
                    edit.desired_width(f32::INFINITY)
                        .margin(e::Margin::same(8))
                        .hint_text("프로젝트 · 작업 · 브랜치 검색")
                });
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
                    self.error = self.select_task(i, ctx).err().map(|e| e.to_string());
                    *close = true;
                }
            }
            Page::Project => {
                ui.label(muted("저장소를 복제하여 프로젝트로 엽니다."));
                ui.label("저장소 URL");
                if editor::line(ui, "clone-url", &mut self.tools.url, |edit| {
                    edit.hint_text("https://github.com/owner/repository.git")
                        .desired_width(f32::INFINITY)
                })
                .changed()
                {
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
                ui.label("프로젝트 폴더 이름");
                editor::line(ui, "clone-name", &mut self.tools.name, |edit| {
                    edit.desired_width(f32::INFINITY)
                });
                ui.label("저장 위치");
                if ui.button(self.tools.parent.display().to_string()).clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    self.tools.parent = p;
                }
                ui.label(muted(
                    "HTTPS · SSH 지원. 비공개 저장소는 설정된 Git 인증을 사용합니다.",
                ));
                let mut clone = false;
                chrome::actions(ui, |ui| {
                    let ready = self.tools.cloning.is_none()
                        && !self.tools.name.trim().is_empty()
                        && !self.tools.url.trim().is_empty()
                        && !self.tools.parent.as_os_str().is_empty();
                    clone = ui
                        .add_enabled(ready, e::Button::new("복제하고 열기"))
                        .clicked();
                    if ui.button("취소").clicked() {
                        *close = true;
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(muted("이미 컴퓨터에 있는 프로젝트"));
                    ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                self.tools.cloning.is_none(),
                                e::Button::new("로컬 폴더 열기"),
                            )
                            .clicked()
                            && let Some(dir) = rfd::FileDialog::new().pick_folder()
                        {
                            match self.open(&dir) {
                                Ok(()) => *close = true,
                                Err(err) => self.tools.message = err.to_string(),
                            }
                        }
                    });
                });
                if clone {
                    let (parent, url, name) = (
                        self.tools.parent.clone(),
                        self.tools.url.clone(),
                        self.tools.name.clone(),
                    );
                    self.tools.cloning =
                        Some(Job::run(ctx, move || git::clone_repo(&parent, &url, &name)));
                }
            }
            Page::Settings => {
                ui.horizontal(|ui| {
                    for (i, label) in ["일반", "브라우저", "프로젝트", "프로그램 정보"]
                        .iter()
                        .enumerate()
                    {
                        let current = self.tools.settings_tab == i;
                        let response = ui.add(
                            e::Button::new(Text::new(*label).color(if current {
                                ui.visuals().strong_text_color()
                            } else {
                                MUTED
                            }))
                            .frame(false),
                        );
                        if response.clicked() {
                            self.tools.settings_tab = i;
                            self.tools.message.clear();
                        }
                        if current {
                            ui.painter().hline(
                                response.rect.x_range(),
                                response.rect.bottom() + 2.,
                                (2., ui.visuals().strong_text_color()),
                            );
                        }
                    }
                });
                ui.separator();
                let tab = self.tools.settings_tab;
                let mut save = false;
                let mut save_project = false;
                e::ScrollArea::vertical()
                    .id_salt(("settings-content", tab))
                    .max_height((ctx.content_rect().height() - 205.).min(510.))
                    .show(ui, |ui| {
                        self.settings_content(ui, tab, &mut save);
                    });
                if tab == 2 && self.tools.project_form.is_some() {
                    ui.separator();
                    chrome::actions(ui, |ui| {
                        save_project = chrome::primary(ui, "프로젝트 기본값 저장").clicked();
                    });
                }
                if save_project
                    && let Some((project, form)) = &self.tools.project_form
                    && let Some(tree) = self.trees.iter_mut().find(|s| s.tree.root == *project)
                {
                    if !form.startup.is_empty()
                        && let Err(err) = jobs::validate(&form.startup)
                    {
                        self.tools.message = err.to_string();
                    } else {
                        let t = &mut tree.task;
                        t.base = form.base.clone();
                        t.model = form.model.clone();
                        t.effort = form.effort.clone();
                        t.startup = form.startup.clone();
                        t.manual = form.manual;
                        t.agent = form.agent.clone();
                        self.dirty = true;
                        self.tools.message = "프로젝트 기본값을 저장했습니다.".into();
                    }
                }
                if save {
                    let p = &mut self.tools.prefs;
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
                    let prefs = &mut self.saved.preferences;
                    prefs.sound = p.sound.clone();
                    prefs.custom = p.custom.clone();
                    prefs.enabled = p.enabled;
                    prefs.sound_enabled = p.sound_enabled;
                    prefs.volume = p.volume;
                    self.dirty = true;
                    self.tools.message = "알림 설정을 저장했습니다.".into();
                }
            }
            Page::Usage => quota::history_view(ui, &mut self.tools),
            Page::None => {}
        }
        if !self.tools.message.is_empty()
            && matches!(
                self.tools.page,
                Page::Settings | Page::Project | Page::Usage
            )
        {
            e::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.45)
                .show(ui, |ui| ui.monospace(&self.tools.message));
        }
    }
}

impl TreeState {
    fn next_launch(
        &mut self,
        ctx: &e::Context,
        report: &crate::codex::Report,
        selected: bool,
    ) -> Result<Option<Launch>> {
        let Some(restore) = &self.restore else {
            return Ok(self.task.pending_request.as_ref().map(|_| Launch::New));
        };
        if !selected && matches!(restore, Restore::OnSelect) {
            return Ok(None);
        }
        if selected && report.can_resume(&self.tree.root, &self.task.thread) {
            return Ok(Some(Launch::Resume(self.task.thread.clone())));
        }
        if let Restore::Checking(job) = restore {
            let Some(result) = job.poll() else {
                return Ok(None);
            };
            let (id, status) = result
                .map_err(|e| anyhow::anyhow!("기존 대화 확인 실패 · {e}"))?
                .context("저장된 ID로 메인 대화를 확인할 수 없습니다.")?;
            // 완료가 확인된 작업만 미룹니다. 실행 중이거나 상태가 불명확하면 바로 연결합니다.
            if !selected && status.finished() {
                self.restore = Some(Restore::OnSelect);
                return Ok(None);
            }
            return Ok(Some(Launch::Resume(id)));
        }
        let path = self.tree.root.clone();
        let id = self.task.thread.clone();
        let worktree = path != self.tree.project;
        self.restore = Some(Restore::Checking(Job::run(ctx, move || {
            crate::codex::verify_thread(path, id, worktree)
        })));
        Ok(None)
    }

    pub(super) fn terminal_search(&mut self, kind: Kind, ui: &mut Ui) {
        let Some(find) = self.panel.search.as_mut() else {
            return;
        };
        let Some(term) = self.terminals.get_mut(&kind) else {
            return;
        };
        let close = bar(ui, 38., |ui| {
            chrome::compact(ui);
            ui.add_space(10.);
            let width = (ui.available_width() - 174.).max(40.);
            let input = editor::line(ui, "term-search", &mut find.query, |edit| {
                edit.desired_width(width).hint_text("터미널에서 찾기")
            });
            if !find.focused {
                input.request_focus();
                find.focused = true;
            }
            let (count, _) = ui.allocate_exact_size(vec2(63., 24.), e::Sense::hover());
            let enter = input.lost_focus() && ui.input(|i| i.key_pressed(e::Key::Enter));
            let prev = icon(ui, Icon::Up, "이전 결과 (Shift+Enter)").clicked()
                || enter && ui.input(|i| i.modifiers.shift);
            let next = icon(ui, Icon::Down, "다음 결과 (Enter)").clicked() || enter;
            let direction = if prev {
                -1
            } else if next {
                1
            } else {
                0
            };
            if direction != 0 {
                input.request_focus();
            }
            // 터미널 입력으로 출력이 바뀌어도 검색 위치로 다시 스크롤하지 않습니다.
            if input.has_focus() || input.changed() || direction != 0 {
                term.search(find, input.changed(), direction);
            }
            let label = if find.query.is_empty() {
                "검색어 입력".to_owned()
            } else {
                format!("{} / {}", find.current, find.count)
            };
            ui.painter().text(
                count.center(),
                e::Align2::CENTER_CENTER,
                label,
                e::FontId::monospace(10.),
                ui.visuals().weak_text_color(),
            );
            icon(ui, Icon::Close, "검색 닫기 (Esc)").clicked()
                || ui.input(|i| i.key_pressed(e::Key::Escape))
        });
        if close {
            term.clear_search();
            self.panel.search = None;
            ui.memory_mut(|m| m.stop_text_input());
            ui.ctx().request_repaint();
        }
    }
    pub(super) fn terminal_footer(
        &mut self,
        kind: Kind,
        ui: &mut Ui,
        path: Option<&Path>,
        dialog: &mut Option<Dialog>,
        dirty: &mut bool,
    ) -> Result<()> {
        let t = self.terminals.get_mut(&kind).unwrap();
        ui.painter()
            .hline(ui.max_rect().x_range(), ui.cursor().top(), chrome::rule(ui));
        bar(ui, 30., |ui| -> Result<()> {
            ui.add_space(10.);
            if let Some(path) = path {
                let mut text = String::new();
                attachment_ui(ui, path, &mut text)?;
                if !text.is_empty() {
                    t.input(&e::Event::Paste(text))?;
                }
            }
            if !self.task.draft.is_empty() && ui.button("입력 가져오기").clicked() {
                t.input(&e::Event::Paste(self.task.draft.clone()))?;
                self.task.draft.clear();
                *dirty = true;
            }
            ui.with_layout(
                e::Layout::right_to_left(e::Align::Center),
                |ui| -> Result<()> {
                    ui.add_space(9.);
                    if icon(ui, Icon::Stop, "터미널 종료").clicked() {
                        *dialog = Some(Dialog::Stop(kind));
                    }
                    if icon(ui, Icon::Copy, "화면 복사").clicked() {
                        ui.ctx().copy_text(t.copy_text(None));
                    }
                    if icon(ui, Icon::Folder, "파일 경로 삽입").clicked()
                        && let Some(paths) = rfd::FileDialog::new().pick_files()
                    {
                        let paths = paths
                            .iter()
                            .map(|p| serde_json::to_string(p).unwrap_or_default())
                            .collect::<Vec<_>>()
                            .join(" ");
                        t.input(&e::Event::Paste(paths))?;
                    }
                    if icon(ui, Icon::Search, "출력 검색  ·  Ctrl/⌘ F").clicked() {
                        self.panel.search = Some(Default::default());
                    }
                    if self.startup.is_some() && ui.button("초기화 로그").clicked() {
                        self.panel.log = true;
                    }
                    Ok(())
                },
            )
            .inner
        })?;
        bar(ui, 28., |ui| {
            ui.add_space(7.);
            let arrow = if self.panel.processes {
                Icon::Down
            } else {
                Icon::Right
            };
            let open = icon(ui, arrow, "프로세스 목록").clicked();
            place_icon(ui, Icon::Activity);
            if ui.button("프로세스").clicked() || open {
                self.panel.processes ^= true;
            }
        });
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

impl Workspace {
    pub(super) fn update_button(&mut self, ui: &mut Ui) {
        if cfg!(hangul_preview) {
            return;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command, thread};

    fn linked_task(dir: &Path, branch: &str) -> Result<PathBuf> {
        let repo = dir.join("project");
        fs::create_dir(&repo)?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "--no-gpg-sign",
                "-qm",
                "Initial commit",
            ],
        ] {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&repo)
                    .status()?
                    .success()
            );
        }
        git::create(&repo, branch, "HEAD")
    }

    #[test]
    fn selecting_an_exited_codex_terminal_resumes_only_the_saved_thread() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = linked_task(tmp.path(), "task/reconnect")?;
        let mut ws = Workspace::new(Some(&root));
        ws.directory = Some(tmp.path().join("state"));
        ws.monitor.fixture(&root);
        let ctx = e::Context::default();
        let index = ws.index;
        let id = ws.monitor.report.sessions[0].id.clone();
        let mut cmd = portable_pty::CommandBuilder::new("git");
        cmd.arg("--version");
        ws.start(Kind::Codex, cmd, &ctx)?;
        ws.trees[index].task.thread = id.clone();
        ws.select_task(index, &ctx)?;
        assert!(ws.trees[index].restore.is_none());

        let deadline = Instant::now() + Duration::from_secs(5);
        while !ws.trees[index].terminals[&Kind::Codex].closed {
            ws.receive(&ctx);
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        ws.select_task(index, &ctx)?;
        assert!(matches!(
            ws.trees[index].next_launch(&ctx, &ws.monitor.report, true)?,
            Some(Launch::Resume(target)) if target == id
        ));
        ws.trees[index].restore = None;
        ws.trees[index].task.thread.clear();
        ws.select_task(index, &ctx)?;
        assert!(
            ws.trees[index]
                .next_launch(&ctx, &ws.monitor.report, true)?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn startup_retry_after_restart_keeps_the_first_request() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = linked_task(tmp.path(), "task/startup-retry")?;
        fs::write(root.join("setup.sh"), "exit 7\n")?;
        let data = tmp.path().join("state");
        let ctx = e::Context::default();
        let request = PendingRequest {
            text: "## 요구사항\n첫 요청".into(),
            images: vec![tmp.path().join("fixture.png")],
        };
        let mut ws = Workspace::new(Some(&root));
        ws.directory = Some(data.clone());
        let task = &mut ws.trees[ws.index].task;
        task.startup = "setup.sh".into();
        task.draft = request.text.clone();
        task.pending_request = Some(request.clone());

        let wait = |ws: &mut Workspace, code| -> Result<()> {
            let start = Instant::now();
            loop {
                ws.poll_tools(&ctx);
                if ws.trees[ws.index]
                    .startup
                    .as_ref()
                    .and_then(|job| job.status)
                    == Some(code)
                {
                    return Ok(());
                }
                anyhow::ensure!(
                    start.elapsed() < Duration::from_secs(10),
                    "종료 코드 {code} 대기 시간 초과"
                );
                thread::sleep(Duration::from_millis(10));
            }
        };
        ws.start_script(&ctx)?;
        wait(&mut ws, 7)?;
        assert!(ws.trees[ws.index].task.blocked);
        ws.persist();
        drop(ws);

        let mut restored = Workspace::new(None);
        restored.saved = State::load(&data)?;
        restored.directory = Some(data);
        restored.open(&root)?;
        assert!(restored.trees[restored.index].task.blocked);
        fs::write(root.join("setup.sh"), "exit 0\n")?;
        restored.start_script(&ctx)?;
        wait(&mut restored, 0)?;
        let tree = &mut restored.trees[restored.index];
        assert!(!tree.task.blocked);
        assert_eq!(tree.task.pending_request.as_ref(), Some(&request));
        assert!(matches!(
            tree.next_launch(&ctx, &restored.monitor.report, true)?,
            Some(Launch::New)
        ));
        Ok(())
    }

    #[test]
    fn only_finished_background_sessions_wait_for_selection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        anyhow::ensure!(
            std::process::Command::new("git")
                .current_dir(&root)
                .args(["init", "-q", "-b", "main"])
                .status()?
                .success()
        );
        let mut ws = Workspace::new(Some(&root));
        ws.directory = Some(root.join("state"));
        ws.monitor.fixture(&root);
        let report = &ws.monitor.report;
        let ctx = e::Context::default();
        let id = report.sessions[0].id.clone();
        let tree = &mut ws.trees[0];
        tree.task.thread = id.clone();
        for status in [
            Status::Running,
            Status::Waiting,
            Status::Disconnected,
            Status::Idle,
            Status::Completed,
        ] {
            let saved = id.clone();
            tree.restore = Some(Restore::Checking(Job::run(&ctx, move || {
                Ok(Some((saved, status)))
            })));
            let start = Instant::now();
            let action = loop {
                let action = tree.next_launch(&ctx, report, false)?;
                if action.is_some() || matches!(tree.restore, Some(Restore::OnSelect)) {
                    break action;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(1));
            };
            if matches!(status, Status::Idle | Status::Completed) {
                assert!(action.is_none());
                assert!(tree.next_launch(&ctx, report, false)?.is_none());
                assert!(matches!(tree.restore, Some(Restore::OnSelect)));
            } else {
                assert!(matches!(action, Some(Launch::Resume(ref target)) if target == &id));
            }
        }
        ws.persist();
        let saved = State::load(ws.directory.as_ref().unwrap())?;
        assert!(saved.tasks[&root].reopen);
        assert_eq!(saved.tasks[&root].thread, id);
        let tree = &mut ws.trees[0];
        assert!(
            matches!(tree.next_launch(&ctx, &ws.monitor.report, true)?, Some(Launch::Resume(target)) if target == id)
        );
        tree.restore = None;
        tree.task.pending_request = Some(PendingRequest {
            text: "첫 요청".into(),
            images: vec![],
        });
        assert!(matches!(
            tree.next_launch(&ctx, &ws.monitor.report, false)?,
            Some(Launch::New)
        ));
        Ok(())
    }

    #[test]
    fn missing_worktrees_stay_in_settings_and_keep_their_drafts() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut ws = Workspace::new(None);
        ws.directory = Some(tmp.path().into());
        let project = tmp.path().join("offline-project");
        ws.saved.projects.push(project.clone());
        ws.saved.tasks.insert(project, Task::default());
        for i in 0..5 {
            ws.saved.tasks.insert(
                tmp.path().join(format!("missing-{i}")),
                Task {
                    draft: format!("초안 {i}"),
                    ..Task::default()
                },
            );
        }
        assert_eq!(ws.inactive_tasks().count(), 5);
        let original = ws.saved.tasks.clone();
        let ctx = e::Context::default();
        ctx.memory_mut(|m| m.set_everything_is_visible(true));
        let render = |ws: &mut Workspace, settings: bool| {
            let frame = ctx.run(Default::default(), |ctx| {
                e::CentralPanel::default().show(ctx, |ui| {
                    if settings {
                        ws.settings_content(ui, 0, &mut false);
                    } else {
                        ws.sidebar(ui);
                    }
                });
            });
            frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    e::Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let sidebar = render(&mut ws, false);
        assert!(!sidebar.contains("연결되지 않은 작업"));
        assert!(!sidebar.contains("이전 작업 기록"));
        let settings = render(&mut ws, true);
        assert!(settings.contains("이전 작업 기록"));
        assert!(settings.contains("missing-4"));
        assert!(settings.contains("초안 있음"));
        assert!(!settings.contains("offline-project"));
        ws.persist();
        assert_eq!(State::load(tmp.path())?.tasks, original);
        Ok(())
    }
}
