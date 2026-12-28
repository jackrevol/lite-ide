use super::*;
use crate::storage::{self, State, Task};
use crate::terminal::launch_codex;
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) enum Launch {
    New,
    Resume(String),
}

#[derive(Clone)]
pub(super) enum Dialog {
    Create {
        branch: String,
        base: String,
        task: Task,
        purpose: String,
        prompt: String,
        images: Vec<PathBuf>,
    },
    Edit(Task),
    Stop(Kind),
    Forget(PathBuf),
}
fn request_text(purpose: &str, requirements: &str) -> String {
    [("목적", purpose.trim()), ("요구사항", requirements.trim())]
        .into_iter()
        .filter(|(_, body)| !body.is_empty())
        .map(|(title, body)| format!("## {title}\n{body}"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn options(ui: &mut Ui, task: &mut Task, report: &crate::codex::Report) {
    ui.label(muted("작업 이름"));
    editor::show(ui, editor::id("name"), &mut task.name, 1, "");
    model_options(ui, task, report);
}

fn effort_choices<'a>(report: &'a crate::codex::Report, model: &str) -> Vec<&'a str> {
    let mut choices = vec![""];
    if let Some(efforts) = report.efforts.get(model).filter(|list| !list.is_empty()) {
        choices.extend(efforts.iter().map(String::as_str));
    } else {
        choices.extend(["low", "medium", "high", "xhigh"]);
    }
    choices
}
pub(super) fn model_options(ui: &mut Ui, task: &mut Task, report: &crate::codex::Report) {
    let models = &report.models;
    let levels = |model: &str| effort_choices(report, model);
    let before = task.model.clone();
    ui.columns(2, |columns| {
        let ui = &mut columns[0];
        ui.label(muted("메인 에이전트 모델"));
        e::ComboBox::from_id_salt("main-model")
            .width(ui.available_width())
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
        let ui = &mut columns[1];
        ui.label(muted("메인 에이전트 추론 수준"));
        e::ComboBox::from_id_salt("main-effort")
            .width(ui.available_width())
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
}
pub(super) fn advanced(ui: &mut Ui, task: &mut Task, report: &crate::codex::Report, project: bool) {
    let secondary = task.agent.model.clone();
    let models = &report.models;
    let levels = |model: &str| effort_choices(report, model);
    ui.label(muted("작업 스타일"));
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
    if project {
        ui.label("기본 기준 브랜치");
        editor::line(ui, "default-base", &mut task.base, |edit| {
            edit.hint_text("HEAD").desired_width(f32::INFINITY)
        });
    }
    ui.label("Startup 스크립트 상대 경로");
    editor::line(ui, "startup", &mut task.startup, |edit| edit);
    ui.checkbox(&mut task.manual, "자동 초기화 끄기");
    if ui.button("기본 설정으로 초기화").clicked() {
        task.model.clear();
        task.effort.clear();
        task.agent = Default::default();
        task.base.clear();
        task.startup.clear();
        task.manual = false;
    }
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
            task.reopen = state.restore.is_some()
                || state.terminals.get(&Kind::Codex).is_some_and(|t| !t.closed);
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
        let active = &self.trees[self.index];
        let state = self
            .trees
            .iter()
            .find(|s| s.tree.root == active.tree.project)
            .unwrap_or(active);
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
            branch: format!(
                "task/{}-{:08x}",
                chrono::Local::now().format("%Y-%m-%d"),
                stamp as u32
            ),
            base: if task.base.is_empty() {
                "HEAD".into()
            } else {
                task.base.clone()
            },
            task,
            purpose: String::new(),
            prompt: String::new(),
            images: vec![],
        });
        if self.directory.is_some() {
            self.monitor.refresh();
        }
    }
    pub(super) fn launch(&mut self, kind: Kind, action: Launch, ctx: &e::Context) -> Result<()> {
        let s = &mut self.trees[self.index];
        let resume = match &action {
            Launch::New => None,
            Launch::Resume(id) => Some(id.as_str()),
        };
        if kind == Kind::Codex
            && resume.is_none()
            && self.saved.preferences.auto_cli
            && self.monitor.enabled
            && !s.cli_ready
        {
            anyhow::ensure!(s.preparing.is_none(), "이미 시작 중입니다.");
            s.task.pending_request.get_or_insert_with(Default::default);
            s.preparing = Some(jobs::Job::run(ctx, crate::update::cli));
            self.dirty = true;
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
            anyhow::ensure!(
                !s.task.blocked,
                "먼저 작업 초기화를 마치거나 건너뛰어 주세요."
            );
            let (prompt, images) = s
                .task
                .pending_request
                .as_ref()
                .map_or(("", &[][..]), |request| {
                    (request.text.as_str(), request.images.as_slice())
                });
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
            let s = &mut self.trees[self.index];
            s.resume_error = None;
            s.live = bridge.as_ref().map(|_| Status::Connecting);
            s.bridge = bridge;
            s.restore = None;
            let request = s.task.pending_request.take();
            if resume.is_none() {
                if request.is_some_and(|request| !request.text.is_empty()) {
                    s.task.draft.clear();
                }
                s.task.thread.clear();
                self.monitor.refresh();
            }
        }
        self.dirty = true;
        Ok(())
    }
    pub(super) fn inactive_tasks(&self) -> impl Iterator<Item = (&PathBuf, &Task)> {
        self.saved.tasks.iter().filter(|(path, _)| {
            !self.deletions.contains_key(*path)
                && !self.saved.projects.contains(path)
                && !self.trees.iter().any(|t| &t.tree.root == *path)
        })
    }
    fn apply(&mut self, action: Dialog, ctx: &e::Context) -> Result<()> {
        if let Dialog::Forget(path) = &action {
            anyhow::ensure!(
                self.inactive_tasks().any(|(root, _)| root == path),
                "작업 목록이 변경되었습니다. 기록을 다시 확인해 주세요."
            );
            anyhow::ensure!(
                !path.join(".git").try_exists()?,
                "Git 연결이 확인되었습니다. 프로젝트를 다시 열어 주세요."
            );
            self.saved.tasks.remove(path);
            if self.saved.selected == *path {
                self.saved.selected.clear();
            }
            self.dirty = true;
            return Ok(());
        }
        let state = &mut self.trees[self.index];
        match action {
            Dialog::Forget(_) => unreachable!(),
            Dialog::Stop(kind) => {
                state.terminals.remove(&kind);
                if kind == Kind::Codex {
                    state.bridge = None;
                    state.live = None;
                    state.restore = None;
                }
            }
            Dialog::Edit(mut task) => {
                if !task.startup.is_empty() {
                    jobs::validate(&task.startup)?
                }
                task.thread = state.task.thread.clone();
                task.blocked = state.task.blocked;
                task.subrepos_checked = state.task.subrepos_checked;
                state.task = task;
            }
            Dialog::Create {
                branch,
                base,
                mut task,
                purpose,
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
                        purpose,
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
            purpose,
            prompt,
            images,
            ..
        } = action
        {
            let prompt = request_text(&purpose, &prompt);
            task.name = task.name.trim().to_owned();
            if task.name.is_empty() {
                task.name = git::branch(&root).unwrap_or_default();
            }
            task.draft = prompt.clone();
            task.pending_request = Some(PendingRequest {
                text: prompt,
                images,
            });
            if task.attachment_id.is_empty() {
                task.attachment_id = attachments::key(&root);
            }
            self.saved.tasks.insert(root.clone(), task);
            if let Err(err) = self.open(&root) {
                self.error = Some(err.to_string());
                return;
            }
            let state = &mut self.trees[self.index];
            if let Some(saved) = self.saved.tasks.get(&root) {
                state.task = saved.clone();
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
        let modal = e::Modal::new("task-dialog".into())
            .frame(Frame::window(&ctx.style()))
            .show(ctx, |ui| {
                ui.set_width(if matches!(action, Dialog::Create { .. }) {
                    488.
                } else {
                    448.
                });
                ui.set_max_height((ctx.content_rect().height() - 83.).min(750.));
                ui.spacing_mut().item_spacing.y = 10.;
                let accept = e::ScrollArea::vertical()
                    .id_salt("task-options")
                    .max_height(ctx.content_rect().height() - 158.)
                    .show(ui, |ui| match &mut action {
                        Dialog::Edit(task) => {
                            ui.heading("작업 설정");
                            options(ui, task, &self.monitor.report);
                            ui.collapsing("고급 설정", |ui| {
                                advanced(ui, task, &self.monitor.report, true)
                            });
                            ui.label(muted("모델과 추론 수준은 새 대화부터 적용됩니다."));
                            "저장"
                        }
                        Dialog::Stop(kind) => {
                            ui.heading(format!("{} 터미널 종료", kind.label()));
                            ui.label("이 터미널의 프로세스와 작성 중인 입력이 종료됩니다.");
                            "종료"
                        }
                        Dialog::Forget(path) => {
                            ui.heading("로컬 기록 정리");
                            ui.label(path.display().to_string());
                            ui.label("이 작업의 설정과 초안을 포함한 로컬 기록을 삭제합니다. 폴더, Git 브랜치와 Codex 원본 대화는 그대로 유지됩니다.");
                            "로컬 기록 정리"
                        }
                        Dialog::Create {
                            branch,
                            base,
                            task,
                            purpose,
                            prompt,
                            images,
                        } => {
                            ui.heading("새 작업");
                            ui.label(muted(format!(
                                "{}에서 작업을 시작합니다.",
                                file_name(&self.trees[self.index].tree.project)
                            )));
                            options(ui, task, &self.monitor.report);
                            ui.label(muted("목적"));
                            let purpose_id = editor::id("purpose");
                            let first = e::TextEdit::load_state(ctx, purpose_id).is_none();
                            let purpose_edit = editor::show(ui, purpose_id, purpose, 2,
                                "이 작업으로 어떤 결과를 얻고 싶은지 적어 주세요.");
                            if first {
                                purpose_edit.response.request_focus();
                            }
                            ui.label(muted("요구사항"));
                            let mut editor = editor::show(ui, editor::id("prompt"), prompt, 5,
                                "작업 범위, 지켜야 할 조건, 완료 기준을 적어 주세요.");
                            if let Some(dir) = self.directory.as_ref().or(self.fixture_dir.as_ref())
                                && let Ok(path) = attachments::manifest(dir, &task.attachment_id)
                            {
                                ui.horizontal(|ui| {
                                    let mut added = String::new();
                                    if let Err(e) = tools::attachment_ui(ui, &path, &mut added) {
                                        self.error = Some(e.to_string());
                                    } else if !added.is_empty() {
                                        use e::text::{CCursor, CCursorRange};
                                        let end = prompt.chars().count();
                                        let range = editor
                                            .state
                                            .cursor
                                            .char_range()
                                            .map_or(end..end, |c| c.as_sorted_char_range());
                                        let index = range.start;
                                        let offset = |n| {
                                            prompt
                                                .char_indices()
                                                .nth(n)
                                                .map_or(prompt.len(), |(i, _)| i)
                                        };
                                        prompt.replace_range(
                                            offset(index)..offset(range.end),
                                            &added,
                                        );
                                        editor.state.cursor.set_char_range(Some(
                                            CCursorRange::one(CCursor::new(
                                                index + added.chars().count(),
                                            )),
                                        ));
                                        editor.state.clone().store(ui.ctx(), editor.response.id);
                                        editor.response.request_focus();
                                    }
                                });
                            }
                            ui.separator();
                            ui.collapsing("고급 설정", |ui| {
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
                                advanced(ui, task, &self.monitor.report, false);
                                ui.horizontal(|ui| {
                                    ui.label("새 브랜치");
                                    editor::line(ui, "branch", branch, |edit| edit);
                                });
                                ui.horizontal(|ui| {
                                    ui.label("기준 브랜치 또는 커밋");
                                    editor::line(ui, "base", base, |edit| edit);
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
                            });
                            if purpose.trim().is_empty()
                                && prompt.trim().is_empty()
                                && images.is_empty()
                            {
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
                chrome::actions(ui, |ui| {
                    submit = chrome::primary(ui, accept).clicked();
                    cancel = ui.button("취소").clicked();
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
            editor::clear(ctx);
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    fn stale_task_cleanup_keeps_files_and_refuses_reconnected_repository() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("stale");
        fs::create_dir(&path)?;
        fs::write(path.join("draft"), "keep")?;
        let mut ws = Workspace::new(None);
        ws.saved.tasks.insert(path.clone(), Task::default());
        let ctx = e::Context::default();
        let action = Dialog::Forget(path.clone());
        fs::create_dir(path.join(".git"))?;
        assert!(ws.apply(action.clone(), &ctx).is_err());
        assert!(ws.saved.tasks.contains_key(&path));
        fs::remove_dir(path.join(".git"))?;
        ws.apply(action, &ctx)?;
        assert!(!ws.saved.tasks.contains_key(&path));
        assert_eq!(fs::read_to_string(path.join("draft"))?, "keep");
        Ok(())
    }
    #[test]
    fn request_preserves_original_sections() {
        assert_eq!(
            request_text("  목적입니다 ", "여러 줄\n조건"),
            "## 목적\n목적입니다\n\n## 요구사항\n여러 줄\n조건"
        );
        assert_eq!(request_text("", "내용"), "## 요구사항\n내용");
        assert_eq!(request_text("  ", " "), "");
    }
    #[test]
    fn new_worktree_discovers_ignored_repos_after_startup() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let project = tmp.path().join("project");
        fs::create_dir(&project)?;
        fs::write(project.join(".gitignore"), "libs/\n.ready\n")?;
        fs::write(project.join(".gitattributes"), "*.sh text eol=lf\n")?;
        // 첫 화면을 그린 다음에야 스크립트가 저장소를 만들게 합니다.
        fs::write(
            project.join("setup.sh"),
            r#"while [ ! -f .ready ]; do sleep 0.05; done
for name in api client tools shared; do
    git init -q -b main "libs/$name"
    echo "$name" > "libs/$name/new.txt"
done
"#,
        )?;
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "initial",
            ],
        ] {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&project)
                    .status()?
                    .success()
            );
        }
        let mut ws = Workspace::new(Some(&project));
        let ctx = e::Context::default();
        let order = ["libs/tools", "libs/api", "libs/client", "libs/shared"].map(PathBuf::from);
        let project = ws.trees[0].tree.project.clone();
        ws.saved.subrepos.insert(project.clone(), order.to_vec());
        ws.trees[0].task.startup = "setup.sh".into();
        ws.begin_creation();
        let action = ws.dialog.take().unwrap();
        ws.apply(action, &ctx)?;
        let wait = |ws: &mut Workspace, done: fn(&Workspace) -> bool| -> Result<()> {
            let start = Instant::now();
            while !done(ws) {
                ws.poll_create(&ctx);
                ws.update(&ctx);
                ws.poll_tools(&ctx);
                anyhow::ensure!(ws.error.is_none(), "{:?}", ws.error);
                anyhow::ensure!(
                    start.elapsed() < Duration::from_secs(12),
                    "저장소 갱신 시간 초과"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        };
        wait(&mut ws, |w| {
            w.creating.is_none() && w.trees[w.index].scan.is_none()
        })?;
        assert_eq!(ws.index, 1);
        let root = ws.trees[1].tree.root.clone();
        assert!(ws.trees[1].task.blocked);
        assert!(!root.join("libs").exists());
        assert_eq!(ws.saved.subrepos[&project], order);
        fs::write(root.join(".ready"), "")?;
        wait(&mut ws, |w| !w.trees[1].task.blocked)?;
        wait(&mut ws, |w| w.trees[1].scanned)?;
        assert_eq!(ws.trees[1].repos[1..], order.map(|p| root.join(p)));
        ws.move_repo(&root.join("libs/api"), &root.join("libs/tools"));
        wait(&mut ws, |w| w.trees[1].view.counts.len() == 5)?;
        let tree = &mut ws.trees[1];
        for sub in &tree.repos[1..] {
            assert_eq!(tree.view.counts[sub], 1);
        }
        tree.switch_repo(1);
        tree.refresh(&ctx);
        wait(&mut ws, |w| w.trees[1].changes.is_none())?;
        let tree = &mut ws.trees[1];
        assert_eq!(tree.repo_path(), root.join("libs/api"));
        tree.open_file(0)?;
        assert_eq!(tree.diff.as_ref().unwrap().1.trim(), "api");

        // 재실행 직전의 탐색 결과가 늦게 도착하거나 다른 작업을 보고 있어도
        // 초기화가 끝난 뒤의 목록에서 선택 경로와 변경 건수를 복구합니다.
        tree.invalidate_repos();
        ws.update(&ctx);
        assert!(ws.trees[1].scan.is_some() || ws.trees[1].scanned);
        fs::write(root.join("setup.sh"), "git init -q -b main libs/added\n")?;
        ws.start_script(&ctx)?;
        assert!(ws.trees[1].scan.is_none());
        ws.select(0)?;
        wait(&mut ws, |w| !w.trees[1].task.blocked)?;
        assert!(!ws.trees[1].scanned);
        ws.select(1)?;
        wait(&mut ws, |w| {
            w.trees[1].scanned && w.trees[1].view.counts.len() == 6
        })?;
        assert_eq!(ws.trees[1].repo_path(), root.join("libs/api"));
        assert_eq!(ws.trees[1].view.counts[&root.join("libs/added")], 0);
        assert_eq!(ws.trees[1].repos[5], root.join("libs/added"));
        ws.trees[0].invalidate_repos();
        ws.select(0)?;
        wait(&mut ws, |w| w.trees[0].scanned)?;
        assert_eq!(ws.trees[0].repos.len(), 1);
        assert_eq!(ws.saved.subrepos[&project].len(), 5);
        fs::write(root.join("libs/added/changed.txt"), "change")?;
        ws.select(1)?;
        wait(&mut ws, |w| {
            let tree = &w.trees[1];
            tree.view.counts.get(&tree.tree.root.join("libs/added")) == Some(&1)
        })?;
        assert_eq!(ws.trees[1].repo_path(), root.join("libs/api"));
        Ok(())
    }

    #[test]
    fn subrepo_order_survives_restart_and_manual_discovery() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let data = dir.join("data");
        let root = dir.join("project");
        let a = root.join("libs/api");
        let b = root.join("tools/api");
        let c = root.join("added");
        let init = |path: &Path| -> Result<()> {
            fs::create_dir_all(path)?;
            assert!(
                Command::new("git")
                    .args(["init", "-q", "-b", "main"])
                    .current_dir(path)
                    .status()?
                    .success()
            );
            Ok(())
        };
        for path in [&root, &a, &b] {
            init(path)?;
        }
        let ctx = e::Context::default();
        let scan = |ws: &mut Workspace| -> Result<()> {
            ws.monitor.enabled = false;
            let start = Instant::now();
            while !ws.trees[ws.index].scanned
                || ws.trees[ws.index].changes.is_some()
                || ws.trees[ws.index].view.counts.len() != ws.trees[ws.index].repos.len()
            {
                ws.update(&ctx);
                anyhow::ensure!(ws.error.is_none(), "{:?}", ws.error);
                anyhow::ensure!(
                    start.elapsed() < Duration::from_secs(10),
                    "서브레포 탐색 시간 초과"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        };
        let mut ws = Workspace::restore_from(Some(&root), Ok(data.clone()));
        scan(&mut ws)?;
        assert_eq!(ws.trees[0].repos, [&root, &a, &b].map(PathBuf::clone));
        ws.trees[0].switch_repo(1);
        ws.move_repo(&b, &a);
        ws.move_repo(&root, &a);
        ws.move_repo(&b, &root);
        assert_eq!(ws.trees[0].repo_path(), a);
        assert_eq!(ws.trees[0].repo, 2);
        ws.persist();
        drop(ws);
        init(&c)?;
        // 저장된 경로만 확인합니다. 새로 만든 저장소는 명시적으로 갱신할 때 발견합니다.
        let mut ws = Workspace::restore_from(None, Ok(data.clone()));
        scan(&mut ws)?;
        assert_eq!(ws.trees[0].repos, [&root, &b, &a].map(PathBuf::clone));
        ws.trees[0].invalidate_repos();
        scan(&mut ws)?;
        assert_eq!(ws.trees[0].repos, [&root, &b, &a, &c].map(PathBuf::clone));
        ws.trees[0].switch_repo(2);
        fs::rename(&a, dir.join("removed"))?;
        ws.trees[0].invalidate_repos();
        scan(&mut ws)?;
        assert_eq!(ws.trees[0].repo_path(), root);
        ws.persist();
        let saved = State::load(&data)?;
        assert_eq!(
            saved.subrepos[&root],
            ["tools/api", "added"].map(PathBuf::from)
        );
        Ok(())
    }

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
        assert!(
            Command::new("git")
                .args(["symbolic-ref", "HEAD", "refs/heads/sub-branch"])
                .current_dir(&sub)
                .status()?
                .success()
        );
        fs::write(sub.join("파일.txt"), "처음")?;
        tree.set_changes(Changes::read(tree.repo_path(), None, tree.view.expanded())?)?;
        assert_eq!(tree.view.branch.as_deref(), Some("sub-branch"));
        assert_eq!(tree.tree.branch, "main");
        assert_eq!(tree.view.counts.get(&sub), Some(&1));
        tree.open_file(0)?;
        tree.set_repos(vec![b.join("added"), sub.clone()]);
        assert_eq!(tree.repo_path(), sub);
        fs::write(sub.join("파일.txt"), "수정")?;
        tree.set_changes(Changes::read(
            tree.repo_path(),
            Some("파일.txt".into()),
            tree.view.expanded(),
        )?)?;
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
        for page in [
            tools::Page::Settings,
            tools::Page::Jump,
            tools::Page::Project,
            tools::Page::Usage,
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
            purpose: String::new(),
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
    #[cfg(unix)]
    {
        let mut cmd = portable_pty::CommandBuilder::new("/bin/sh");
        cmd.args([
            "-c",
            "trap '' HUP TERM; sleep 90 & echo $! > child.pid; wait",
        ]);
        ws.start(Kind::Shell, cmd, &ctx)?;
    }
    #[cfg(not(unix))]
    ws.start(Kind::Shell, Kind::Shell.command(), &ctx)?;
    // Codex 슬롯에도 실제 PTY를 열되 외부 계정이나 대화에 연결하지 않습니다.
    ws.start(Kind::Codex, Kind::Shell.command(), &ctx)?;
    ws.trees[1].live = Some(Status::Waiting);
    fs::write(linked.join(".gitignore"), "/cache/\n")?;
    fs::create_dir(linked.join("cache"))?;
    fs::write(linked.join("cache/file"), "keep")?;
    ws.persist();
    let manifest = attachments::manifest(
        ws.directory.as_deref().unwrap(),
        &ws.trees[1].task.attachment_id,
    )?;
    fs::create_dir_all(manifest.parent().unwrap())?;
    fs::write(&manifest, "[]")?;
    // A locked tree must survive a failed removal, including the live PTYs.
    let lock = |op: &str| {
        Command::new("git")
            .current_dir(&repo)
            .args(["worktree", op, "--"])
            .arg(&linked)
            .status()
    };
    assert!(lock("lock")?.success());
    ws.begin_remove(1, &ctx)?;
    assert!(ws.dialog.is_none());
    assert_eq!(ws.index, 0);
    assert!(ws.deletions.contains_key(&linked));
    assert!(!ws.inactive_tasks().any(|(path, _)| path == &linked));
    assert!(ws.apply(Dialog::Forget(linked.clone()), &ctx).is_err());
    ws.finish_deletions();
    assert!(ws.error.is_some());
    assert_eq!(ws.index, 0);
    assert!(linked.join("untracked.txt").exists());
    assert!(linked.join("cache/file").exists());
    assert_eq!(ws.trees[1].terminals.len(), 2);
    assert_eq!(ws.trees[1].status(Kind::Codex), Status::Waiting);
    assert!(manifest.exists());
    assert!(lock("unlock")?.success());
    let mut pids = ws.trees[1]
        .terminals
        .values()
        .filter_map(Terminal::pid)
        .collect::<Vec<_>>();
    assert_eq!(pids.len(), 2);
    if cfg!(unix) {
        pids.push(
            fs::read_to_string(linked.join("child.pid"))?
                .trim()
                .parse()?,
        );
    }
    ws.start(Kind::Shell, Kind::Shell.command(), &ctx)?;
    let survivor = ws.trees[0].terminals[&Kind::Shell].pid().unwrap();
    ws.begin_remove(1, &ctx)?;
    assert!(ws.begin_remove(0, &ctx).is_err());
    assert_eq!(ws.trees.len(), 1);
    assert!(ws.deletions.contains_key(&linked));
    ws.begin_creation();
    assert!(matches!(ws.dialog, Some(Dialog::Create { .. })));
    ws.dialog = None;
    for _ in 0..500 {
        ws.poll_deletions();
        if ws.deletions.is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(ws.deletions.is_empty());
    assert_eq!(ws.index, 0);
    ws.persist();
    assert!(
        !State::load(ws.directory.as_ref().unwrap())?
            .tasks
            .contains_key(&linked)
    );
    assert!(!linked.exists());
    assert!(!manifest.exists());
    for _ in 0..100 {
        if jobs::processes(&pids).is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        jobs::processes(&pids).is_empty(),
        "삭제한 작업의 터미널 또는 자식 프로세스가 남았습니다."
    );
    assert_eq!(
        ws.trees[0]
            .terminals
            .get_mut(&Kind::Shell)
            .unwrap()
            .running_pid(),
        Some(survivor)
    );
    assert!(repo.is_dir());
    assert!(!git::branches(&repo)?.contains(&"task/test".to_string()));
    Ok(())
}
