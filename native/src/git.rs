use anyhow::{Result, bail, ensure};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug)]
pub struct Worktree {
    pub root: PathBuf,
    pub project: PathBuf,
    pub branch: String,
}

#[derive(Debug)]
pub struct Change {
    pub status: String,
    pub path: String,
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let result = cmd
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["--no-optional-locks", "--literal-pathspecs"])
        .args(args)
        .output()?;
    if !result.status.success() {
        bail!("{}", String::from_utf8_lossy(&result.stderr).trim())
    }
    Ok(String::from_utf8(result.stdout)?)
}

pub fn worktrees(root: &Path) -> Result<Vec<Worktree>> {
    let data = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    let mut trees = Vec::new();
    let mut project = None;
    for entry in data.split("\0\0") {
        let mut fields = entry.split('\0');
        let Some(path) = fields.next().and_then(|s| s.strip_prefix("worktree ")) else {
            continue;
        };
        let Ok(root) = PathBuf::from(path).canonicalize() else {
            continue;
        };
        if !root.join(".git").exists() {
            continue;
        }
        let branch = fields
            .find_map(|s| s.strip_prefix("branch refs/heads/"))
            .unwrap_or("detached HEAD")
            .to_string();
        trees.push(Worktree {
            project: project.get_or_insert_with(|| root.clone()).clone(),
            root,
            branch,
        });
    }
    ensure!(!trees.is_empty(), "사용 가능한 Git 작업 경로가 없습니다.");
    Ok(trees)
}

fn porcelain(root: &Path) -> Result<String> {
    git(
        root,
        &["status", "--porcelain=v1", "-z", "--no-renames", "-uall"],
    )
}

pub fn change_count(root: &Path) -> Result<usize> {
    Ok(porcelain(root)?.bytes().filter(|b| *b == 0).count())
}

pub fn changes(root: &Path) -> Result<Vec<Change>> {
    Ok(porcelain(root)?
        .split_terminator('\0')
        .filter_map(|line| {
            Some(Change {
                status: line.get(..2)?.trim().to_string(),
                path: line.get(3..)?.to_string(),
            })
        })
        .collect())
}

pub fn preview(root: &Path, change: &Change) -> Result<String> {
    const LIMIT: usize = 1024 * 1024;
    if change.status == "??" {
        let path = root.join(&change.path);
        ensure!(
            path.symlink_metadata()?.is_file()
                && path.canonicalize()?.starts_with(root.canonicalize()?),
            "일반 파일만 미리 볼 수 있습니다."
        );
        let mut data = Vec::new();
        fs::File::open(path)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut data)?;
        ensure!(data.len() <= LIMIT, "미리보기 한도 1 MiB를 초과했습니다.");
        ensure!(!data.contains(&0), "바이너리 파일입니다.");
        return Ok(String::from_utf8(data)?);
    }
    let mut result = String::new();
    for (staged, title) in [(true, "스테이징"), (false, "작업 폴더")] {
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        if staged {
            args.push("--cached")
        }
        args.extend(["--", &change.path]);
        let patch = git(root, &args)?;
        if !patch.is_empty() {
            ensure!(patch.len() <= LIMIT, "변경 내용이 1 MiB를 초과했습니다.");
            result.push_str(&format!("{title}\n{patch}\n"));
        }
    }
    if result.is_empty() {
        result.push_str("표시할 변경 내용이 없습니다.")
    }
    Ok(result)
}

