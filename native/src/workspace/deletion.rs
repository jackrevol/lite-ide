use super::*;

pub(super) struct Outcome {
    restore: Option<Box<TreeState>>,
    error: Option<String>,
}

impl Workspace {
    pub(super) fn begin_remove(&mut self, index: usize, ctx: &e::Context) -> Result<()> {
        let tree = &self
            .trees
            .get(index)
            .context("작업을 찾지 못했습니다.")?
            .tree;
        let root = tree.root.clone();
        anyhow::ensure!(
            root != tree.project && !self.deletions.contains_key(&root),
            "등록된 추가 Worktree만 삭제할 수 있습니다."
        );
        anyhow::ensure!(
            !self.saved.projects.iter().any(|p| p.starts_with(&root))
                && !self
                    .trees
                    .iter()
                    .any(|t| t.tree.root != root && t.tree.root.starts_with(&root))
                && !self.deletions.keys().any(|p| p.starts_with(&root)),
            "다른 프로젝트나 작업을 포함한 폴더는 삭제할 수 없습니다."
        );
        let mut state = self.trees.remove(index);
        let attachment = &state.task.attachment_id;
        let manifest = self
            .directory
            .as_deref()
            .filter(|_| {
                !self
                    .saved
                    .tasks
                    .iter()
                    .any(|(p, t)| p != &root && &t.attachment_id == attachment)
            })
            .filter(|_| {
                !self
                    .trees
                    .iter()
                    .any(|s| &s.task.attachment_id == attachment)
            })
            .and_then(|dir| attachments::manifest(dir, attachment).ok());
        if index == self.index {
            self.index = self
                .trees
                .iter()
                .position(|s| s.tree.root == state.tree.project)
                .unwrap_or_default();
            self.last_refresh = Instant::now() - Duration::from_secs(10);
        } else if index < self.index {
            self.index -= 1;
        }
        self.keyboard = None;
        self.dirty = true;
        // Keep the saved task until Git confirms removal. Never reselect it on completion.
        let job = jobs::Job::run(ctx, move || {
            let result = (|| -> Result<()> {
                let connected = git::registered(&state.tree)?;
                if connected {
                    git::check_remove(&state.tree)?;
                } else {
                    anyhow::ensure!(
                        !state.tree.root.join(".git").try_exists()?,
                        "작업 폴더의 Git 연결이 변경되었습니다."
                    );
                }
                let roots = state
                    .terminals
                    .values_mut()
                    .filter_map(Terminal::running_pid)
                    .collect::<Vec<_>>();
                jobs::terminate_terminals(&roots);
                state.bridge = None;
                state.terminals.clear(); // Drop waits for each PTY child and releases its buffers.
                state.startup = None;
                state.reopen = false;
                state.live = None;
                state.pending = None;
                state.verify = None;
                state.preparing = None;
                if connected {
                    git::remove(&state.tree)?;
                }
                if let Some(path) = manifest
                    && let Err(err) = std::fs::remove_file(path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(err).context("작업 첨부 목록을 정리하지 못했습니다.");
                }
                Ok(())
            })();
            let error = result.err().map(|err| err.to_string());
            let restore = (error.is_some() && state.tree.root.try_exists().unwrap_or(true))
                .then(|| Box::new(state));
            Ok(Outcome { restore, error })
        });
        self.deletions.insert(root, job);
        ctx.request_repaint();
        Ok(())
    }

    fn complete_removal(&mut self, path: PathBuf, result: Result<Outcome>) {
        let error = match result {
            Ok(outcome) => {
                if let Some(state) = outcome.restore {
                    self.trees.push(*state);
                } else {
                    self.saved.tasks.remove(&path);
                    if self.saved.selected == path {
                        self.saved.selected.clear();
                    }
                }
                outcome.error
            }
            Err(err) => Some(err.to_string()),
        };
        if let Some(reason) = error {
            self.error = Some(format!("작업 삭제 오류 · {} · {reason}", path.display()));
        }
        self.dirty = true;
    }

    pub(super) fn poll_deletions(&mut self) {
        let mut done = Vec::new();
        self.deletions.retain(|root, job| {
            if let Some(result) = job.poll() {
                done.push((root.clone(), result));
                false
            } else {
                true
            }
        });
        for (root, result) in done {
            self.complete_removal(root, result);
        }
    }

    // Called only after the event loop exits, so closing the app cannot orphan cleanup.
    pub fn finish_deletions(&mut self) {
        if self.deletions.is_empty() {
            return;
        }
        for (root, job) in std::mem::take(&mut self.deletions) {
            self.complete_removal(root, job.wait());
        }
        self.persist();
    }
}
