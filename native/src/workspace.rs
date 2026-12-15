mod graph;
mod sessions;
mod tasks;
mod tools;
use crate::{
    MINT,
    git::{self, Change, Worktree},
    terminal::{Kind, Terminal},
};
use crate::{attachments, codex::bridge, jobs};
use crate::{
    codex::Monitor,
    storage::{State, Task},
};
use anyhow::{Context, Result};
use egui::{self as e, Color32 as C, Frame, RichText as Text, Ui, vec2};
use std::{collections::HashMap, path::Path};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
use tasks::Dialog;

const BASE: C = C::from_rgb(20, 22, 27);
const PANEL: C = C::from_rgb(26, 29, 35);
const SOFT: C = C::from_rgb(39, 44, 52);
const MUTED: C = C::from_rgb(162, 171, 186);
const LINE: C = C::from_rgb(52, 57, 66);
const RED: C = C::from_rgb(251, 139, 145);

pub fn style(ctx: &e::Context) {
    let mut fonts = e::FontDefinitions::default();
    let candidates = [
        "/System/Library/Fonts/Supplemental/AppleGothic.ttf",
        "C:/Windows/Fonts/malgun.ttf",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    if let Some(data) = candidates.iter().find_map(|p| std::fs::read(p).ok()) {
        fonts
            .font_data
            .insert("ko".into(), e::FontData::from_owned(data).into());
        for family in fonts.families.values_mut() {
            family.push("ko".into())
        }
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(e::Theme::Dark);
    ctx.style_mut_of(e::Theme::Dark, |s| {
        s.visuals = e::Visuals::dark();
        s.visuals.override_text_color = Some(C::from_gray(224));
        s.visuals.widgets.inactive.bg_fill = SOFT;
        s.visuals.widgets.inactive.weak_bg_fill = SOFT;
        s.visuals.widgets.hovered.weak_bg_fill = C::from_rgb(52, 60, 72);
        s.visuals.selection.stroke = e::Stroke::new(1_f32, MINT);
        s.visuals.extreme_bg_color = BASE;
        s.spacing.interact_size.y = 28.;
        s.visuals.widgets.hovered.bg_fill = C::from_rgb(52, 60, 72);
        s.visuals.selection.bg_fill = C::from_rgb(43, 75, 70);
        s.visuals.window_fill = PANEL;
        s.visuals.panel_fill = PANEL;
        s.visuals.widgets.noninteractive.bg_stroke = e::Stroke::new(1_f32, LINE);
        s.spacing.button_padding = vec2(10., 6.);
        s.spacing.item_spacing = vec2(6., 6.);
        s.animation_time = 0.;
    });
}
fn muted(text: impl Into<String>) -> Text {
    Text::new(text).color(MUTED).size(12.)
}
fn file_name(root: &Path) -> String {
    root.file_name()
        .unwrap_or(root.as_os_str())
        .to_string_lossy()
        .into_owned()
}
fn section(ui: &mut Ui, label: &str, count: usize) {
    ui.horizontal(|ui| {
        ui.label(Text::new(label).size(15.).strong());
        ui.label(muted(count.to_string()).monospace());
    });
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Terminal(Kind),
    Diff,
}

struct Changes {
    branch: Option<String>,
    files: Vec<Change>,
    preview: Option<(String, Result<String>)>,
}
impl Changes {
    fn read(repo: &Path, path: Option<String>) -> Result<Self> {
        let files = git::changes(repo)?;
        let preview = path.and_then(|name| {
            files
                .iter()
                .find(|f| f.path == name)
                .map(|f| (name, git::preview(repo, f)))
        });
        Ok(Self {
            files,
            preview,
            branch: git::branch(repo).ok(),
        })
    }
}

struct TreeState {
    tree: Worktree,
    sessions: sessions::Sessions,
    bridge: Option<bridge::Bridge>,
    startup: Option<jobs::Startup>,
    preparing: Option<jobs::Job<()>>,
    cli_ready: bool,
    validated: bool,
    verify: Option<jobs::Job<bool>>,
    pending: Option<(String, Vec<PathBuf>)>,
    panel: tools::Panel,
    reopen: bool,
    task: Task,
    repos: Vec<PathBuf>,
    repo: usize,
    scan: Option<mpsc::Receiver<Result<Vec<PathBuf>>>>,
    scanned: bool,
    changes: Option<mpsc::Receiver<Result<Changes>>>,

    terminals: HashMap<Kind, Terminal>,
    tab: Tab,
    diff: Option<(String, String)>,
    files: Vec<Change>,
    search: String,
}
impl TreeState {
    fn repo_path(&self) -> &Path {
        self.repos
            .get(self.repo)
            .map(PathBuf::as_path)
            .unwrap_or(&self.tree.root)
    }
    fn refresh(&mut self, ctx: &e::Context) {
        if self.changes.is_some() {
            return;
        }
        let repo = self.repo_path().to_owned();
        let path = self.diff.as_ref().map(|d| d.0.clone());
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        self.changes = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(Changes::read(&repo, path));
            wake.request_repaint();
        });
    }
    fn set_changes(&mut self, snapshot: Changes) -> Result<()> {
        if self.repo == 0
            && let Some(branch) = snapshot.branch
        {
            self.tree.branch = branch;
        }
        self.files = snapshot.files;
        if let Some((name, body)) = &mut self.diff {
            if !self.files.iter().any(|c| &c.path == name) {
                if self.panel.diffs.contains(name) {
                    self.clear_diff();
                }
            } else if let Some((path, preview)) = snapshot.preview
                && path == *name
            {
                *body = preview?;
            }
        }
        Ok(())
    }
    fn clear_diff(&mut self) {
        self.diff = None;
        if self.tab == Tab::Diff {
            self.tab = Tab::Terminal(if self.task.shell {
                Kind::Shell
            } else {
                Kind::Codex
            });
        }
    }
    fn switch_repo(&mut self, repo: usize) {
        self.panel.ignored = Default::default();
        self.panel.diffs.clear();
        self.repo = repo;
        self.changes = None;
        self.files.clear();
        self.clear_diff();
    }
    fn set_repos(&mut self, repos: Vec<PathBuf>) {
        let selected = self.repo_path().to_path_buf();
        self.repos.truncate(1);
        self.repos.extend(repos);
        if let Some(index) = self.repos.iter().position(|p| *p == selected) {
            self.repo = index;
        } else {
            self.switch_repo(0);
        }
    }
    fn open_file(&mut self, i: usize) -> Result<()> {
        let change = &self.files[i];
        let body = git::preview(self.repo_path(), change)?;
        if !self.panel.diffs.contains(&change.path) {
            self.panel.diffs.push(change.path.clone());
        }
        self.diff = Some((change.path.clone(), body));
        self.tab = Tab::Diff;
        Ok(())
    }
}