pub fn cli_path(path: &Path) -> Result<&str> {
    let text = path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("경로를 읽을 수 없습니다."))?;
    #[cfg(windows)]
    if !text.starts_with(r"\\?\UNC\") {
        return Ok(text.trim_start_matches(r"\\?\"));
    }
    Ok(text)
}

pub fn create(project: &Path, branch: &str, base: &str) -> Result<PathBuf> {
    ensure!(
        !branch.is_empty() && branch.len() <= 100 && !branch.starts_with('-'),
        "새 브랜치 이름을 확인해 주세요."
    );
    git(project, &["check-ref-format", "--branch", branch])?;
    ensure!(
        !base.is_empty() && !base.starts_with('-') && !base.contains(char::is_control),
        "기준 브랜치를 확인해 주세요."
    );
    let remotes = git(project, &["remote"])?;
    let local = git(
        project,
        &[
            "rev-parse",
            "--symbolic-full-name",
            "--verify",
            "--end-of-options",
            base,
        ],
    )?;
    let local = local.trim();
    let mut reference = base.to_owned();
    if !remotes.trim().is_empty() {
        git(project, &["fetch", "--all", "--prune", "--no-tags"])?;
        if let Some(name) = local.strip_prefix("refs/heads/") {
            let upstream = git(project, &["for-each-ref", "--format=%(upstream)", local])?;
            if !upstream.trim().is_empty() {
                reference = upstream.trim().into();
            } else {
                let refs = git(
                    project,
                    &["for-each-ref", "--format=%(refname)", "refs/remotes/"],
                )?;
                let candidates = remotes
                    .lines()
                    .map(|r| format!("refs/remotes/{r}/{name}"))
                    .filter(|s| refs.lines().any(|r| r == s))
                    .collect::<Vec<_>>();
                if let Some(origin) = candidates
                    .iter()
                    .find(|s| s.starts_with("refs/remotes/origin/"))
                {
                    reference = origin.clone();
                } else if candidates.len() == 1 {
                    reference = candidates[0].clone();
                } else if candidates.len() > 1 {
                    bail!("같은 이름의 원격 브랜치가 여러 개입니다. 기준 원격을 선택해 주세요.")
                }
            }
        }
    }
    let commit = git(
        project,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )?;
    let folder = project
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("프로젝트 경로를 확인해 주세요."))?;
    let parent = project.with_file_name(format!("{}-worktrees", folder.to_string_lossy()));
    fs::create_dir_all(&parent)?;
    ensure!(
        !parent.symlink_metadata()?.is_symlink(),
        "작업 폴더는 바로가기를 사용할 수 없습니다."
    );
    let name = branch.replace(['/', '\\'], "-");
    // Git이 빈 폴더인지 다시 검사합니다. 실패했을 때 다른 작업의 내용을 삭제하지 않습니다.
    let path = tempfile::Builder::new()
        .prefix(&format!("{name}-"))
        .tempdir_in(parent)?
        .keep();
    if let Err(e) = git(
        project,
        &[
            "worktree",
            "add",
            "-b",
            branch,
            cli_path(&path)?,
            commit.trim(),
        ],
    ) {
        let _ = fs::remove_dir(&path);
        return Err(e);
    }
    Ok(path.canonicalize()?)
}

pub fn registered(tree: &Worktree) -> Result<bool> {
    if !tree.root.try_exists()? || !tree.root.join(".git").try_exists()? {
        return Ok(false);
    }
    Ok(worktrees(&tree.project)?
        .iter()
        .any(|t| t.root == tree.root && t.project == tree.project))
}

