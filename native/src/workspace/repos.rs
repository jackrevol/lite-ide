use super::*;
use std::{collections::HashSet, path::Component};

pub(super) struct Scan {
    paths: Vec<PathBuf>,
    removed: Vec<PathBuf>,
}

fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

impl Scan {
    fn read(
        root: &Path,
        known: &[PathBuf],
        checked: bool,
        rescan: bool,
        siblings: &[PathBuf],
    ) -> Result<Self> {
        if !rescan {
            let mut seen = HashSet::new();
            let paths: Vec<_> = known
                .iter()
                .filter(|p| relative(p) && seen.insert(*p))
                .map(|p| root.join(p))
                .filter(|p| git::is_subrepo(p))
                .collect();
            // 새 작업의 초기화 스크립트가 기존 목록과 전혀 다른 저장소를 만들 수 있습니다.
            if checked || !paths.is_empty() {
                return Ok(Self {
                    paths,
                    removed: vec![],
                });
            }
        }
        let paths = git::subrepos(root)?;
        // 수동 탐색에서도 다른 작업에 남아 있는 저장소의 위치는 보존합니다.
        let mut removed = vec![];
        if rescan {
            for path in known {
                if relative(path)
                    && !paths.contains(&root.join(path))
                    && !siblings
                        .iter()
                        .any(|other| other.join(path).join(".git").exists())
                {
                    removed.push(path.clone());
                }
            }
        }
        Ok(Self { paths, removed })
    }
}

impl TreeState {
    fn sort_repos(&mut self, order: &[PathBuf]) {
        if self.repos.len() <= 2 {
            return;
        }
        let selected = self.repo_path().to_owned();
        let root = &self.tree.root;
        let ranks: HashMap<_, _> = order
            .iter()
            .enumerate()
            .map(|(i, p)| (p.as_path(), i))
            .collect();
        self.repos[1..].sort_by_key(|path| {
            let relative = path.strip_prefix(root).unwrap_or(path);
            ranks.get(relative).copied().unwrap_or(usize::MAX)
        });
        self.repo = self.repos.iter().position(|p| *p == selected).unwrap_or(0);
    }
}

impl Workspace {
    pub(super) fn start_repo_scan(&mut self, ctx: &e::Context) {
        let state = &self.trees[self.index];
        if state.scanned || state.scan.is_some() || state.initializing() {
            return;
        }
        let root = state.tree.root.clone();
        let project = &state.tree.project;
        let known = self
            .saved
            .subrepos
            .get(project)
            .cloned()
            .unwrap_or_default();
        let checked = state.task.subrepos_checked && self.saved.subrepos.contains_key(project);
        let rescan = state.rescan && !state.task.blocked;
        let siblings: Vec<_> = if rescan {
            self.trees
                .iter()
                .filter(|t| t.tree.project == *project && t.tree.root != root)
                .map(|t| t.tree.root.clone())
                .collect()
        } else {
            vec![]
        };
        let state = &mut self.trees[self.index];
        state.scan = Some(jobs::Job::run(ctx, move || {
            Scan::read(&root, &known, checked, rescan, &siblings)
        }));
        state.refresh(ctx);
    }

    pub(super) fn finish_repo_scan(&mut self, scan: Scan, ctx: &e::Context) {
        let project = self.trees[self.index].tree.project.clone();
        let keep_missing = !scan.removed.is_empty()
            && self
                .trees
                .iter()
                .any(|t| t.tree.project == project && t.initializing());
        let state = &mut self.trees[self.index];
        let previous = state.repo_path().to_owned();
        let order = self.saved.subrepos.entry(project.clone()).or_default();
        let mut seen = HashSet::new();
        let old_len = order.len();
        order.retain(|p| {
            relative(p) && (keep_missing || !scan.removed.contains(p)) && seen.insert(p.clone())
        });
        let mut changed = old_len != order.len();
        for path in &scan.paths {
            if let Ok(sub) = path.strip_prefix(&state.tree.root)
                && relative(sub)
                && seen.insert(sub.to_owned())
            {
                order.push(sub.to_owned());
                changed = true;
            }
        }
        let checked = !state.task.blocked;
        self.dirty |= changed || state.task.subrepos_checked != checked;
        state.task.subrepos_checked = checked;
        state.set_repos(scan.paths);
        state.sort_repos(order);
        state.view.scan_counts(ctx, &state.repos, state.repo);
        if state.repo != 0 || previous != state.repo_path() {
            state.refresh(ctx);
        }
        if changed {
            // 다른 작업은 다시 선택할 때만 변경된 상대 경로를 확인합니다.
            for (i, other) in self.trees.iter_mut().enumerate() {
                if i != self.index && other.tree.project == project && !other.rescan {
                    other.scan = None;
                    other.scanned = false;
                }
            }
        }
    }

    pub(super) fn move_repo(&mut self, from: &Path, to: &Path) {
        let tree = self.trees[self.index].tree.clone();
        let (Ok(from), Ok(to)) = (from.strip_prefix(&tree.root), to.strip_prefix(&tree.root))
        else {
            return;
        };
        let Some(order) = self.saved.subrepos.get_mut(&tree.project) else {
            return;
        };
        let (Some(src), Some(dst)) = (
            order.iter().position(|p| p == from),
            order.iter().position(|p| p == to),
        ) else {
            return;
        };
        if src == dst || !relative(from) || !relative(to) {
            return;
        }
        let path = order.remove(src);
        order.insert(dst, path);
        for state in &mut self.trees {
            if state.tree.project == tree.project {
                state.sort_repos(order);
            }
        }
        self.dirty = true;
    }
}