pub struct Workspace {
    clicks: (mpsc::Sender<PathBuf>, mpsc::Receiver<PathBuf>),
    awake: crate::desktop::Awake,
    tools: tools::Tools,
    trees: Vec<TreeState>,
    saved: State,
    directory: Option<PathBuf>,
    dirty: bool,
    creating: Option<(jobs::Job<PathBuf>, Dialog)>,
    dialog: Option<Dialog>,
    monitor: Monitor,
    last_refresh: Instant,

    index: usize,
    error: Option<String>,
    pub diff_button: Option<e::Pos2>,
    pub codex_button: Option<e::Pos2>,
}
impl Workspace {
    pub fn new(path: Option<&Path>) -> Self {
        let mut ws = Self {
            clicks: mpsc::channel(),
            awake: Default::default(),
            tools: Default::default(),
            trees: vec![],
            saved: State::default(),
            directory: None,
            dirty: false,
            creating: None,
            dialog: None,
            monitor: Monitor::default(),
            last_refresh: Instant::now(),
            index: 0,
            error: None,
            diff_button: None,
            codex_button: None,
        };
        if let Some(path) = path
            && let Err(err) = ws.open(path)
        {
            ws.error = Some(err.to_string())
        }
        ws
    }
    fn open(&mut self, path: &Path) -> Result<()> {
        let index = self.register(path)?;
        self.select(index)
    }
    fn register(&mut self, path: &Path) -> Result<usize> {
        let root = path.canonicalize()?;
        let trees = git::worktrees(&root)?;
        let current = trees
            .iter()
            .enumerate()
            .filter(|(_, t)| root.starts_with(&t.root))
            .max_by_key(|(_, t)| t.root.components().count())
            .map_or(0, |(i, _)| i);
        let target = trees[current].root.clone();
        for tree in trees {
            if let Some(existing) = self.trees.iter_mut().find(|s| s.tree.root == tree.root) {
                existing.tree.branch = tree.branch;
                continue;
            }
            let mut task = self
                .saved
                .tasks
                .get(&tree.root)
                .cloned()
                .unwrap_or_default();
            if let Some(defaults) = self.saved.tasks.get(&tree.project)
                && tree.root != tree.project
            {
                if task.base.is_empty() {
                    task.base = defaults.base.clone();
                }
                if task.startup.is_empty() {
                    task.startup = defaults.startup.clone();
                    task.manual = defaults.manual;
                }
            }
            if task.attachment_id.is_empty() {
                task.attachment_id = attachments::key(&tree.root);
            }
            self.trees.push(TreeState {
                repos: vec![tree.root.clone()],
                repo: 0,
                scan: None,
                scanned: false,
                changes: None,
                tree,
                sessions: Default::default(),
                bridge: None,
                startup: None,
                preparing: None,
                cli_ready: false,
                validated: false,
                verify: None,
                pending: None,
                panel: Default::default(),
                reopen: task.reopen,
                terminals: HashMap::new(),
                tab: Tab::Terminal(if task.shell { Kind::Shell } else { Kind::Codex }),
                task,
                diff: None,
                files: vec![],
                search: String::new(),
            });
        }
        self.trees
            .iter()
            .position(|s| s.tree.root == target)
            .context("Worktree를 찾지 못했습니다.")
    }
    fn select(&mut self, index: usize) -> Result<()> {
        self.index = index;
        self.dirty = true;
        self.error = None;
        self.last_refresh = Instant::now() - Duration::from_secs(10);
        if !self.monitor.enabled {
            let state = &mut self.trees[index];
            state.files = git::changes(state.repo_path())?;
        }
        Ok(())
    }
    fn update(&mut self, ctx: &e::Context) {
        let Some(state) = self.trees.get_mut(self.index) else {
            self.monitor.tick(ctx, Path::new(""), false);
            return;
        };
        let active = state.terminals.get(&Kind::Codex).is_some_and(|t| !t.closed);
        let before = self.monitor.revision;
        self.monitor.tick(ctx, &state.tree.root, active);
        if self.monitor.revision != before
            && let Some(s) = self
                .trees
                .iter_mut()
                .find(|s| s.tree.root == self.monitor.report.root)
        {
            s.sessions.items = self.monitor.report.sessions.clone();
        }
        let state = &mut self.trees[self.index];
        if self.monitor.enabled && (ctx.input(|i| i.focused) || !state.scanned) {
            if self.last_refresh.elapsed() >= Duration::from_secs(10) {
                self.last_refresh = Instant::now();
                state.refresh(ctx);
            }
            ctx.request_repaint_after(
                Duration::from_secs(10).saturating_sub(self.last_refresh.elapsed()),
            );
        }
        if let Some(pending) = &state.changes
            && let Ok(result) = pending.try_recv()
        {
            state.changes = None;
            if let Err(err) = result.and_then(|data| state.set_changes(data)) {
                self.error = Some(err.to_string());
            }
        }
        if !state.scanned && state.scan.is_none() {
            let (tx, rx) = mpsc::channel();
            let root = state.tree.root.clone();
            let wake = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(git::subrepos(&root));
                wake.request_repaint();
            });
            state.scan = Some(rx);
        }
        if let Some(scan) = &state.scan
            && let Ok(result) = scan.try_recv()
        {
            state.scan = None;
            state.scanned = true;
            match result {
                Ok(repos) => {
                    let previous = state.repo_path().to_owned();
                    state.set_repos(repos);
                    if previous != state.repo_path() {
                        state.refresh(ctx);
                    }
                }
                Err(err) => self.error = Some(err.to_string()),
            }
        }
    }
    pub fn fixture(&mut self) {
        if let Some(tree) = self.trees.get_mut(self.index) {
            self.monitor.fixture(&tree.tree.root);
            tree.sessions.items = self.monitor.report.sessions.clone();
            tree.task.name = "터미널 검증".into();
        }
    }
    pub fn start(
        &mut self,
        kind: Kind,
        cmd: portable_pty::CommandBuilder,
        ctx: &e::Context,
    ) -> Result<()> {
        let state = self
            .trees
            .get_mut(self.index)
            .context("저장소를 열어 주세요.")?;
        let term = Terminal::open(&state.tree.root, cmd, ctx.clone())?;
        state.terminals.insert(kind, term);
        state.tab = Tab::Terminal(kind);
        Ok(())
    }
    pub fn codex(&mut self) -> Result<&mut Terminal> {
        self.trees
            .get_mut(self.index)
            .and_then(|s| s.terminals.get_mut(&Kind::Codex))
            .context("Codex 터미널이 없습니다.")
    }
    pub fn tab(&self) -> Tab {
        self.trees[self.index].tab
    }
    pub fn receive(&mut self, ctx: &e::Context) -> bool {
        let mut focus = false;
        while self.dialog.is_none()
            && !self.tools.open()
            && let Ok(root) = self.clicks.1.try_recv()
        {
            if let Some(i) = self.trees.iter().position(|s| s.tree.root == root) {
                let _ = self.select(i);
                self.trees[i].tab = Tab::Terminal(Kind::Codex);
                self.trees[i].sessions.back();
                focus = true;
            }
        }
        for tree in &mut self.trees {
            if let Some(bridge) = &tree.bridge {
                for event in bridge.events.try_iter() {
                    match event {
                        Ok(id) => {
                            tree.task.thread = id;
                            self.dirty = true;
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            }
            for (kind, t) in &mut tree.terminals {
                let was_open = !t.closed;
                if let Err(err) = t.receive() {
                    self.error = Some(err.to_string());
                }
                if was_open && t.closed {
                    self.dirty = true;
                }
                if *kind == Kind::Codex
                    && self.directory.is_some()
                    && self.monitor.enabled
                    && let Some(msg) = t.alert()
                {
                    let tx = self.clicks.0.clone();
                    let root = tree.tree.root.clone();
                    let wake = ctx.clone();
                    crate::desktop::notify(
                        &self.saved.preferences,
                        format!("Lite IDE · {}", file_name(&tree.tree.root)),
                        msg,
                        move || {
                            let _ = tx.send(root.clone());
                            wake.request_repaint();
                        },
                    );
                }
            }
        }
        focus
    }
    fn sidebar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(Text::new("Lite IDE").strong().size(20.));
            ui.label(Text::new("NATIVE").size(10.).monospace().color(MINT));
        });
        self.tool_buttons(ui);
        ui.add_space(10.);
        if ui
            .add_sized(
                [ui.available_width(), 32.],
                e::Button::new("＋  프로젝트 열기"),
            )
            .clicked()
            && let Some(path) = rfd::FileDialog::new().pick_folder()
            && let Err(err) = self.open(&path)
        {
            self.error = Some(err.to_string())
        }
        if let Some(state) = self.trees.get(self.index)
            && !state.task.startup.is_empty()
            && ui
                .add_enabled(
                    !state.startup.as_ref().is_some_and(|s| s.status.is_none()),
                    e::Button::new("Startup 다시 실행"),
                )
                .clicked()
        {
            self.error = self.start_script(ui.ctx()).err().map(|e| e.to_string());
        }
        if let Some(state) = self.trees.get(self.index) {
            let mut create = false;
            let mut edit = false;
            let mut remove = false;
            ui.horizontal(|ui| {
                create = ui
                    .add_enabled(
                        self.creating.is_none(),
                        e::Button::new(Text::new("새 작업").color(MINT)),
                    )
                    .clicked();
                edit = ui.button("설정").clicked();
                if state.tree.root != state.tree.project {
                    remove = ui.button("정리").clicked();
                }
            });
            if self.creating.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Worktree 생성 중");
                });
            }
            if edit {
                self.dialog = Some(Dialog::Edit(state.task.clone()))
            }
            if remove {
                self.dialog = Some(Dialog::Remove {
                    discard: false,
                    changes: git::changes(&state.tree.root).map_or(state.files.len(), |v| v.len()),
                })
            }
            if create {
                self.begin_creation()
            }
        }
        ui.add_space(10.);
        section(ui, "Worktree", self.trees.len());
        ui.separator();
        let mut select = None;
        if self.monitor.enabled {
            e::TopBottomPanel::bottom("limits")
                .frame(Frame::new().inner_margin(6))
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(Text::new("Codex 한도").strong());
                        let busy = self.monitor.busy();
                        if ui
                            .add_enabled(
                                !busy,
                                e::Button::new(if busy { "조회 중" } else { "새로고침" }),
                            )
                            .clicked()
                        {
                            self.monitor.refresh();
                            ui.ctx().request_repaint();
                        }
                    });
                    let report = &self.monitor.report;
                    if !self.monitor.error.is_empty() || !report.error.is_empty() {
                        let err = if self.monitor.error.is_empty() {
                            &report.error
                        } else {
                            &self.monitor.error
                        };
                        ui.label(muted("조회 실패 · 다시 연결해 주세요."))
                            .on_hover_text(err);
                    } else if report.quota.is_empty() && !self.monitor.busy() {
                        ui.label(muted("한도 정보가 없습니다."));
                    } else {
                        for text in &report.quota {
                            ui.label(muted(text));
                        }
                    }
                });
        }
        e::ScrollArea::vertical().show(ui, |ui| {
            for (i, s) in self.trees.iter().enumerate() {
                if i == 0 || self.trees[i - 1].tree.project != s.tree.project {
                    ui.add(
                        e::Label::new(Text::new(file_name(&s.tree.project)).strong()).truncate(),
                    )
                    .on_hover_text(s.tree.project.display().to_string());
                }
                let selected = i == self.index;
                let title = if s.task.name.is_empty() {
                    file_name(&s.tree.root)
                } else {
                    s.task.name.clone()
                };
                let active = s.terminals.values().any(|t| !t.closed);
                let inner = Frame::new()
                    .fill(if self.saved.preferences.light {
                        if selected {
                            C::from_rgb(204, 232, 225)
                        } else {
                            C::from_gray(242)
                        }
                    } else if selected {
                        SOFT
                    } else {
                        PANEL
                    })
                    .corner_radius(6)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                Text::new(if s.terminals.values().any(|t| t.waiting) {
                                    "!"
                                } else if active {
                                    "●"
                                } else {
                                    "○"
                                })
                                .color(if active {
                                    MINT
                                } else {
                                    MUTED
                                }),
                            );
                            ui.add(e::Label::new(Text::new(title).size(14.)).truncate());
                        });
                        ui.add(e::Label::new(muted(&s.tree.branch).monospace()).truncate());
                    });
                let response = inner
                    .response
                    .interact(e::Sense::click())
                    .on_hover_text(s.tree.root.display().to_string());
                if response.hovered() {
                    ui.painter()
                        .rect_stroke(response.rect, 6, (1., MUTED), e::StrokeKind::Inside);
                }
                if response.clicked() {
                    select = Some(i)
                }
            }
        });
        if let Some(i) = select {
            self.error = self.select(i).err().map(|e| e.to_string())
        }
    }
    fn changes(&mut self, ui: &mut Ui) {
        let Some(state) = self.trees.get_mut(self.index) else {
            return;
        };
        ui.horizontal(|ui| {
            section(ui, "변경 사항", state.files.len());
            ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                if ui.button("새로고침").clicked() {
                    state.scanned = false;
                    state.refresh(ui.ctx());
                    ui.ctx().request_repaint();
                }
            });
        });
        let mut repo = state.repo;
        if state.repos.len() > 1 {
            e::ScrollArea::horizontal()
                .id_salt("repo-tabs")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (i, path) in state.repos.iter().enumerate() {
                            let name = if i == 0 {
                                "메인 레포".to_string()
                            } else {
                                file_name(path)
                            };
                            if ui
                                .selectable_label(repo == i, name)
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                repo = i
                            }
                        }
                    })
                });
        }
        if repo != state.repo {
            state.switch_repo(repo);
            state.refresh(ui.ctx());
        }
        ui.add_space(5.);
        ui.add(
            e::TextEdit::singleline(&mut state.search)
                .hint_text("파일 검색")
                .desired_width(f32::INFINITY)
                .margin(e::Margin::same(7)),
        );
        ui.add_space(4.);
        let mut open = None;
        if self.monitor.enabled {
            let repo = state.repo_path().to_path_buf();
            if let Some(path) = state.panel.ignored.ui(ui, &repo, &mut self.error) {
                let change = Change {
                    status: "??".into(),
                    path: path.clone(),
                };
                match git::preview(&repo, &change) {
                    Ok(body) => {
                        state.diff = Some((path, body));
                        state.tab = Tab::Diff;
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
        }
        let query = state.search.to_lowercase();
        self.diff_button = None;
        e::ScrollArea::vertical().show(ui, |ui| {
            if state.files.is_empty() {
                ui.label(muted(if state.changes.is_some() {
                    "변경 사항 확인 중"
                } else {
                    "변경된 파일이 없습니다."
                }));
            }
            let mut shown = std::collections::HashSet::new();
            for (i, file) in state.files.iter().enumerate() {
                if !query.is_empty() && !file.path.to_lowercase().contains(&query) {
                    continue;
                }
                let mut depth = 0;
                let mut collapsed = false;
                for (idx, _) in file.path.match_indices('/') {
                    let path = &file.path[..idx];
                    let is_open = !state.panel.collapsed.contains(path) || !query.is_empty();
                    if shown.insert(path) {
                        ui.horizontal(|ui| {
                            ui.add_space(12. * depth as f32);
                            if ui
                                .selectable_label(
                                    false,
                                    format!(
                                        "{} {}",
                                        if is_open { "▾" } else { "▸" },
                                        file_name(Path::new(path))
                                    ),
                                )
                                .clicked()
                            {
                                if is_open {
                                    state.panel.collapsed.insert(path.to_string());
                                } else {
                                    state.panel.collapsed.remove(path);
                                }
                            }
                        });
                    }
                    if !is_open {
                        collapsed = true;
                        break;
                    }
                    depth += 1;
                }
                if collapsed {
                    continue;
                }
                let selected = state.tab == Tab::Diff
                    && state.diff.as_ref().is_some_and(|(p, _)| p == &file.path);
                ui.horizontal(|ui| {
                    ui.add_space(12. * depth as f32);
                    let color = match file.status.as_str() {
                        "D" => RED,
                        "A" | "??" => MINT,
                        _ => C::from_rgb(249, 196, 123),
                    };
                    ui.label(Text::new(&file.status).monospace().color(color));
                    let row = ui
                        .add_sized(
                            [ui.available_width(), 25.],
                            e::Button::selectable(selected, file_name(Path::new(&file.path)))
                                .truncate(),
                        )
                        .on_hover_text(&file.path);
                    self.diff_button.get_or_insert(row.rect.center());
                    row.context_menu(|ui| {
                        for (label, reveal) in
                            [("기본 앱으로 열기", false), ("폴더에서 보기", true)]
                        {
                            if ui.button(label).clicked() {
                                self.error =
                                    crate::desktop::open(state.repo_path(), &file.path, reveal)
                                        .err()
                                        .map(|e| e.to_string());
                                ui.close();
                            }
                        }
                        if ui.button("경로 복사").clicked() {
                            ui.ctx().copy_text(
                                state.repo_path().join(&file.path).display().to_string(),
                            );
                            ui.close();
                        }
                    });
                    if row.clicked() {
                        open = Some(i)
                    }
                });
            }
        });
        if let Some(i) = open {
            self.error = state.open_file(i).err().map(|e| e.to_string())
        }
    }
    fn center(&mut self, ui: &mut Ui) {
        let Some(state) = self.trees.get_mut(self.index) else {
            ui.centered_and_justified(|ui| {
                ui.label("프로젝트 열기에서 Git 저장소를 선택해 주세요.")
            });
            return;
        };
        ui.horizontal(|ui| {
            for kind in [Kind::Codex, Kind::Shell] {
                let running = state.terminals.get(&kind).is_some_and(|t| !t.closed);
                let label = if running {
                    format!("●  {}", kind.label())
                } else {
                    kind.label().to_owned()
                };
                let btn = ui.selectable_label(
                    state.tab == Tab::Terminal(kind),
                    Text::new(label)
                        .color(if running { MINT } else { MUTED })
                        .size(14.),
                );
                if kind == Kind::Codex {
                    self.codex_button = Some(btn.rect.center())
                }
                if btn.clicked() {
                    state.task.shell = kind == Kind::Shell;
                    state.tab = Tab::Terminal(kind);
                    self.dirty = true;
                }
            }
            if !state.panel.diffs.is_empty() {
                ui.menu_button(format!("파일 {}", state.panel.diffs.len()), |ui| {
                    for path in state.panel.diffs.clone() {
                        ui.horizontal(|ui| {
                            if ui.small_button("×").clicked() {
                                state.panel.diffs.retain(|p| p != &path);
                                if state.diff.as_ref().is_some_and(|d| d.0 == path) {
                                    state.clear_diff();
                                }
                            }
                            if ui.button(&path).clicked()
                                && let Some(i) = state.files.iter().position(|f| f.path == path)
                            {
                                self.error = state.open_file(i).err().map(|e| e.to_string());
                                ui.close();
                            }
                        });
                    }
                });
            }
            if let Some((path, _)) = &state.diff
                && ui
                    .add(e::Button::selectable(state.tab == Tab::Diff, path).truncate())
                    .clicked()
            {
                state.tab = Tab::Diff
            }
        });
        ui.separator();
        match state.tab {
            Tab::Diff => {
                if let Some((path, body)) = &state.diff {
                    e::ScrollArea::both().id_salt(path).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.;
                        for line in body.lines() {
                            let tint = match line.as_bytes().first() {
                                Some(b'+') => MINT,
                                Some(b'-') => RED,
                                Some(b'@') => C::LIGHT_BLUE,
                                _ => MUTED,
                            };
                            ui.add(e::Label::new(Text::new(line).monospace().color(tint)).extend());
                        }
                    });
                }
            }
            Tab::Terminal(kind) => {
                if kind == Kind::Codex && self.startup_panel(ui) {
                    return;
                }
                if kind == Kind::Codex && self.trees[self.index].preparing.is_some() {
                    ui.spinner();
                    ui.label("Codex 버전 확인 중");
                    return;
                }
                if kind == Kind::Codex && self.trees[self.index].pending.is_some() {
                    ui.label("Codex 연결 대기 중");
                    if ui.button("첫 요청 전송 취소").clicked()
                        && let Some((text, _)) = self.trees[self.index].pending.take()
                    {
                        ui.ctx().copy_text(text);
                        self.error = Some("요청을 클립보드에 복사했습니다.".into());
                    }
                    return;
                }
                let state = &mut self.trees[self.index];
                if kind == Kind::Codex
                    && state.sessions.render(
                        ui,
                        &state.tree.root,
                        &mut state.task,
                        self.saved.preferences.retention,
                        &mut self.dirty,
                    )
                {
                    return;
                }
                let mut launch = None;
                let running = state.terminals.get(&kind).is_some_and(|t| !t.closed);
                if running {
                    if self.monitor.enabled
                        && let Err(e) = state.terminal_tools(kind, ui)
                    {
                        self.error = Some(e.to_string());
                    }
                    ui.horizontal_wrapped(|ui| {
                        if kind == Kind::Codex
                            && self.dialog.is_none()
                            && !self.tools.open()
                            && let Some(dir) = &self.directory
                            && state.bridge.is_some()
                            && let Ok(path) = attachments::manifest(dir, &state.task.attachment_id)
                        {
                            let mut text = String::new();
                            if let Err(e) = tools::attachment_ui(ui, &path, &mut text) {
                                self.error = Some(e.to_string());
                            }
                            if !text.is_empty()
                                && let Some(term) = state.terminals.get_mut(&kind)
                                && let Err(e) = term.input(&e::Event::Paste(text))
                            {
                                self.error = Some(e.to_string());
                            }
                        }
                        if !state.task.draft.is_empty()
                            && ui.button("입력 가져오기").clicked()
                            && let Some(term) = state.terminals.get_mut(&kind)
                        {
                            match term.input(&e::Event::Paste(state.task.draft.clone())) {
                                Ok(()) => {
                                    state.task.draft.clear();
                                    self.dirty = true;
                                }
                                Err(e) => self.error = Some(e.to_string()),
                            }
                        }
                        if ui.button("터미널 종료").clicked() {
                            self.dialog = Some(Dialog::Stop(kind))
                        }
                        if let Some(term) = state.terminals.get_mut(&kind) {
                            if ui.button("화면 복사").clicked() {
                                ui.ctx().copy_text(term.text());
                            }
                            if ui.button("파일 경로 삽입").clicked()
                                && let Some(paths) = rfd::FileDialog::new().pick_files()
                            {
                                let paths = paths
                                    .iter()
                                    .map(|p| serde_json::to_string(p).unwrap_or_default())
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                if let Err(err) = term.input(&e::Event::Paste(paths)) {
                                    self.error = Some(err.to_string())
                                }
                            }
                        }
                        if kind == Kind::Codex && self.monitor.report.root == state.tree.root {
                            let children = self
                                .monitor
                                .report
                                .sessions
                                .iter()
                                .filter(|s| s.child)
                                .collect::<Vec<_>>();
                            if !children.is_empty() {
                                ui.menu_button(
                                    format!("서브에이전트 {}", children.len()),
                                    |ui| {
                                        for child in children {
                                            ui.label(format!(
                                                "{}  {}",
                                                if child.running {
                                                    "실행 중"
                                                } else {
                                                    "기록"
                                                },
                                                child.title
                                            ));
                                        }
                                    },
                                );
                            }
                        }
                    });
                } else if kind == Kind::Codex {
                    let current = self.monitor.report.root == state.tree.root;
                    ui.add_space(20.);
                    ui.heading(if state.task.name.is_empty() {
                        file_name(&state.tree.root)
                    } else {
                        state.task.name.clone()
                    });
                    ui.label(muted(state.tree.root.display().to_string()));
                    ui.horizontal(|ui| {
                        if ui.button(Text::new("새 대화 시작").color(MINT)).clicked() {
                            launch = Some(false)
                        }
                        if self
                            .monitor
                            .report
                            .can_resume(&state.tree.root, &state.task.thread)
                            && ui
                                .button("저장된 대화 이어가기")
                                .on_hover_text(&state.task.thread)
                                .clicked()
                        {
                            launch = Some(true)
                        }
                        if self.monitor.enabled && ui.button("세션 새로고침").clicked() {
                            self.monitor.refresh();
                        }
                    });
                    let sessions = &self.monitor.report.sessions;
                    if current && !sessions.is_empty() {
                        ui.separator();
                        ui.label(muted("이 Worktree의 대화"));
                        e::ScrollArea::vertical()
                            .max_height(ui.available_height() * 0.55)
                            .show(ui, |ui| {
                                for session in sessions {
                                    let label = if session.child {
                                        "서브"
                                    } else if session.running {
                                        "작업 중"
                                    } else {
                                        "대화"
                                    };
                                    let text = format!("{}   {}", label, session.title);
                                    if ui
                                        .add_enabled(
                                            !session.child,
                                            e::Button::new(text).truncate(),
                                        )
                                        .on_hover_text(&session.id)
                                        .clicked()
                                    {
                                        state.task.thread = session.id.clone();
                                        launch = Some(true)
                                    }
                                }
                            });
                    }
                } else if ui.button("셸 시작").clicked() {
                    launch = Some(false)
                }
                if let Some(term) = state.terminals.get_mut(&kind) {
                    if term.closed {
                        ui.label(muted("터미널이 종료되었습니다."));
                    }
                    ui.add_enabled_ui(
                        self.dialog.is_none() && !self.tools.open() && state.panel.search.is_none(),
                        |ui| {
                            if let Err(err) = term.draw(ui) {
                                self.error = Some(err.to_string())
                            }
                        },
                    );
                }
                if let Some(resume) = launch {
                    self.error = self
                        .launch(kind, resume, "", &[], ui.ctx())
                        .err()
                        .map(|e| e.to_string());
                    ui.ctx().request_repaint();
                }
            }
        }
    }
    pub fn is_installing(&self) -> bool {
        self.tools.exiting
    }
    pub fn draw(&mut self, ctx: &e::Context) {
        let light = self.saved.preferences.light;
        let theme = if light {
            e::Theme::Light
        } else {
            e::Theme::Dark
        };
        if ctx.theme() != theme {
            ctx.set_theme(theme);
        }
        let panel_color = if light { C::from_gray(242) } else { PANEL };
        if self.monitor.enabled {
            self.awake
                .update(self.monitor.report.sessions.iter().any(|s| s.running));
        }
        self.poll_create(ctx);
        self.update(ctx);
        self.poll_tools(ctx);
        e::TopBottomPanel::bottom("status")
            .frame(Frame::new().fill(panel_color).inner_margin(8))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(err) = &self.error {
                        ui.colored_label(RED, err);
                        if ui.button("닫기").clicked() {
                            self.error = None;
                        }
                    } else if let Some(s) = self.trees.get(self.index) {
                        ui.label(Text::new(&s.tree.branch).monospace().color(MINT));
                        ui.separator();
                        ui.add(e::Label::new(muted(s.tree.root.display().to_string())).truncate());
                    }
                });
            });
        let frame = Frame::new().fill(panel_color).inner_margin(14);
        let left = e::SidePanel::left("worktrees")
            .default_width(self.saved.preferences.left)
            .width_range(165. ..=360.)
            .frame(frame)
            .show(ctx, |ui| self.sidebar(ui));
        let w = left.response.rect.width();
        if (self.saved.preferences.left - w).abs() > 1. && !ctx.input(|i| i.pointer.any_down()) {
            self.saved.preferences.left = w;
            self.dirty = true;
        }
        if !self.saved.preferences.hide_changes {
            let right = e::SidePanel::right("changes")
                .default_width(self.saved.preferences.right)
                .width_range(190. ..=420.)
                .frame(frame)
                .show(ctx, |ui| {
                    ui.push_id(self.index, |ui| self.changes(ui));
                });
            let w = right.response.rect.width();
            if (self.saved.preferences.right - w).abs() > 1. && !ctx.input(|i| i.pointer.any_down())
            {
                self.saved.preferences.right = w;
                self.dirty = true;
            }
        }
        e::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(if light { C::WHITE } else { BASE })
                    .inner_margin(10),
            )
            .show(ctx, |ui| {
                ui.push_id(self.index, |ui| self.center(ui));
            });
        self.show_tools(ctx);
        self.show_dialog(ctx);
        if self.dirty {
            self.persist();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        process::Command,
        time::{Duration, Instant},
    };

    #[test]
    fn switching_worktrees_keeps_the_original_pty_and_tab() -> Result<()> {
        let parent = std::env::temp_dir().join(format!("native-trees-{}", std::process::id()));
        fs::create_dir(&parent)?;
        let repo = parent.join("project");
        let linked = parent.join("별도 작업");
        fs::create_dir(&repo)?;
        for args in [
            vec!["init", "-b", "main"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=native@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            ],
            vec!["worktree", "add", "-b", "task", linked.to_str().unwrap()],
        ] {
            let result = Command::new("git").args(args).current_dir(&repo).output()?;
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        {
            let mut ws = Workspace::new(Some(&linked));
            assert_eq!(ws.index, 1);
            let mut cmd = portable_pty::CommandBuilder::new("/bin/sh");
            cmd.args(["-c", "read input; echo received=$input"]);
            ws.start(Kind::Shell, cmd, &e::Context::default())?;
            ws.trees[1]
                .terminals
                .get_mut(&Kind::Shell)
                .unwrap()
                .input(&e::Event::Text("before".into()))?;
            ws.select(0)?;
            assert!(ws.tab() == Tab::Terminal(Kind::Codex));
            ws.select(1)?;
            assert!(ws.tab() == Tab::Terminal(Kind::Shell));
            let term = ws.trees[1].terminals.get_mut(&Kind::Shell).unwrap();
            term.input(&e::Event::Text("-after\r".into()))?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while !term.text().contains("received=before-after") {
                term.receive()?;
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        fs::remove_dir_all(parent)?;
        Ok(())
    }
}