pub fn ignored_entries(root: &Path) -> Result<usize> {
    let paths = git(
        root,
        &[
            "ls-files",
            "-o",
            "-i",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
    )?;
    Ok(paths.split_terminator('\0').count())
}

pub fn check_remove(tree: &Worktree, discard: bool) -> Result<()> {
    ensure!(
        tree.root != tree.project && registered(tree)?,
        "등록된 추가 Worktree만 정리할 수 있습니다."
    );
    ensure!(
        tree.root.canonicalize()? == tree.root && tree.root.join(".git").is_file(),
        "작업 폴더가 변경되었습니다. 삭제 내용을 다시 확인해 주세요."
    );
    ensure!(
        branch(&tree.root)? == tree.branch,
        "브랜치가 변경되었습니다. 삭제 내용을 다시 확인해 주세요."
    );
    ensure!(
        !git(&tree.project, &["worktree", "list", "--porcelain", "-z"])?
            .split("\0\0")
            .any(|entry| entry.split('\0').any(|s| s.starts_with("locked"))
                && entry
                    .split('\0')
                    .next()
                    .and_then(|s| s.strip_prefix("worktree "))
                    .and_then(|s| Path::new(s).canonicalize().ok())
                    .as_ref()
                    == Some(&tree.root)),
        "잠긴 Worktree는 정리할 수 없습니다."
    );

    if !discard {
        ensure!(
            changes(&tree.root)?.is_empty(),
            "작업 폴더에 커밋하지 않은 변경이 있습니다."
        );
        ensure!(
            ignored_entries(&tree.root)? == 0,
            "무시된 파일이 있어 작업 폴더를 보존했습니다."
        );
    }
    Ok(())
}
pub fn remove(tree: &Worktree, discard: bool) -> Result<()> {
    check_remove(tree, discard)?;
    if discard {
        let head = git(&tree.root, &["rev-parse", "HEAD"])?;
        git(
            &tree.project,
            &["worktree", "remove", "--force", "--", cli_path(&tree.root)?],
        )?;
        if tree.branch != "detached HEAD"
            && !worktrees(&tree.project)?
                .iter()
                .any(|t| t.branch == tree.branch)
        {
            let reference = format!("refs/heads/{}", tree.branch);
            ensure!(
                git(&tree.project, &["rev-parse", "--verify", &reference])? == head,
                "브랜치가 변경되어 보존했습니다."
            );
            git(&tree.project, &["branch", "-D", "--", &tree.branch])?;
        }
        return Ok(());
    }
    git(
        &tree.project,
        &["worktree", "remove", "--", cli_path(&tree.root)?],
    )?;
    Ok(())
}

pub fn subrepos(root: &Path) -> Result<Vec<PathBuf>> {
    let mut result = vec![];
    let mut stack = vec![root.to_owned()];
    while let Some(parent) = stack.pop() {
        for entry in fs::read_dir(parent)?.flatten() {
            if !entry.file_type()?.is_dir()
                || matches!(
                    entry.file_name().to_str(),
                    Some(
                        ".git"
                            | "node_modules"
                            | ".codegraph"
                            | ".venv"
                            | "vendor"
                            | "target"
                            | "out"
                            | "artifacts"
                            | "release"
                    )
                )
            {
                continue;
            }
            let child = entry.path();
            if child.join(".git").exists()
                && let Ok(top) = git(&child, &["rev-parse", "--show-toplevel"])
                && Path::new(top.trim()).canonicalize().as_deref().ok() == Some(&child)
            {
                result.push(child.clone());
            }
            stack.push(child);
        }
    }
    result.sort();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_accepts_exactly_one_mib() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let item = Change {
            path: "큰 파일".into(),
            status: "??".into(),
        };
        let path = dir.path().join(&item.path);
        fs::write(&path, vec![b'a'; 1024 * 1024])?;
        assert_eq!(preview(dir.path(), &item)?.len(), 1024 * 1024);
        fs::write(&path, vec![b'a'; 1024 * 1024 + 1])?;
        assert!(preview(dir.path(), &item).is_err());
        Ok(())
    }
    #[test]
    fn managed_worktree_and_subrepos() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let main = tmp.path().join("main");
        fs::create_dir(&main)?;
        git(&main, &["init", "-b", "main"])?;
        git(
            &main,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "first",
            ],
        )?;
        let path = create(&main, "task/sample", "HEAD")?;
        let trees = worktrees(&path)?;
        assert_eq!(trees.len(), 2);
        use crate::codex::trust::WorktreeTrust;
        assert!(WorktreeTrust::registered(&main).is_none());
        assert!(WorktreeTrust::registered(&path).is_some());
        let copy = tmp.path().join("copy");
        fs::create_dir(&copy)?;
        fs::copy(path.join(".git"), copy.join(".git"))?;
        assert!(WorktreeTrust::registered(&copy).is_none());
        assert!(remove(&trees[0], false).is_err());
        fs::write(path.join("draft"), "pending")?;
        assert!(remove(&trees[1], false).is_err());
        fs::remove_file(path.join("draft"))?;
        remove(&trees[1], false)?;
        assert!(git(&main, &["rev-parse", "--verify", "task/sample"]).is_ok());
        let sub = main.join("nested");
        fs::create_dir(&sub)?;
        git(&sub, &["init"])?;
        assert_eq!(subrepos(&main.canonicalize()?)?, [sub.canonicalize()?]);
        Ok(())
    }
    #[test]
    fn reads_real_status_and_both_diffs() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("lite-native-{}", std::process::id()));
        fs::create_dir(&dir)?;
        git(&dir, &["init", "-b", "main"])?;
        let name = "한글 [1].txt";
        fs::write(dir.join(name), "first\n")?;
        let list = changes(&dir)?;
        assert_eq!(preview(&dir, &list[0])?, "first\n");
        git(&dir, &["add", "--", name])?;
        fs::write(dir.join(name), "second\n")?;
        let list = changes(&dir)?;
        assert_eq!(change_count(&dir)?, list.len());
        let diff = preview(&dir, &list[0])?;
        assert!(diff.contains("+first") && diff.contains("+second"));
        assert_eq!(worktrees(&dir)?[0].branch, "main");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join(name), dir.join("link"))?;
            assert!(
                preview(
                    &dir,
                    &Change {
                        status: "??".into(),
                        path: "link".into()
                    }
                )
                .is_err()
            );
        }
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}

