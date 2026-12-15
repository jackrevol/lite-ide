use super::*;
use crate::storage::{self, State, Task};
use crate::terminal::launch_codex;
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub(super) enum Dialog {
    Create {
        branch: String,
        base: String,
        task: Task,
        prompt: String,
        images: Vec<PathBuf>,
    },
    Edit(Task),
    Stop(Kind),
    Remove {
        discard: bool,
        changes: usize,
    },
}
fn options(ui: &mut Ui, task: &mut Task, report: &crate::codex::Report) {
    let models = &report.models;
    let levels = |model: &str| {
        let mut choices = vec![""];
        if let Some(efforts) = report.efforts.get(model).filter(|list| !list.is_empty()) {
            choices.extend(efforts.iter().map(String::as_str));
        } else {
            choices.extend(["low", "medium", "high", "xhigh"]);
        }
        choices
    };
    let before = task.model.clone();
    let secondary = task.agent.model.clone();
    ui.label("작업 이름");
    ui.text_edit_singleline(&mut task.name);
    ui.horizontal(|ui| {
        e::ComboBox::from_label("모델")
            .selected_text(if task.model.is_empty() {
                "Codex 기본값"
            } else {
                &task.model
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut task.model, String::new(), "Codex 기본값");
                for name in models {
                    ui.selectable_value(&mut task.model, name.clone(), name);
                }
            });
        if before != task.model && !levels(&task.model).contains(&task.effort.as_str()) {
            task.effort.clear();
        }
        e::ComboBox::from_label("추론")
            .selected_text(if task.effort.is_empty() {
                "기본값"
            } else {
                &task.effort
            })
            .show_ui(ui, |ui| {
                for level in levels(&task.model) {
                    ui.selectable_value(
                        &mut task.effort,
                        level.into(),
                        if level.is_empty() { "기본값" } else { level },
                    );
                }
            });
    });
    ui.collapsing("에이전트와 작업 초기화", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut task.agent.style, "single".into(), "단일 에이전트");
            ui.selectable_value(
                &mut task.agent.style,
                "delegated".into(),
                "서브에이전트에 위임",
            );
        });
        if task.agent.style == "delegated" {
            e::ComboBox::from_label("서브에이전트 모델")
                .selected_text(if task.agent.model.is_empty() {
                    "메인과 동일"
                } else {
                    &task.agent.model
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut task.agent.model, String::new(), "메인과 동일");
                    for name in models {
                        ui.selectable_value(&mut task.agent.model, name.clone(), name);
                    }
                });
            if secondary != task.agent.model {
                task.agent.effort.clear();
            }
            e::ComboBox::from_label("추론 수준")
                .selected_text(&task.agent.effort)
                .show_ui(ui, |ui| {
                    for level in levels(if task.agent.model.is_empty() {
                        &task.model
                    } else {
                        &task.agent.model
                    }) {
                        ui.selectable_value(
                            &mut task.agent.effort,
                            level.into(),
                            if level.is_empty() { "기본값" } else { level },
                        );
                    }
                });
            let mut limit = task.agent.max_concurrent.unwrap_or_default();
            if ui
                .add(
                    e::DragValue::new(&mut limit)
                        .prefix("동시 실행 한도 ")
                        .range(0..=999),
                )
                .changed()
            {
                task.agent.max_concurrent = (limit > 0).then_some(limit);
            }
            ui.label(muted("0은 Codex 기본 한도를 따릅니다."));
        }
        ui.label("기본 기준 브랜치");
        ui.text_edit_singleline(&mut task.base);
        ui.label("Startup 스크립트 상대 경로");
        ui.text_edit_singleline(&mut task.startup);
        ui.checkbox(&mut task.manual, "자동 초기화 끄기");
        if ui.button("기본 설정으로 초기화").clicked() {
            task.model.clear();
            task.effort.clear();
            task.agent = Default::default();
            task.base.clear();
            task.startup.clear();
            task.manual = false;
        }
    });
}

