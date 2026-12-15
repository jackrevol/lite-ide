mod chrome;
mod diff;
mod input;
mod quota;
mod sidebar;
use chrome::{Icon, bar, icon, place_icon};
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
    codex::{Monitor, Status},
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

const BASE: C = C::from_rgb(24, 24, 27);
const PANEL: C = C::from_rgb(20, 20, 22);
const SOFT: C = C::from_rgb(43, 43, 48);
const MUTED: C = C::from_rgb(145, 145, 155);
const LINE: C = C::from_rgb(37, 37, 40);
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
    for (family, paths) in [
        (
            e::FontFamily::Proportional,
            [
                "/System/Library/Fonts/Helvetica.ttc",
                "C:/Windows/Fonts/segoeui.ttf",
            ],
        ),
        (
            e::FontFamily::Monospace,
            [
                "/System/Library/Fonts/Menlo.ttc",
                "C:/Windows/Fonts/consola.ttf",
            ],
        ),
    ] {
        if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
            let key = format!("system-{family:?}");
            fonts
                .font_data
                .insert(key.clone(), e::FontData::from_owned(bytes).into());
            fonts.families.entry(family).or_default().insert(0, key);
        }
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(e::Theme::Dark);
    for theme in [e::Theme::Dark, e::Theme::Light] {
        ctx.style_mut_of(theme, |s| {
            let dark = theme == e::Theme::Dark;
            let fill = if dark { BASE } else { C::WHITE };
            let surface = if dark {
                C::from_rgb(32, 32, 35)
            } else {
                C::from_rgb(248, 248, 249)
            };
            let line = if dark { LINE } else { C::from_gray(224) };
            let hover = if dark { SOFT } else { C::from_gray(232) };
            s.visuals = if dark {
                e::Visuals::dark()
            } else {
                e::Visuals::light()
            };
            let foreground = if dark {
                C::from_rgb(228, 228, 231)
            } else {
                C::from_gray(35)
            };
            s.visuals.widgets.noninteractive.fg_stroke.color = foreground;
            s.visuals.widgets.inactive.fg_stroke.color = foreground;
            s.visuals.widgets.hovered.fg_stroke.color = foreground;
            s.visuals.widgets.active.fg_stroke.color = foreground;
            s.visuals.widgets.inactive.bg_fill = if dark {
                C::from_gray(57)
            } else {
                C::from_gray(215)
            };
            s.visuals.weak_text_color = Some(if dark {
                MUTED
            } else {
                C::from_rgb(103, 103, 113)
            });
            s.visuals.widgets.inactive.weak_bg_fill = surface;
            s.visuals.slider_trailing_fill = true;
            s.visuals.widgets.hovered.weak_bg_fill = hover;
            s.visuals.widgets.hovered.bg_fill = hover;
            s.visuals.widgets.noninteractive.bg_stroke = e::Stroke::new(1_f32, line);
            s.visuals.widgets.inactive.bg_stroke =
                e::Stroke::new(1_f32, if dark { C::from_gray(57) } else { line });
            s.visuals.selection.bg_fill = if dark {
                C::from_rgb(58, 69, 94)
            } else {
                C::from_rgb(209, 224, 255)
            };
            s.visuals.selection.stroke = e::Stroke::new(1_f32, chrome::ACCENT);
            s.visuals.extreme_bg_color = fill;
            s.visuals.window_fill = surface;
            s.visuals.panel_fill = fill;
            s.visuals.window_corner_radius = e::CornerRadius::same(12);
            s.visuals.window_stroke =
                e::Stroke::new(1_f32, if dark { C::from_gray(58) } else { line });
            s.spacing.window_margin = e::Margin::same(16);
            s.spacing.interact_size.y = 30.;
            s.spacing.button_padding = vec2(10., 6.);
            s.spacing.item_spacing = vec2(7., 8.);
            s.animation_time = 0.;
            for style in [e::TextStyle::Body, e::TextStyle::Button] {
                s.text_styles.insert(style, e::FontId::proportional(12.5));
            }
            s.text_styles
                .insert(e::TextStyle::Heading, e::FontId::proportional(16.));
        });
    }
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
    live: Option<Status>,
    startup: Option<jobs::Startup>,
    preparing: Option<jobs::Job<()>>,
    cli_ready: bool,
    validated: bool,
    verify: Option<jobs::Job<bool>>,
    pending: Option<(String, Vec<PathBuf>)>,
    panel: tools::Panel,
    reopen: bool,
    resume_error: Option<String>,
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
    fn status(&self, kind: Kind) -> Status {
        if self
            .startup
            .as_ref()
            .is_some_and(|job| job.status.is_none())
        {
            return Status::Startup;
        }
        if kind != Kind::Codex {
            return Status::Disconnected;
        }
        let Some(term) = self.terminals.get(&kind).filter(|t| !t.closed) else {
            return Status::Disconnected;
        };
        if term.waiting {
            return Status::Waiting;
        }
        self.live
            .or_else(|| {
                self.sessions
                    .items
                    .iter()
                    .find(|s| !s.child && s.id == self.task.thread)
                    .map(|s| s.status)
            })
            .unwrap_or(Status::Disconnected)
    }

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
        let active_was_tracked = self
            .diff
            .as_ref()
            .is_some_and(|(name, _)| self.panel.diffs.contains(name));
        self.panel
            .diffs
            .retain(|path| self.files.iter().any(|f| &f.path == path));
        if let Some((name, body)) = &mut self.diff {
            if !self.files.iter().any(|c| &c.path == name) {
                if active_was_tracked {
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
    keyboard: Option<(usize, Kind)>,
    pub drag_title: bool,
    pub zoom_title: bool,
    folded: std::collections::HashSet<PathBuf>,
    quota_open: bool,
    clicks: (mpsc::Sender<PathBuf>, mpsc::Receiver<PathBuf>),
    awake: crate::desktop::Awake,
    tools: tools::Tools,
    trees: Vec<TreeState>,
    saved: State,
    directory: Option<PathBuf>,
    fixture_dir: Option<PathBuf>,
    dirty: bool,
    creating: Option<(jobs::Job<PathBuf>, Dialog)>,
    dialog: Option<Dialog>,
    monitor: Monitor,
    last_refresh: Instant,

    index: usize,
    error: Option<String>,
    pub diff_button: Option<e::Pos2>,
    pub second_file: Option<e::Pos2>,
    pub codex_button: Option<e::Pos2>,
}
impl Workspace {
    pub fn new(path: Option<&Path>) -> Self {
        let mut ws = Self {
            clicks: mpsc::channel(),
            keyboard: None,
            drag_title: false,
            zoom_title: false,
            folded: Default::default(),
            quota_open: false,
            awake: Default::default(),
            tools: Default::default(),
            trees: vec![],
            saved: State::default(),
            directory: None,
            fixture_dir: None,
            dirty: false,
            creating: None,
            dialog: None,
            monitor: Monitor::default(),
            last_refresh: Instant::now(),
            index: 0,
            error: None,
            diff_button: None,
            second_file: None,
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
                live: None,
                startup: None,
                preparing: None,
                cli_ready: false,
                validated: false,
                verify: None,
                pending: None,
                panel: Default::default(),
                reopen: task.reopen,
                resume_error: None,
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
        self.folded.remove(&self.trees[index].tree.project);
        self.dirty = true;
        self.error = None;
        self.last_refresh = Instant::now() - Duration::from_secs(10);
        if !self.monitor.enabled {
            let state = &mut self.trees[index];
            state.files = git::changes(state.repo_path())?;
        }
        Ok(())
    }
    fn select_task(&mut self, index: usize, ctx: &e::Context) -> Result<()> {
        self.select(index)?;
        let s = &mut self.trees[index];
        if s.tree.root != s.tree.project
            && s.terminals.is_empty()
            && !s.task.blocked
            && s.pending.is_none()
            && !s.reopen
            && s.preparing.is_none()
            && self.directory.is_some()
        {
            if s.task.shell {
                self.launch(Kind::Shell, false, "", &[], ctx)?;
            } else if !s.task.thread.is_empty() {
                s.resume_error = None;
                s.reopen = true;
            } else {
                s.pending = Some((String::new(), Vec::new()));
            }
        }
        ctx.request_repaint();
        Ok(())
    }
    fn update(&mut self, ctx: &e::Context) {
        let Some(state) = self.trees.get_mut(self.index) else {
            self.monitor.tick(ctx, Path::new(""), false);
            return;
        };
        let active = state.status(Kind::Codex).active()
            || state
                .sessions
                .items
                .iter()
                .any(|s| s.child && s.status.active())
            || (state.live.is_none()
                && state.terminals.get(&Kind::Codex).is_some_and(|t| !t.closed));
        let before = self.monitor.revision;
        self.monitor.tick(ctx, &state.tree.root, active);
        if self.monitor.revision != before
            && let Some(s) = self
                .trees
                .iter_mut()
                .find(|s| s.tree.root == self.monitor.report.root)
        {
            s.sessions.items = self.monitor.report.sessions.clone();
            if let Some(live) = s.live
                && let Some(session) = s.sessions.items.iter_mut().find(|v| v.id == s.task.thread)
            {
                session.status = live;
            }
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
    pub fn usage_fixture(&mut self, step: usize, ctx: &e::Context) {
        match step {
            24 => {
                self.quota_open = true;
                self.trees[self.index].live = Some(Status::Waiting);
            }
            31 => {
                self.open_page(tools::Page::Usage, ctx);
            }
            38 => {
                self.trees[self.index].live = Some(Status::Completed);
                self.quota_open = false;
            }
            _ => {}
        }
    }
    pub fn fixture_view(&self) -> &'static str {
        if self.saved.preferences.hide_changes {
            "hidden"
        } else if self.tools.page == tools::Page::Settings {
            "settings"
        } else if self.tools.page == tools::Page::Jump {
            "jump"
        } else if self.tools.page == tools::Page::Usage {
            "history"
        } else if self.quota_open {
            "limits"
        } else if matches!(self.dialog, Some(Dialog::Create { .. })) {
            "new-task"
        } else if self.trees[self.index].panel.search.is_some() {
            "search"
        } else {
            "terminal"
        }
    }
    pub fn reconnect_fixture(&mut self, start: bool) {
        let tree = &mut self.trees[self.index];
        tree.reopen = start;
        tree.scanned = start;
        if start {
            self.saved.preferences.light = std::env::var_os("LITE_NATIVE_LIGHT").is_some();
            tree.task.thread = "00000000-aaaa-1111-2222-0123456789ab".into();
            tree.set_repos(
                [
                    "api",
                    "긴-이름을-사용하는-서브-레포지토리",
                    "desktop",
                    "tools",
                ]
                .map(|name| tree.tree.root.join(name))
                .to_vec(),
            );
        } else {
            tree.task.thread.clear();
            tree.set_repos(vec![]);
        }
    }
    pub fn fixture(&mut self) {
        self.saved.preferences.light = std::env::var_os("LITE_NATIVE_LIGHT").is_some();
        if let Some(tree) = self.trees.get_mut(self.index) {
            self.fixture_dir = Some(tree.tree.root.join(".git/fixture"));
            self.monitor.fixture(&tree.tree.root);
            self.tools.history = Some(crate::usage::History::fixture());
            tree.sessions.items = self.monitor.report.sessions.clone();
            tree.task.name = "터미널 검증".into();
            tree.live = Some(Status::Completed);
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
    pub fn search_result(&self) -> Option<(usize, usize)> {
        self.trees[self.index]
            .panel
            .search
            .as_ref()
            .map(|s| (s.current, s.count))
    }
    pub fn first_file_active(&self) -> bool {
        let s = &self.trees[self.index];
        s.panel.diffs.len() == 1 && s.diff.as_ref().is_some_and(|(p, _)| p == &s.files[0].path)
    }
    pub fn active_close(&self) -> Option<e::Pos2> {
        self.trees[self.index].sessions.active_close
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
        for (i, tree) in self.trees.iter_mut().enumerate() {
            if let Some(bridge) = &tree.bridge {
                for event in bridge.events.try_iter() {
                    match event {
                        Ok(bridge::Event::Bound(id, status)) => {
                            tree.task.thread = id;
                            tree.live = Some(status);
                            if let Some(s) = tree
                                .sessions
                                .items
                                .iter_mut()
                                .find(|s| s.id == tree.task.thread)
                            {
                                s.status = status;
                            }
                            self.dirty = true;
                        }
                        Ok(bridge::Event::Changed(id, status)) => {
                            if id == tree.task.thread {
                                tree.live = Some(status);
                                if status.finished()
                                    && let Some(term) = tree.terminals.get_mut(&Kind::Codex)
                                {
                                    term.waiting = false;
                                }
                            }
                            if let Some(s) = tree.sessions.items.iter_mut().find(|s| s.id == id) {
                                s.status = status;
                            }
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            }
            for (kind, t) in &mut tree.terminals {
                t.set_foreground(i == self.index && tree.tab == Tab::Terminal(*kind));
                let was_open = !t.closed;
                if let Err(err) = t.receive() {
                    self.error = Some(err.to_string());
                }
                if was_open && t.closed {
                    if *kind == Kind::Codex {
                        tree.live = None;
                        tree.bridge = None;
                    }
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
    fn changes(&mut self, ui: &mut Ui) {
        chrome::compact(ui);
        let mut refresh = false;
        e::TopBottomPanel::bottom("connection")
            .frame(Frame::new().inner_margin(e::Margin::symmetric(10, 4)))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    let ok = self.monitor.report.quota.checked.is_some()
                        && self.monitor.error.is_empty();
                    let (r, _) = ui.allocate_exact_size(vec2(9., 10.), e::Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 2.8, if ok { MINT } else { MUTED });
                    ui.label(muted(if ok {
                        "Codex 계정 연결됨"
                    } else if self.monitor.report.quota.checked.is_none()
                        && self.monitor.error.is_empty()
                        && self.monitor.report.error.is_empty()
                    {
                        "Codex 연결 중"
                    } else {
                        "Codex 연결 확인 필요"
                    }));
                    ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                        refresh = icon(ui, Icon::Refresh, "Codex 다시 연결").clicked();
                    });
                });
            });
        if refresh {
            self.monitor.refresh();
            ui.ctx().request_repaint();
        }
        let count = self.trees.get(self.index).map_or(0, |s| s.files.len());
        bar(ui, 37., |ui| {
            ui.add_space(9.);
            place_icon(ui, Icon::Graph);
            ui.label("변경 사항");
            chrome::badge(ui, count);
            ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
                ui.add_space(9.);
                if icon(ui, Icon::Refresh, "변경 사항 새로고침").clicked()
                    && let Some(state) = self.trees.get_mut(self.index)
                {
                    state.scanned = false;
                    state.refresh(ui.ctx());
                    ui.ctx().request_repaint();
                }
            });
        });
        let Some(state) = self.trees.get_mut(self.index) else {
            return;
        };
        // 탭과 파일 목록 위에 스크롤바가 겹치지 않도록 각각 공간을 둡니다.
        ui.spacing_mut().scroll = e::style::ScrollStyle {
            bar_width: 5.,
            bar_inner_margin: 2.,
            bar_outer_margin: 1.,
            ..e::style::ScrollStyle::solid()
        };
        let mut repo = state.repo;
        ui.horizontal(|ui| {
            ui.add_space(9.);
            place_icon(ui, Icon::Branch);
            let (r, hover) = ui.allocate_exact_size(
                vec2((ui.available_width() - 87.).max(30.), 31.),
                e::Sense::hover(),
            );
            chrome::text(ui, r, &state.tree.branch, 11., MUTED);
            hover.on_hover_text(&state.tree.branch);
            ui.label(muted("Working tree"));
        });
        bar(ui, 36., |ui| {
            ui.add_space(7.);
            e::ScrollArea::horizontal()
                .id_salt(("repo-tabs", &state.tree.root))
                .max_height(34.)
                .max_width(ui.available_width() - 9.)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (i, path) in state.repos.iter().enumerate() {
                            let name = if i == 0 {
                                "메인 레포".to_owned()
                            } else {
                                file_name(path)
                            };
                            let active = state.repo == i;
                            let tab =
                                chrome::repo_tab(ui, &name, active.then_some(state.files.len()))
                                    .on_hover_text(path.display().to_string());
                            if tab.clicked() {
                                repo = i;
                            }
                            if active {
                                let last = ui.id().with(("repo-selection", &state.tree.root));
                                let signature = e::Id::new((
                                    i,
                                    path,
                                    state.files.len(),
                                    ui.clip_rect().width().round() as i32,
                                ));
                                if ui.data(|d| d.get_temp::<e::Id>(last)) != Some(signature) {
                                    tab.scroll_to_me_animation(
                                        None,
                                        e::style::ScrollAnimation::none(),
                                    );
                                    ui.data_mut(|d| d.insert_temp(last, signature));
                                }
                            }
                        }
                    });
                });
        });
        if repo != state.repo {
            state.switch_repo(repo);
            state.refresh(ui.ctx());
        }
        Frame::new()
            .inner_margin(e::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                Frame::new()
                    .corner_radius(5)
                    .stroke(chrome::rule(ui))
                    .inner_margin(e::Margin::symmetric(5, 1))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            place_icon(ui, Icon::Search);
                            ui.add(
                                e::TextEdit::singleline(&mut state.search)
                                    .frame(false)
                                    .hint_text("파일 검색...")
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    });
            });
        let mut open = None;
        if self.monitor.enabled && self.directory.is_some() {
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
        self.second_file = None;
        e::ScrollArea::vertical().show(ui, |ui| {
            if state.files.is_empty() {
                ui.add_space((ui.available_height() * 0.42).max(0.));
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(20., 30.), e::Sense::hover());
                    chrome::draw(ui, rect.center(), Icon::Check, MUTED);
                    ui.label(muted(if state.changes.is_some() {
                        "변경 사항 확인 중"
                    } else {
                        "검토할 변경이 없습니다."
                    }));
                });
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
                    let (rect, row) = ui.allocate_exact_size(
                        vec2(ui.available_width().max(30.), 27.),
                        e::Sense::click(),
                    );
                    if selected || row.hovered() {
                        ui.painter().rect_filled(rect, 4, chrome::selected(ui));
                    }
                    chrome::draw(ui, rect.left_center() + vec2(28., 0.), Icon::File, MUTED);
                    let mut name = rect;
                    name.min.x += 43.;
                    name.max.x -= 33.;
                    chrome::text(
                        ui,
                        name,
                        &file_name(Path::new(&file.path)),
                        11.5,
                        ui.visuals().text_color(),
                    );
                    let status = if file.status == "??" {
                        "U"
                    } else {
                        &file.status
                    };
                    ui.painter().text(
                        rect.right_center() - vec2(13., 0.),
                        e::Align2::RIGHT_CENTER,
                        status,
                        e::FontId::monospace(11.),
                        color,
                    );
                    let row = row.on_hover_text(&file.path);
                    if self.diff_button.is_none() {
                        self.diff_button = Some(row.rect.center());
                    } else if self.fixture_dir.is_some() {
                        self.second_file.get_or_insert(row.rect.center());
                    }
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
    fn welcome(&mut self, ui: &mut Ui) {
        ui.add_space((ui.available_height() / 2. - 82.).max(0.));
        let project = !self.trees.is_empty();
        ui.vertical_centered(|ui| {
            chrome::logo(ui);
            ui.add_space(7.);
            ui.heading("작업 터미널을 시작하세요");
            ui.label(muted(
                "작업 하나에 전용 Worktree와 터미널이 함께 연결됩니다.",
            ));
            ui.add_space(8.);
            if ui
                .button(if project {
                    "＋ 새 작업"
                } else {
                    "프로젝트 열기"
                })
                .clicked()
            {
                if project {
                    self.begin_creation();
                } else {
                    self.open_page(tools::Page::Project, ui.ctx());
                }
            }
        });
    }
    fn center(&mut self, ui: &mut Ui) {
        if self.trees.get(self.index).is_some_and(|s| {
            s.tree.project == s.tree.root
                && s.terminals.is_empty()
                && s.tab != Tab::Diff
                && !s.reopen
                && s.pending.is_none()
                && !s.task.blocked
                && s.task.thread.is_empty()
                && s.sessions.items.is_empty()
        }) {
            self.welcome(ui);
            return;
        }
        let Some(state) = self.trees.get_mut(self.index) else {
            self.welcome(ui);
            return;
        };
        ui.spacing_mut().item_spacing.y = 0.;
        if state.tabs(
            ui,
            self.saved.preferences.retention,
            &mut self.dirty,
            &mut self.codex_button,
            &mut self.error,
        ) {
            self.begin_creation();
            return;
        }
        match state.tab {
            Tab::Diff => state.diff_view(ui, &mut self.error),
            Tab::Terminal(kind) => {
                if kind == Kind::Codex && self.startup_panel(ui) {
                    return;
                }
                let state = &mut self.trees[self.index];
                if kind == Kind::Codex && state.sessions.render(ui, &state.tree.root) {
                    return;
                }
                if kind == Kind::Codex
                    && (state.reopen
                        || state.preparing.is_some()
                        || state.pending.is_some()
                        || state.resume_error.is_some())
                {
                    Frame::new()
                        .inner_margin(e::Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let connection_error =
                                    (!self.monitor.error.is_empty()).then_some(&self.monitor.error);
                                if let Some(err) = state.resume_error.as_ref().or(connection_error)
                                {
                                    ui.label(Text::new(err).size(11.).color(RED));
                                    if ui.button("다시 연결").clicked() {
                                        if state.resume_error.take().is_some() {
                                            state.reopen = true;
                                        }
                                        self.monitor.refresh();
                                        ui.ctx().request_repaint();
                                    }
                                    if state.resume_error.is_some() && ui.button("닫기").clicked()
                                    {
                                        state.resume_error = None;
                                    }
                                } else {
                                    let label = if state.reopen {
                                        "기존 Codex 세션에 다시 연결하는 중…"
                                    } else {
                                        "Codex 업데이트 확인 및 터미널 시작 중…"
                                    };
                                    ui.label(Text::new(label).size(11.).color(MUTED));
                                }
                                if state.preparing.is_none()
                                    && state
                                        .pending
                                        .as_ref()
                                        .is_some_and(|(text, _)| !text.is_empty())
                                    && ui.button("첫 요청 전송 취소").clicked()
                                    && let Some((text, _)) = state.pending.take()
                                {
                                    ui.ctx().copy_text(text);
                                    self.error = Some("요청을 클립보드에 복사했습니다.".into());
                                }
                            });
                        });
                    return;
                }
                let mut launch = None;
                let running = state.terminals.get(&kind).is_some_and(|t| !t.closed);
                if running {
                    state.terminal_search(kind, ui);
                    if self.monitor.enabled {
                        e::TopBottomPanel::bottom(ui.id().with("terminal-footer"))
                            .frame(Frame::new().fill(chrome::surface(ui)))
                            .show_inside(ui, |ui| {
                                chrome::compact(ui);
                                let path = if kind == Kind::Codex
                                    && self.dialog.is_none()
                                    && !self.tools.open()
                                    && state.bridge.is_some()
                                {
                                    self.directory.as_ref().and_then(|dir| {
                                        attachments::manifest(dir, &state.task.attachment_id).ok()
                                    })
                                } else if kind == Kind::Codex
                                    && self.dialog.is_none()
                                    && !self.tools.open()
                                {
                                    self.fixture_dir
                                        .as_ref()
                                        .map(|dir| dir.join("references.json"))
                                } else {
                                    None
                                };
                                if let Err(err) = state.terminal_footer(
                                    kind,
                                    ui,
                                    path.as_deref(),
                                    &mut self.dialog,
                                    &mut self.dirty,
                                ) {
                                    self.error = Some(err.to_string());
                                }
                            });
                    }
                } else if kind == Kind::Codex {
                    let saved = !state.task.thread.is_empty();
                    Frame::new()
                        .inner_margin(e::Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            chrome::compact(ui);
                            ui.horizontal_wrapped(|ui| {
                                let message = if state.terminals.contains_key(&kind) {
                                    "터미널이 종료되었습니다."
                                } else if saved {
                                    "저장된 Codex 대화가 있습니다."
                                } else {
                                    "Codex 터미널"
                                };
                                ui.label(
                                    Text::new(message)
                                        .color(ui.visuals().weak_text_color())
                                        .size(11.),
                                );
                                if saved
                                    && ui
                                        .button("다시 연결")
                                        .on_hover_text(&state.task.thread)
                                        .clicked()
                                {
                                    state.reopen = true;
                                    state.validated = false;
                                    state.verify = None;
                                    self.monitor.refresh();
                                    ui.ctx().request_repaint();
                                }
                                if ui.button("새 대화 시작").clicked() {
                                    launch = Some(false);
                                }
                                let current = self.monitor.report.root == state.tree.root;
                                if self.monitor.enabled {
                                    e::Popup::menu(&ui.button("대화 목록")).show(|ui| {
                                        ui.set_max_width(340.);
                                        let sessions = &self.monitor.report.sessions;
                                        if !current || !sessions.iter().any(|s| !s.child) {
                                            ui.label(muted(if self.monitor.busy() {
                                                "대화 확인 중…"
                                            } else {
                                                "저장된 메인 대화가 없습니다."
                                            }));
                                        } else {
                                            e::ScrollArea::vertical().max_height(240.).show(
                                                ui,
                                                |ui| {
                                                    for session in
                                                        sessions.iter().filter(|s| !s.child)
                                                    {
                                                        if ui
                                                            .add(
                                                                e::Button::new(&session.title)
                                                                    .truncate(),
                                                            )
                                                            .on_hover_text(&session.title)
                                                            .clicked()
                                                        {
                                                            state.task.thread = session.id.clone();
                                                            launch = Some(true);
                                                            ui.close();
                                                        }
                                                    }
                                                },
                                            );
                                        }
                                    });
                                    if icon(ui, Icon::Refresh, "세션 새로고침").clicked() {
                                        self.monitor.refresh();
                                        ui.ctx().request_repaint();
                                    }
                                }
                            });
                        });
                } else if ui.button("셸 시작").clicked() {
                    launch = Some(false)
                }
                if let Some(term) = state.terminals.get_mut(&kind) {
                    if term.closed && kind == Kind::Shell {
                        ui.label(muted("터미널이 종료되었습니다."));
                    }
                    ui.add_enabled_ui(self.dialog.is_none() && !self.tools.open(), |ui| {
                        if running && state.panel.search.is_none() {
                            self.keyboard = Some((self.index, kind));
                        }
                        if let Err(err) = term.draw(ui) {
                            self.error = Some(err.to_string())
                        }
                    });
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
        // egui 패널의 가로·세로 휠 이동만 줄입니다. 터미널은 원본 입력을 따로 누적합니다.
        ctx.input_mut(|input| input.smooth_scroll_delta *= 0.5);
        let light = self.saved.preferences.light;
        let theme = if light {
            e::Theme::Light
        } else {
            e::Theme::Dark
        };
        if ctx.theme() != theme {
            ctx.set_theme(theme);
        }
        let panel_color = if light {
            C::from_rgb(244, 244, 245)
        } else {
            PANEL
        };
        if self.monitor.enabled {
            self.awake.update(self.trees.iter().any(|t| {
                t.status(Kind::Codex).active()
                    || t.sessions
                        .items
                        .iter()
                        .any(|s| s.child && s.status.active())
            }));
        }
        self.poll_create(ctx);
        self.update(ctx);
        self.poll_tools(ctx);
        self.keyboard = None;
        e::TopBottomPanel::top("title-bar")
            .frame(Frame::new().fill(panel_color))
            .exact_height(43.)
            .show(ctx, |ui| self.title(ui));
        if self.error.is_some() && self.dialog.is_none() {
            e::TopBottomPanel::bottom("error")
                .frame(Frame::new().fill(panel_color).inner_margin(5))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if icon(ui, Icon::Close, "닫기").clicked() {
                            self.error = None;
                        }
                        if let Some(err) = &self.error {
                            ui.add(e::Label::new(Text::new(err).color(RED)).truncate())
                                .on_hover_text(err);
                        }
                    });
                });
        }
        let frame = Frame::new().fill(panel_color);
        let left = e::SidePanel::left("worktrees")
            .default_width(self.saved.preferences.left)
            .width_range(190. ..=(ctx.content_rect().width() * 0.35).min(380.))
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
                .width_range(240. ..=(ctx.content_rect().width() - w - 360.).clamp(240., 470.))
                .frame(Frame::new().fill(if light {
                    C::WHITE
                } else {
                    C::from_rgb(22, 22, 23)
                }))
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
                    .inner_margin(0),
            )
            .show(ctx, |ui| {
                ui.push_id(self.index, |ui| self.center(ui));
            });
        let was_dialog = self.tools.open() || self.dialog.is_some();
        self.show_tools(ctx);
        self.show_dialog(ctx);
        if was_dialog && !self.tools.open() && self.dialog.is_none() {
            ctx.memory_mut(|m| m.stop_text_input());
            ctx.request_repaint();
        }
        if self.dirty {
            self.persist();
        }
    }
}

#[cfg(test)]
#[test]
fn panel_scroll_is_half_speed_and_terminal_input_is_unscaled() {
    let ctx = e::Context::default();
    let mut ws = Workspace::new(None);
    let delta = vec2(-2., 4.);
    let input = e::RawInput {
        events: vec![e::Event::MouseWheel {
            unit: e::MouseWheelUnit::Point,
            delta,
            modifiers: e::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let mut checked = false;
    let _ = ctx.run(input, |ctx| {
        ws.draw(ctx);
        if !checked {
            ctx.input(|i| {
                assert_eq!(i.raw_scroll_delta, delta);
                assert_eq!(i.smooth_scroll_delta, delta * 0.5);
            });
            checked = true;
        }
    });
    assert!(checked);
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