pub fn clone_repo(parent: &Path, url: &str, name: &str) -> Result<PathBuf> {
    let valid = url::Url::parse(url).ok().is_some_and(|u| {
        matches!(u.scheme(), "ssh" | "https" | "http")
            && u.host_str().is_some()
            && u.password().is_none()
            && (u.scheme() == "ssh" || u.username().is_empty())
            && u.query().is_none()
            && u.fragment().is_none()
    });
    let scp = url.split_once(':').is_some_and(|(host, path)| {
        host.split_once('@').is_some_and(|(user, host)| {
            [user, host].iter().all(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
        }) && !path.is_empty()
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-/%~".contains(&b))
    });
    ensure!(
        (valid || scp)
            && !url.starts_with('-')
            && !url.contains(char::is_whitespace)
            && !url.contains(char::is_control)
            && url.len() <= 2048,
        "인증 정보가 없는 HTTPS 또는 SSH 저장소 주소를 사용해 주세요."
    );
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    ensure!(
        !name.is_empty()
            && name.len() <= 100
            && !name.ends_with(['.', ' '])
            && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            && !name.contains(char::is_control)
            && !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            && !(stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.as_bytes()[3].is_ascii_digit()),
        "폴더 이름을 확인해 주세요."
    );
    fs::create_dir_all(parent)?;
    let root = parent.canonicalize()?;
    let target = root.join(name);
    fs::create_dir(&target)?;
    git(
        &root,
        &[
            "-c",
            "core.hooksPath=",
            "clone",
            "--",
            url,
            cli_path(&target)?,
        ],
    )?;
    Ok(target)
}
pub mod graph;
pub fn branch(root: &Path) -> Result<String> {
    let name = git(root, &["branch", "--show-current"])?;
    Ok(if name.trim().is_empty() {
        "detached HEAD".into()
    } else {
        name.trim().into()
    })
}
pub fn branches(root: &Path) -> Result<Vec<String>> {
    Ok(git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads",
            "refs/remotes",
        ],
    )?
    .lines()
    .map(String::from)
    .collect())
}
pub fn ignored(root: &Path, dir: &Path) -> Result<Vec<(PathBuf, bool)>> {
    let dir = dir.canonicalize()?;
    ensure!(dir.starts_with(root), "작업 폴더 밖의 경로입니다.");
    let mut files = vec![];
    for entry in fs::read_dir(dir)?.flatten() {
        if entry.file_name() == ".git" || entry.file_type()?.is_symlink() {
            continue;
        }
        let path = entry.path();
        files.push((path.strip_prefix(root)?.to_owned(), path.is_dir()));
    }
    files.sort_by_key(|(path, dir)| (!dir, path.clone()));
    let mut result = vec![];
    for slice in files.chunks(100) {
        let mut cmd = crate::jobs::command("git");
        cmd.current_dir(root)
            .args(["check-ignore", "-z", "--stdin"]);
        use std::{io::Write, process::Stdio};
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let mut input = Vec::new();
        for (path, _) in slice {
            input.extend_from_slice(path.to_string_lossy().replace('\\', "/").as_bytes());
            input.push(0);
        }
        let mut pipe = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || pipe.write_all(&input));
        let data = child.wait_with_output()?;
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("무시 파일 입력 실패"))??;
        ensure!(
            matches!(data.status.code(), Some(0 | 1)),
            "무시 파일을 조회하지 못했습니다."
        );
        let data = String::from_utf8(data.stdout)?;
        let paths = data
            .split_terminator('\0')
            .map(Path::new)
            .collect::<std::collections::HashSet<_>>();
        result.extend(
            slice
                .iter()
                .filter(|(p, _)| paths.contains(p.as_path()))
                .cloned(),
        );
    }
    Ok(result)
}
#[cfg(test)]
#[test]
fn clone_guards_and_ignored_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    for (url, name) in [
        ("ext::echo", "repo"),
        ("https://x/y", "../other"),
        ("https://pass@x/y", "copy"),
        ("git@example.com:foo", "nul"),
    ] {
        assert!(clone_repo(&root, url, name).is_err());
    }
    git(&root, &["init"])?;
    fs::write(root.join(".gitignore"), "out/\n")?;
    fs::create_dir(root.join("out"))?;
    assert_eq!(ignored(&root, &root)?, [(PathBuf::from("out"), true)]);
    Ok(())
}