impl Workspace {
    pub fn restore(path: Option<&Path>) -> Self {
        Self::restore_from(path, storage::directory())
    }
    fn restore_from(path: Option<&Path>, directory: Result<PathBuf>) -> Self {
        let mut ws = Self::new(None);
        ws.monitor.enabled = true;
        match directory.and_then(|dir| Ok((State::load(&dir)?, dir))) {
            Ok((state, dir)) => {
                let failure = dir.join("native-updates/last-install-error.txt");
                if let Ok(msg) = std::fs::read_to_string(&failure) {
                    ws.tools.message = msg;
                    let _ = std::fs::rename(&failure, failure.with_extension("log"));
                }
                ws.directory = Some(dir);
                ws.saved = state;
                let mut missing = 0;
                for project in ws.saved.projects.clone() {
                    if ws.register(&project).is_err() {
                        missing += 1;
                    }
                }
                if let Some(i) = ws
                    .trees
                    .iter()
                    .position(|s| s.tree.root == ws.saved.selected)
                {
                    ws.index = i
                }
                if path.is_none()
                    && !ws.trees.is_empty()
                    && let Err(err) = ws.select(ws.index)
                {
                    ws.error = Some(err.to_string())
                }
                if missing > 0 {
                    ws.error = Some(format!(
                        "열 수 없는 프로젝트 {missing}개는 기록에 유지했습니다."
                    ))
                }
            }
            Err(err) => ws.error = Some(err.to_string()),
        }
        let fallback = std::env::current_dir()
            .ok()
            .filter(|p| ws.saved.projects.is_empty() && p.join(".git").exists());
        if let Some(path) = path.or(fallback.as_deref()) {
            let warning = ws.error.take();
            if let Err(err) = ws.open(path) {
                ws.error = Some(err.to_string())
            } else {
                ws.error = warning;
            }
        }
        ws
    }
    pub(crate) fn persist(&mut self) {
        self.dirty = false;
        let Some(dir) = self.directory.as_ref() else {
            return;
        };
        if let Some(tree) = self.trees.get(self.index) {
            self.saved.selected = tree.tree.root.clone()
        }
        for state in &self.trees {
            if !self.saved.projects.contains(&state.tree.project) {
                self.saved.projects.push(state.tree.project.clone());
            }
            let mut task = state.task.clone();
            task.reopen =
                state.reopen || state.terminals.get(&Kind::Codex).is_some_and(|t| !t.closed);
            if let Tab::Terminal(kind) = state.tab {
                task.shell = kind == Kind::Shell
            }
            self.saved.tasks.insert(state.tree.root.clone(), task);
        }
        if let Err(err) = self.saved.save(dir) {
            self.error = Some(format!("작업 저장 실패 · {err}"))
        }
    }
    pub(super) fn begin_creation(&mut self) {
        if self.creating.is_some() {
            return;
        }
        let state = &self.trees[self.index];
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let task = Task {
            base: state.task.base.clone(),
            agent: state.task.agent.clone(),
            manual: state.task.manual,
            startup: state.task.startup.clone(),
            attachment_id: format!("task-{stamp}"),
            model: state.task.model.clone(),
            effort: state.task.effort.clone(),
            ..Task::default()
        };
        self.tools.branches = git::branches(&state.tree.project).unwrap_or_default();
        self.dialog = Some(Dialog::Create {
            branch: format!("task/{stamp}"),
            base: if task.base.is_empty() {
                "HEAD".into()
            } else {
                task.base.clone()
            },
            task,
            prompt: String::new(),
            images: vec![],
        });
        self.monitor.refresh();
    }
    pub(super) fn launch(
        &mut self,
        kind: Kind,
        resume: bool,
        prompt: &str,
        images: &[PathBuf],
        ctx: &e::Context,
    ) -> Result<()> {
        let s = &mut self.trees[self.index];
        if kind == Kind::Codex
            && !resume
            && self.saved.preferences.auto_cli
            && self.monitor.enabled
            && !s.cli_ready
        {
            anyhow::ensure!(s.preparing.is_none(), "이미 시작 중입니다.");
            s.pending = Some((prompt.to_owned(), images.to_vec()));
            s.preparing = Some(jobs::Job::run(ctx, crate::update::cli));
            return Ok(());
        }
        s.cli_ready = false;
        anyhow::ensure!(
            !s.terminals.get(&kind).is_some_and(|t| !t.closed),
            "현재 터미널을 먼저 종료해 주세요."
        );
        let mut bridge = None;
        let cmd = if kind == Kind::Codex {
            let connected = self.monitor.enabled
                && self.monitor.error.is_empty()
                && !self.monitor.report.root.as_os_str().is_empty();
            if resume {
                anyhow::ensure!(
                    s.validated || self.monitor.report.can_resume(&s.tree.root, &s.task.thread),
                    "이 작업 폴더에서 대화를 확인할 수 없습니다. 세션을 새로고침해 주세요."
                );
            }
            anyhow::ensure!(
                !s.task.blocked,
                "먼저 작업 초기화를 마치거나 건너뛰어 주세요."
            );
            let mut cmd = launch_codex(&s.tree.root, &s.task, resume, false, prompt, images)?;
            if let Some(dir) = &self.directory {
                anyhow::ensure!(connected, "Codex 서버에 연결한 뒤 다시 시도해 주세요.");
                let path = attachments::manifest(dir, &s.task.attachment_id)?;
                attachments::migrate(&path)?;
                bridge = Some(bridge::Bridge::start(
                    &mut cmd,
                    s.tree.root.clone(),
                    bridge::config(&path, &self.saved.preferences.browser)?,
                    ctx.clone(),
                )?);
            }
            cmd
        } else {
            kind.command()
        };
        self.start(kind, cmd, ctx)?;
        if kind == Kind::Codex {
            self.trees[self.index].validated = false;
            self.trees[self.index].bridge = bridge;
            self.trees[self.index].reopen = false;
        }
        if kind == Kind::Codex && !resume {
            if !prompt.is_empty() {
                self.trees[self.index].task.draft.clear();
            }
            self.trees[self.index].task.thread.clear();
            self.monitor.refresh();
        }
        self.dirty = true;
        Ok(())
    }
    fn apply(&mut self, action: Dialog, ctx: &e::Context) -> Result<()> {
        let state = &mut self.trees[self.index];
        match action {
            Dialog::Stop(kind) => {
                state.terminals.remove(&kind);
                if kind == Kind::Codex {
                    state.bridge = None;
                    state.reopen = false;
                }
            }
            Dialog::Edit(mut task) => {
                if !task.startup.is_empty() {
                    jobs::validate(&task.startup)?
                }
                task.thread = state.task.thread.clone();
                task.blocked = state.task.blocked;
                state.task = task;
            }
            Dialog::Remove { discard, .. } => {
                anyhow::ensure!(
                    !state.terminals.values().any(|term| !term.closed),
                    "터미널을 먼저 종료해 주세요."
                );
                anyhow::ensure!(
                    !state.startup.as_ref().is_some_and(|s| s.status.is_none()),
                    "초기화 스크립트를 먼저 중지해 주세요."
                );
                if state.tree.root.exists() {
                    git::remove(&state.tree, discard)?;
                }
                self.saved.tasks.remove(&state.tree.root);
                let project = state.tree.project.clone();
                self.trees.remove(self.index);
                self.index = self
                    .trees
                    .iter()
                    .position(|s| s.tree.root == project)
                    .unwrap_or_default();
                if !self.trees.is_empty() {
                    self.select(self.index)?;
                }
            }
            Dialog::Create {
                branch,
                base,
                mut task,
                prompt,
                images,
            } => {
                if !task.startup.is_empty() {
                    jobs::validate(&task.startup)?
                }
                task.blocked = !task.startup.is_empty() && !task.manual;
                let project = state.tree.project.clone();
                let new_name = branch.trim().to_owned();
                let new_base = base.trim().to_owned();
                let job = jobs::Job::run(ctx, move || git::create(&project, &new_name, &new_base));
                self.creating = Some((
                    job,
                    Dialog::Create {
                        branch,
                        base,
                        task,
                        prompt,
                        images,
                    },
                ));
            }
        }
        self.dirty = true;
        Ok(())
    }
    pub(super) fn poll_create(&mut self, ctx: &e::Context) {
        if self.dialog.is_some() || self.tools.open() {
            return;
        }
        let Some((job, _)) = &self.creating else {
            return;
        };
        let Some(result) = job.poll() else { return };
        let Some((_, action)) = self.creating.take() else {
            return;
        };
        let root = match result {
            Ok(p) => p,
            Err(err) => {
                self.error = Some(err.to_string());
                self.dialog = Some(action);
                return;
            }
        };
        if let Dialog::Create {
            mut task,
            prompt,
            images,
            ..
        } = action
        {
            task.name = task.name.trim().to_owned();
            task.draft = prompt.clone();
            self.saved.tasks.insert(root.clone(), task);
            if let Err(err) = self.open(&root) {
                self.error = Some(err.to_string());
                return;
            }
            let state = &mut self.trees[self.index];
            if let Some(saved) = self.saved.tasks.get(&root) {
                state.task = saved.clone();
            }
            if !prompt.trim().is_empty() || !images.is_empty() {
                state.pending = Some((prompt, images));
            }
            let blocked = state.task.blocked;
            self.persist();
            if blocked && let Err(err) = self.start_script(ctx) {
                self.error = Some(err.to_string())
            }
        }
    }
    pub(super) fn show_dialog(&mut self, ctx: &e::Context) {
        let Some(mut action) = self.dialog.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let modal = e::Modal::new("task-dialog".into()).show(ctx, |ui| {
            ui.set_width(430.);
            let accept = e::ScrollArea::vertical()
                .id_salt("task-options")
                .max_height(ctx.content_rect().height() - 158.)
                .show(ui, |ui| match &mut action {
                    Dialog::Edit(task) => {
                        ui.heading("작업 설정");
                        options(ui, task, &self.monitor.report);
                        ui.label(muted("모델과 추론 수준은 새 대화부터 적용됩니다."));
                        "저장"
                    }
                    Dialog::Stop(kind) => {
                        ui.heading(format!("{} 터미널 종료", kind.label()));
                        ui.label("이 터미널의 프로세스와 작성 중인 입력이 종료됩니다.");
                        "종료"
                    }
                    Dialog::Remove { discard, changes } => {
                        ui.heading("Worktree 정리");
                        ui.label(self.trees[self.index].tree.root.display().to_string());
                        if self.trees[self.index].tree.root.exists() {
                            ui.label(format!(
                                "변경 파일 {changes}개 · 브랜치 {}",
                                self.trees[self.index].tree.branch
                            ));
                            ui.checkbox(
                                discard,
                                "변경·미추적·무시 파일과 연결된 로컬 브랜치까지 삭제",
                            );
                            if *discard {
                                ui.colored_label(RED, "커밋하지 않은 내용은 복구할 수 없습니다.");
                                "변경 사항 포함 삭제"
                            } else {
                                ui.label(
                                "남은 변경이나 무시된 파일이 있으면 중단하고 브랜치를 유지합니다.",
                            );
                                "작업 폴더 삭제"
                            }
                        } else {
                            "로컬 기록만 정리"
                        }
                    }
                    Dialog::Create {
                        branch,
                        base,
                        task,
                        prompt,
                        images,
                    } => {
                        ui.heading("새 작업");
                        ui.label(muted(
                            self.trees[self.index].tree.project.display().to_string(),
                        ));
                        options(ui, task, &self.monitor.report);
                        ui.horizontal(|ui| {
                            ui.label("새 브랜치");
                            ui.text_edit_singleline(branch);
                        });
                        ui.horizontal(|ui| {
                            ui.label("기준 브랜치 또는 커밋");
                            ui.text_edit_singleline(base);
                            ui.menu_button("목록", |ui| {
                                e::ScrollArea::vertical().max_height(230.).show(ui, |ui| {
                                    for name in &self.tools.branches {
                                        if ui.button(name).clicked() {
                                            *base = name.clone();
                                            ui.close();
                                        }
                                    }
                                });
                            });
                        });
                        let mut editor = e::TextEdit::multiline(prompt)
                            .desired_rows(5)
                            .desired_width(f32::INFINITY)
                            .hint_text("Codex에 보낼 첫 요청 · 비워 두면 Worktree만 만듭니다.")
                            .show(ui);
                        if let Some(dir) = &self.directory
                            && let Ok(path) = attachments::manifest(dir, &task.attachment_id)
                        {
                            ui.horizontal(|ui| {
                                let mut added = String::new();
                                if let Err(e) = tools::attachment_ui(ui, &path, &mut added) {
                                    self.error = Some(e.to_string());
                                } else if !added.is_empty() {
                                    use e::text::{CCursor, CCursorRange};
                                    let index = editor
                                        .state
                                        .cursor
                                        .char_range()
                                        .map_or(prompt.chars().count(), |c| c.primary.index);
                                    let byte = prompt
                                        .char_indices()
                                        .nth(index)
                                        .map_or(prompt.len(), |(i, _)| i);
                                    prompt.insert_str(byte, &added);
                                    editor.state.cursor.set_char_range(Some(CCursorRange::one(
                                        CCursor::new(index + added.chars().count()),
                                    )));
                                    editor.state.clone().store(ui.ctx(), editor.response.id);
                                    editor.response.request_focus();
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            if ui.button("이미지 추가").clicked()
                                && let Some(files) = rfd::FileDialog::new()
                                    .add_filter("이미지", &["png", "jpg", "jpeg", "webp"])
                                    .pick_files()
                            {
                                images.extend(files);
                            }
                            if !images.is_empty()
                                && ui
                                    .button(format!("이미지 {}개 지우기", images.len()))
                                    .clicked()
                            {
                                images.clear();
                            }
                        });
                        if prompt.trim().is_empty() && images.is_empty() {
                            "만들기"
                        } else {
                            "만들고 시작"
                        }
                    }
                })
                .inner;
            if let Some(message) = &self.error {
                ui.colored_label(RED, message);
            }
            ui.separator();
            ui.horizontal(|ui| {
                cancel = ui.button("취소").clicked();
                submit = ui.button(Text::new(accept).color(MINT)).clicked();
            });
        });
        if submit {
            let before = self.index;
            if let Err(error) = self.apply(action.clone(), ctx) {
                self.error = Some(error.to_string());
                if before == self.index {
                    self.dialog = Some(action);
                }
            } else {
                self.error = None;
            }
        } else if !cancel && !modal.should_close() {
            self.dialog = Some(action)
        }
        if self.dialog.is_none() {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    fn restores_selected_project_and_retains_subrepo_on_refresh() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let data = tmp.path().join("state");
        let root = tmp.path().canonicalize()?;
        let a = root.join("first");
        let b = root.join("second");
        let sub = b.join("nested");
        for path in [&a, &b, &sub] {
            fs::create_dir(path)?;
            let out = Command::new("git")
                .args(["init", "-b", "main"])
                .current_dir(path)
                .output()?;
            assert!(out.status.success());
        }
        let mut ws = Workspace::restore_from(Some(&a), Ok(data.clone()));
        ws.open(&b)?;
        ws.trees[ws.index].task.name = "작업 이름".into();
        ws.persist();
        let mut ws = Workspace::restore_from(None, Ok(data.clone()));
        assert_eq!(ws.trees.len(), 2);
        let tree = &mut ws.trees[ws.index];
        assert_eq!(tree.tree.root, b);
        assert_eq!(tree.task.name, "작업 이름");
        tree.set_repos(git::subrepos(&b)?);
        tree.switch_repo(1);
        fs::write(sub.join("파일.txt"), "처음")?;
        tree.set_changes(Changes::read(tree.repo_path(), None)?)?;
        tree.open_file(0)?;
        tree.set_repos(vec![b.join("added"), sub.clone()]);
        assert_eq!(tree.repo_path(), sub);
        fs::write(sub.join("파일.txt"), "수정")?;
        tree.set_changes(Changes::read(tree.repo_path(), Some("파일.txt".into()))?)?;
        assert!(tree.tab == Tab::Diff);
        assert_eq!(tree.diff.as_ref().unwrap().1, "수정");
        tree.set_repos(vec![]);
        assert_eq!(tree.repo_path(), b);
        assert!(tree.diff.is_none());
        assert!(tree.files.is_empty());
        let ws = Workspace::restore_from(Some(&a), Ok(data));
        assert_eq!(ws.trees[ws.index].tree.root, a);
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn native_panels_and_task_lifecycle() -> Result<()> {
    use std::{fs, process::Command, thread};
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("project");
    fs::create_dir(&repo)?;
    for args in [
        vec!["init", "-b", "main"],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    ] {
        let out = Command::new("git").args(args).current_dir(&repo).output()?;
        assert!(out.status.success());
    }
    let ctx = e::Context::default();
    style(&ctx);
    let mut ws = Workspace::new(Some(&repo));
    ws.directory = Some(tmp.path().join("state"));
    ws.fixture();
    let draw = |ws: &mut Workspace, width: f32, height: f32| {
        for _ in 0..3 {
            let input = e::RawInput {
                screen_rect: Some(e::Rect::from_min_size(e::Pos2::ZERO, vec2(width, height))),
                ..Default::default()
            };
            let frame = ctx.run(input, |ctx| ws.draw(ctx));
            assert!(!frame.shapes.is_empty());
        }
    };
    for (width, height, light) in [(960., 600., true), (1320., 850., false)] {
        ws.saved.preferences.light = light;
        ws.tools.diagram.graph = git::graph::load(&repo, false)?;
        for page in [
            tools::Page::Settings,
            tools::Page::Jump,
            tools::Page::Clone,
            tools::Page::Usage,
            tools::Page::Graph,
        ] {
            ws.tools.page = page;
            draw(&mut ws, width, height);
        }
        ws.tools.page = tools::Page::None;
        ws.dialog = Some(Dialog::Edit(ws.trees[0].task.clone()));
        draw(&mut ws, width, height);
        ws.dialog = Some(Dialog::Create {
            branch: "task/test".into(),
            base: "HEAD".into(),
            task: Task::default(),
            prompt: String::new(),
            images: vec![],
        });
        draw(&mut ws, width, height);
    }
    let create = ws.dialog.take().unwrap();
    ws.apply(create, &ctx)?;
    for _ in 0..500 {
        ws.poll_create(&ctx);
        if ws.creating.is_none() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(ws.trees.len(), 2, "{:?}", ws.error);
    assert_eq!(ws.index, 1);
    let linked = ws.trees[1].tree.root.clone();
    fs::write(linked.join("untracked.txt"), "keep")?;
    assert!(
        ws.apply(
            Dialog::Remove {
                discard: false,
                changes: 1
            },
            &ctx
        )
        .is_err()
    );
    assert!(linked.join("untracked.txt").exists());
    ws.apply(
        Dialog::Remove {
            discard: true,
            changes: 1,
        },
        &ctx,
    )?;
    assert!(!linked.exists());
    assert!(repo.is_dir());
    assert!(!git::branches(&repo)?.contains(&"task/test".to_string()));
    Ok(())
}
