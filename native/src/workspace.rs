mod changes;
mod chrome;
mod deletion;
mod diff;
mod editor;
mod input;
mod quota;
mod repos;
mod sidebar;
use chrome::{Icon, bar, icon, place_icon};
mod fonts;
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
    storage::{PendingRequest, State, Task},
};
use anyhow::{Context, Result};
use egui::{self as e, Color32 as C, Frame, RichText as Text, Ui, vec2};
use std::{collections::HashMap, path::Path};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
use tasks::{Dialog, Launch};

const BASE: C = C::from_rgb(24, 24, 27);
const PANEL: C = C::from_rgb(20, 20, 22);
const SOFT: C = C::from_rgb(43, 43, 48);
const MUTED: C = C::from_rgb(145, 145, 155);
const LINE: C = C::from_rgb(37, 37, 40);
const RED: C = C::from_rgb(251, 139, 145);

pub fn style(ctx: &e::Context) {
    ctx.set_fonts(fonts::definitions());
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
            s.visuals.widgets.hovered.expansion = 0.;
            s.visuals.widgets.active.expansion = 0.;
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
        let mut files = git::changes(repo)?;
        // Git reports untracked files separately. Group them off the UI thread.
        files.sort_unstable_by(|a, b| a.path.split('/').cmp(b.path.split('/')));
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

enum Restore {
    Pending,
    Checking(jobs::Job<Option<(String, Status)>>),
    OnSelect,
}

struct TreeState {
    tree: Worktree,
    sessions: sessions::Sessions,
    bridge: Option<bridge::Bridge>,
    live: Option<Status>,
    startup: Option<jobs::Startup>,
    preparing: Option<jobs::Job<()>>,
    cli_ready: bool,
    panel: tools::Panel,
    restore: Option<Restore>,
    resume_error: Option<String>,
    task: Task,
    repos: Vec<PathBuf>,
    repo: usize,
    scan: Option<jobs::Job<repos::Scan>>,
    rescan: bool,
    scanned: bool,
    counts_dirty: bool,
    changes: Option<mpsc::Receiver<Result<Changes>>>,

    terminals: HashMap<Kind, Terminal>,
    tab: Tab,
    diff: Option<(String, String)>,
    files: Vec<Change>,
    view: changes::View,
}
impl TreeState {
    fn initializing(&self) -> bool {
        self.startup
            .as_ref()
            .is_some_and(|job| job.status.is_none())
    }
    fn status(&self, kind: Kind) -> Status {
        if self.initializing() {
            return Status::Startup;
        }
        if kind != Kind::Codex {
            return Status::Disconnected;
        }
        let Some(term) = self.terminals.get(&kind).filter(|t| !t.closed) else {
            return Status::Disconnected;
        };
        if let Some(status @ (Status::Disconnected | Status::Connecting)) = self.live {
            return status;
        }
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
    fn invalidate_repos(&mut self) {
        // 초기화 전에 시작한 탐색과 Git 조회 결과는 새 목록에 적용하지 않습니다.
        self.scan = None;
        self.rescan = true;
        self.scanned = false;
        self.counts_dirty = false;
        self.changes = None;
        self.view.clear_counts();
    }
    fn refresh(&mut self, ctx: &e::Context) {
        // 탐색 중에는 삭제됐을 수 있는 서브레포에서 Git을 실행하지 않습니다.
        if self.initializing() || self.changes.is_some() || (self.repo != 0 && self.scan.is_some())
        {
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
        self.view.branch = snapshot.branch.clone();
        self.view
            .counts
            .insert(self.repo_path().to_owned(), snapshot.files.len());
        if self.repo == 0
            && let Some(branch) = snapshot.branch
        {
            self.tree.branch = branch;
        }
        self.files = snapshot.files;
        self.view.rebuild(&self.files);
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
        let previous = self.repo_path().to_owned();
        self.view.switch(previous, &self.repos[repo]);
        self.panel.diffs.clear();
        self.repo = repo;
        self.changes = None;
        self.files.clear();
        self.clear_diff();
    }
    fn set_repos(&mut self, repos: Vec<PathBuf>) {
        let selected = self.repo_path().to_path_buf();
        if !repos.contains(&selected) && self.repo != 0 {
            self.switch_repo(0);
        }
        self.repos.truncate(1);
        self.repos.extend(repos);
        if let Some(index) = self.repos.iter().position(|p| *p == selected) {
            self.repo = index;
        }
        self.view.retain(&self.repos);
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
    #[cfg(hangul_preview)]
    sample: Option<String>,
    pub(crate) ime: crate::ime::Handoff,
    keyboard: Option<(usize, Kind)>,
    terminal_area: e::Rect,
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
    deletions: HashMap<PathBuf, jobs::Job<deletion::Outcome>>,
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
            ime: Default::default(),
            #[cfg(hangul_preview)]
            sample: None,
            keyboard: None,
            terminal_area: e::Rect::NOTHING,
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
            deletions: HashMap::new(),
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
        anyhow::ensure!(
            !self.deletions.keys().any(|p| root.starts_with(p)),
            "삭제 중인 작업입니다."
        );
        let trees = git::worktrees(&root)?;
        let current = trees
            .iter()
            .enumerate()
            .filter(|(_, t)| root.starts_with(&t.root))
            .max_by_key(|(_, t)| t.root.components().count())
            .map_or(0, |(i, _)| i);
        let target = trees[current].root.clone();
        for tree in trees {
            if self.deletions.contains_key(&tree.root) {
                continue;
            }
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
            // 이전 버전은 초기화 중인 새 작업의 첫 요청을 초안에만 저장했습니다.
            if tree.root != tree.project
                && task.blocked
                && !task.startup.is_empty()
                && !task.manual
                && !task.reopen
                && task.thread.is_empty()
                && task.pending_request.is_none()
                && !task.draft.is_empty()
            {
                task.pending_request = Some(PendingRequest {
                    text: task.draft.clone(),
                    images: vec![],
                });
            }
            self.trees.push(TreeState {
                repos: vec![tree.root.clone()],
                repo: 0,
                scan: None,
                rescan: false,
                scanned: false,
                counts_dirty: false,
                changes: None,
                tree,
                sessions: Default::default(),
                bridge: None,
                live: None,
                startup: None,
                preparing: None,
                cli_ready: false,
                panel: Default::default(),
                restore: task.reopen.then_some(Restore::Pending),
                resume_error: None,
                terminals: HashMap::new(),
                tab: Tab::Terminal(if task.shell { Kind::Shell } else { Kind::Codex }),
                task,
                diff: None,
                files: vec![],
                view: Default::default(),
            });
        }
        self.trees
            .iter()
            .position(|s| s.tree.root == target)
            .context("Worktree를 찾지 못했습니다.")
    }
    fn select(&mut self, index: usize) -> Result<()> {
        if self.index != index && self.trees[index].repos.len() > 1 {
            self.trees[index].counts_dirty = true;
        }
        self.index = index;
        self.folded.remove(&self.trees[index].tree.project);
        self.dirty = true;
        self.error = None;
        self.last_refresh = Instant::now() - Duration::from_secs(10);
        if !self.monitor.enabled {
            let state = &mut self.trees[index];
            state.set_changes(Changes::read(state.repo_path(), None)?)?;
        }
        Ok(())
    }
    fn select_task(&mut self, index: usize, ctx: &e::Context) -> Result<()> {
        self.select(index)?;
        let s = &mut self.trees[index];
        // 종료된 터미널은 마지막 출력을 보여 주기 위해 남아 있습니다.
        // 저장된 대화가 있을 때만 다시 연결하고 새 요청은 만들지 않습니다.
        let retry_codex = !s.task.shell
            && !s.task.thread.is_empty()
            && s.terminals.get(&Kind::Codex).is_some_and(|t| t.closed);
        if s.tree.root != s.tree.project
            && (s.terminals.is_empty() || retry_codex)
            && !s.task.blocked
            && s.task.pending_request.is_none()
            && s.restore.is_none()
            && s.preparing.is_none()
            && self.directory.is_some()
        {
            if s.task.shell {
                self.launch(Kind::Shell, Launch::New, ctx)?;
            } else if !s.task.thread.is_empty() {
                s.resume_error = None;
                s.restore = Some(Restore::Pending);
                if !self.monitor.error.is_empty() {
                    self.monitor.reconnect();
                }
            } else {
                s.task.pending_request = Some(PendingRequest::default());
            }
        }
        ctx.request_repaint();
        Ok(())
    }
    fn update(&mut self, ctx: &e::Context) {
        let Some(state) = self.trees.get_mut(self.index) else {
            if !cfg!(hangul_preview) {
                self.monitor.tick(ctx, Path::new(""), false);
            }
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
                && !matches!(
                    live,
                    Status::Connecting | Status::Connected | Status::Disconnected
                )
                && let Some(session) = s.sessions.items.iter_mut().find(|v| v.id == s.task.thread)
            {
                session.status = live;
            }
        }
        if self.trees[self.index].initializing() {
            return;
        }
        self.start_repo_scan(ctx);
        let state = &mut self.trees[self.index];
        if state.counts_dirty && state.scanned {
            state.counts_dirty = false;
            state.changes = None;
            state.refresh(ctx);
            state.view.scan_counts(ctx, &state.repos, state.repo);
        }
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
        state.view.poll_counts();
        if let Some(result) = state.scan.as_ref().and_then(jobs::Job::poll) {
            state.scan = None;
            state.scanned = true;
            state.counts_dirty = false;
            state.rescan = false;
            match result {
                Ok(scan) => self.finish_repo_scan(scan, ctx),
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
    pub fn fixture_purpose(&self) -> Option<&str> {
        match &self.dialog {
            Some(Dialog::Create { purpose, .. }) => Some(purpose),
            _ => None,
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
        tree.restore = start.then_some(Restore::Pending);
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
            self.saved.subrepos.insert(
                tree.tree.project.clone(),
                tree.repos
                    .iter()
                    .skip(1)
                    .map(|p| p.strip_prefix(&tree.tree.root).unwrap().to_owned())
                    .collect(),
            );
            for (repo, count) in tree.repos.iter().skip(1).zip([3, 12, 0, 1]) {
                tree.view.counts.insert(repo.clone(), count);
            }
        } else {
            self.saved.subrepos.remove(&tree.tree.project);
            tree.task.thread.clear();
            tree.set_repos(vec![]);
        }
    }
    pub fn fixture_first_subrepo(&self) -> Option<String> {
        let tree = &self.trees[self.index];
        tree.repos.get(1).map(|path| file_name(path))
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
                        Ok(bridge::Event::Connecting) => tree.live = Some(Status::Connecting),
                        Ok(bridge::Event::Connected) => {
                            tree.live = Some(Status::Connected);
                            if let Some(term) = tree.terminals.get_mut(&Kind::Codex) {
                                term.waiting = false;
                            }
                        }
                        Ok(bridge::Event::Disconnected) => {
                            tree.live = Some(Status::Disconnected);
                            if let Some(term) = tree.terminals.get_mut(&Kind::Codex) {
                                term.waiting = false;
                            }
                            self.monitor.reconnect();
                        }
                        Ok(bridge::Event::AnswerDelta(id, item, delta)) => {
                            if id == tree.task.thread
                                && let Some(term) = tree.terminals.get_mut(&Kind::Codex)
                            {
                                term.answers.delta(item, &delta);
                            }
                        }
                        Ok(bridge::Event::Answer(id, text)) => {
                            if id == tree.task.thread
                                && let Some(term) = tree.terminals.get_mut(&Kind::Codex)
                            {
                                term.answers.push(&text);
                            }
                        }
                        Ok(bridge::Event::Bound(id, status, answers)) => {
                            if let Some(term) = tree.terminals.get_mut(&Kind::Codex) {
                                term.answers = answers;
                            }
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
                                if tree.live.is_some_and(Status::active)
                                    && status.finished()
                                    && tree.repos.len() > 1
                                {
                                    tree.counts_dirty = true;
                                }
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
                        Err(e) => {
                            tree.live = Some(Status::Disconnected);
                            self.error = Some(e.to_string());
                        }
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
    #[cfg(hangul_preview)]
    pub fn builtin_hangul(&self) -> bool {
        self.saved.preferences.builtin_hangul
    }

    fn welcome(&mut self, ui: &mut Ui) {
        #[cfg(hangul_preview)]
        if self.trees.is_empty() {
            ui.add_space((ui.available_height() / 2. - 125.).max(0.));
            ui.vertical_centered(|ui| {
                ui.set_max_width(ui.available_width().min(520.));
                ui.heading("한글 입력 테스트");
                use crate::hangul::{Source, source};
                let status = match (self.builtin_hangul(), source()) {
                    (true, Source::Korean) => "한글 · 내장 두벌식",
                    (true, Source::Latin) => "영문 · 한글로 전환하면 내장 두벌식이 켜집니다",
                    _ => "시스템 입력기 사용 중",
                };
                ui.label(Text::new(status).color(MINT));
                ui.label(muted(
                    "평소처럼 한영을 전환하고 한글 뒤에 숫자와 기호를 이어서 입력해 보세요.",
                ));
                ui.add_space(12.);
                let first = self.sample.is_none();
                let field = editor::show(
                    ui,
                    editor::id("sample"),
                    self.sample.get_or_insert_default(),
                    5,
                    "한글123   테스트0!   값이42",
                );
                if first {
                    field.response.request_focus();
                }
                ui.add_space(8.);
                ui.label(muted("이 칸에 쓴 내용은 저장하거나 전송하지 않습니다."));
                if ui.button("프로젝트 열기").clicked() {
                    self.open_page(tools::Page::Project, ui.ctx());
                }
            });
            return;
        }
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
                && s.restore.is_none()
                && s.task.pending_request.is_none()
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
                    && (state.restore.is_some()
                        || state.preparing.is_some()
                        || state.task.pending_request.is_some())
                {
                    Frame::new()
                        .inner_margin(e::Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if !self.monitor.error.is_empty() {
                                    ui.label(Text::new(&self.monitor.error).size(11.).color(RED));
                                    if ui.button("다시 연결").clicked() {
                                        self.monitor.reconnect();
                                        ui.ctx().request_repaint();
                                    }
                                } else {
                                    let label = if state.restore.is_some() {
                                        "기존 Codex 세션에 다시 연결하는 중…"
                                    } else {
                                        "Codex 업데이트 확인 및 터미널 시작 중…"
                                    };
                                    ui.label(Text::new(label).size(11.).color(MUTED));
                                }
                                if state.preparing.is_none()
                                    && state
                                        .task
                                        .pending_request
                                        .as_ref()
                                        .is_some_and(|request| !request.text.is_empty())
                                    && ui.button("첫 요청 전송 취소").clicked()
                                    && let Some(request) = state.task.pending_request.take()
                                {
                                    ui.ctx().copy_text(request.text);
                                    self.error = Some("요청을 클립보드에 복사했습니다.".into());
                                    self.dirty = true;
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
                            if let Some(err) = &state.resume_error {
                                ui.label(Text::new(err).size(11.).color(RED));
                                ui.label(muted(
                                    "대화 목록에서 이 작업의 기존 대화를 선택할 수 있습니다.",
                                ));
                            }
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
                                    state.resume_error = None;
                                    state.restore = Some(Restore::Pending);
                                    self.monitor.refresh();
                                    ui.ctx().request_repaint();
                                }
                                if ui.button("새 대화 시작").clicked() {
                                    launch = Some(Launch::New);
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
                                                            launch = Some(Launch::Resume(
                                                                session.id.clone(),
                                                            ));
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
                    launch = Some(Launch::New)
                }
                if let Some(term) = state.terminals.get_mut(&kind) {
                    if term.closed && kind == Kind::Shell {
                        ui.label(muted("터미널이 종료되었습니다."));
                    }
                    ui.add_enabled_ui(self.dialog.is_none() && !self.tools.open(), |ui| {
                        if running {
                            self.keyboard = Some((self.index, kind));
                            self.terminal_area =
                                ui.available_rect_before_wrap().intersect(ui.clip_rect());
                        }
                        if let Err(err) = term.draw(ui, kind) {
                            self.error = Some(err.to_string())
                        }
                    });
                }
                if let Some(action) = launch {
                    self.error = self
                        .launch(kind, action, ui.ctx())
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
        self.poll_deletions();
        self.poll_create(ctx);
        self.update(ctx);
        self.poll_tools(ctx);
        let previous_keyboard = self.keyboard.take();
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
                    ui.push_id(
                        self.trees.get(self.index).map(|s| e::Id::new(&s.tree.root)),
                        |ui| self.changes(ui),
                    );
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
                ui.push_id(
                    self.trees.get(self.index).map(|s| e::Id::new(&s.tree.root)),
                    |ui| self.center(ui),
                );
            });
        let was_dialog = self.tools.open() || self.dialog.is_some();
        self.show_tools(ctx);
        self.show_dialog(ctx);
        if was_dialog && !self.tools.open() && self.dialog.is_none() {
            ctx.memory_mut(|m| m.stop_text_input());
            ctx.request_repaint();
        }
        if previous_keyboard != self.keyboard
            || ctx.wants_keyboard_input()
            || self.dialog.is_some()
            || self.tools.open()
            || e::Popup::is_any_open(ctx)
        {
            self.blur_terminal(previous_keyboard);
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
    fn sidebar_tracks_the_main_terminal_across_temporary_threads_and_reconnects() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(dir.path())
                .status()?
                .success()
        );
        let mut ws = Workspace::new(Some(dir.path()));
        let ctx = e::Context::default();
        let mut shell = portable_pty::CommandBuilder::new("/bin/sh");
        shell.args(["-c", "read input"]);
        ws.start(Kind::Codex, shell, &ctx)?;
        let mut cmd = portable_pty::CommandBuilder::new("codex");
        let mut bridge = bridge::Bridge::start(
            &mut cmd,
            dir.path().canonicalize()?,
            serde_json::json!({}),
            ctx.clone(),
        )?;
        let (tx, events) = mpsc::channel();
        bridge.events = events;
        ws.trees[0].bridge = Some(bridge);
        let main = "00000000-aaaa-bbbb-cccc-123456789abc";
        let temporary = "00000000-aaaa-bbbb-cccc-123456789abd";
        let check = |ws: &mut Workspace, event, expected| -> Result<()> {
            tx.send(Ok(event)).unwrap();
            ws.receive(&ctx);
            assert_eq!(ws.trees[0].status(Kind::Codex), expected);
            Ok(())
        };
        use bridge::Event;
        check(&mut ws, Event::Connecting, Status::Connecting)?;
        check(&mut ws, Event::Connected, Status::Connected)?;
        check(
            &mut ws,
            Event::Bound(main.into(), Status::Running, Default::default()),
            Status::Running,
        )?;
        check(
            &mut ws,
            Event::Changed(temporary.into(), Status::Disconnected),
            Status::Running,
        )?;
        check(
            &mut ws,
            Event::Answer(temporary.into(), "다른 대화".into()),
            Status::Running,
        )?;
        check(
            &mut ws,
            Event::AnswerDelta(main.into(), "msg".into(), "진행 중".into()),
            Status::Running,
        )?;
        check(
            &mut ws,
            Event::Answer(main.into(), "답변 내용".into()),
            Status::Running,
        )?;
        let mut expected = crate::terminal::Answers::default();
        expected.push("답변 내용");
        assert_eq!(ws.codex()?.answers, expected);
        ws.codex()?.waiting = true;
        check(&mut ws, Event::Disconnected, Status::Disconnected)?;
        check(&mut ws, Event::Connecting, Status::Connecting)?;
        check(&mut ws, Event::Connected, Status::Connected)?;
        check(
            &mut ws,
            Event::Bound(main.into(), Status::Waiting, Default::default()),
            Status::Waiting,
        )?;
        let sub = dir.path().canonicalize()?.join("nested");
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .arg(&sub)
                .status()?
                .success()
        );
        let tree = &mut ws.trees[0];
        tree.set_repos(vec![sub.clone()]);
        tree.scanned = true;
        tree.view.counts.insert(sub.clone(), 0);
        fs::write(sub.join("changed.txt"), "change")?;
        check(
            &mut ws,
            Event::Changed(main.into(), Status::Completed),
            Status::Completed,
        )?;
        assert_eq!(ws.trees[0].task.thread, main);
        assert!(ws.trees[0].counts_dirty);
        let start = Instant::now();
        while ws.trees[0].view.counts.get(&sub) != Some(&1) {
            ws.update(&ctx);
            assert!(ws.trees[0].scan.is_none());
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(5),
                "서브레포 변경 건수 갱신 실패"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        check(
            &mut ws,
            Event::Changed(main.into(), Status::Idle),
            Status::Idle,
        )?;
        assert!(!ws.trees[0].counts_dirty);
        Ok(())
    }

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
            let ctx = e::Context::default();
            style(&ctx);
            for (index, kind) in [(0, Kind::Codex), (1, Kind::Shell)] {
                ws.select(index)?;
                let mut cmd = portable_pty::CommandBuilder::new("/bin/sh");
                cmd.args(["-c", "read input; echo received=$input"]);
                ws.start(kind, cmd, &ctx)?;
            }
            let frame = |ws: &mut Workspace, events| {
                let mut input = e::RawInput {
                    screen_rect: Some(e::Rect::from_min_size(e::Pos2::ZERO, vec2(1150., 700.))),
                    events,
                    ..Default::default()
                };
                assert!(ws.route_input(&ctx, &mut input).is_empty());
                let _ = ctx.run(input, |ctx| ws.draw(ctx));
            };
            use e::{Event, ImeEvent};
            let preedit = |s: &str| Event::Ime(ImeEvent::Preedit(s.into()));
            let commit = |s: &str| Event::Ime(ImeEvent::Commit(s.into()));
            frame(&mut ws, vec![]);
            frame(&mut ws, vec![commit("셸-"), preedit("한")]);
            ws.select(0)?;
            frame(&mut ws, vec![]);
            assert!(ws.tab() == Tab::Terminal(Kind::Codex));
            // 이전 입력기의 확정은 두 번째 터미널로 새지 않아야 합니다.
            frame(
                &mut ws,
                vec![
                    Event::Ime(ImeEvent::Disabled),
                    commit("한"),
                    commit("코덱스-"),
                    preedit("글"),
                ],
            );
            frame(&mut ws, vec![Event::Ime(ImeEvent::Disabled)]);
            ws.select(1)?;
            frame(&mut ws, vec![]);
            assert!(ws.tab() == Tab::Terminal(Kind::Shell));
            frame(
                &mut ws,
                vec![
                    commit("글"),
                    preedit("한"),
                    commit("한"),
                    Event::Text("-after\r".into()),
                ],
            );
            ws.select(0)?;
            frame(&mut ws, vec![]);
            frame(&mut ws, vec![Event::Text("-after\r".into())]);
            for (index, kind, expected) in [
                (1, Kind::Shell, "received=셸-한한-after"),
                (0, Kind::Codex, "received=코덱스-글-after"),
            ] {
                let term = ws.trees[index].terminals.get_mut(&kind).unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                while !term.text().contains(expected) {
                    term.receive()?;
                    assert!(
                        Instant::now() < deadline
                            && (!term.closed || term.text().contains(expected)),
                        "{:?}",
                        term.text()
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        fs::remove_dir_all(parent)?;
        Ok(())
    }
}

#[cfg(all(test, hangul_preview))]
#[test]
fn preview_pad_accepts_typing_and_stays_out_of_saved_state() -> Result<()> {
    use e::Key::*;
    let ctx = e::Context::default();
    let mut ws = Workspace::new(None);
    let mut frame = |events| {
        let mut input = e::RawInput {
            screen_rect: Some(e::Rect::from_min_size(e::Pos2::ZERO, vec2(1200., 800.))),
            events,
            ..Default::default()
        };
        assert!(ws.route_input(&ctx, &mut input).is_empty());
        ctx.run(input, |ctx| ws.draw(ctx))
    };
    frame(vec![]);
    assert!(frame(vec![]).platform_output.ime.is_some());
    let mut events = vec![];
    crate::hangul::sample(&mut events, &[G, K, S, R, M, F, Num1, Num2, Num3, Num3])?;
    frame(events);
    assert_eq!(ws.sample.as_deref(), Some("한글1233"));
    assert!(!serde_json::to_string(&ws.saved)?.contains("한글"));
    Ok(())
}
