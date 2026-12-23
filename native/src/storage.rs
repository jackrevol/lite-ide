use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

const FILE: &str = "native-workspace-v1.json";

#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Task {
    pub name: String,
    pub draft: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_request: Option<PendingRequest>,
    pub thread: String,
    pub model: String,
    pub effort: String,
    pub shell: bool,
    pub agent: Agent,
    pub base: String,
    pub startup: String,
    pub manual: bool,
    pub blocked: bool,
    pub attachment_id: String,
    pub reopen: bool,
    pub subrepos_checked: bool,
    pub hidden: BTreeMap<String, i64>,
}
#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct PendingRequest {
    pub text: String,
    pub images: Vec<PathBuf>,
}

#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Agent {
    pub style: String,
    pub model: String,
    pub effort: String,
    pub max_concurrent: Option<u32>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub light: bool,
    pub browser: String,
    pub enabled: bool,
    pub sound_enabled: bool,
    pub sound: String,
    pub volume: u8,
    pub custom: PathBuf,
    pub retention: u32,
    pub left: f32,
    pub right: f32,
    pub hide_changes: bool,
    pub auto_cli: bool,
    #[cfg(target_os = "macos")]
    pub builtin_hangul: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            light: false,
            browser: "chrome".into(),
            enabled: true,
            sound_enabled: true,
            sound: "chime".into(),
            volume: 70,
            custom: PathBuf::new(),
            retention: 14,
            left: 230.,
            right: 260.,
            hide_changes: false,
            auto_cli: true,
            #[cfg(target_os = "macos")]
            builtin_hangul: true,
        }
    }
}

#[derive(Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct State {
    pub preferences: Preferences,
    pub projects: Vec<PathBuf>,
    // 프로젝트별 탭 순서입니다. 각 Worktree의 루트에 상대적인 경로만 저장합니다.
    pub subrepos: BTreeMap<PathBuf, Vec<PathBuf>>,
    pub selected: PathBuf,
    pub tasks: BTreeMap<PathBuf, Task>,
}

pub fn directory() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("LITE_IDE_DATA_DIR") {
        return Ok(path.into());
    }
    #[cfg(windows)]
    let base =
        PathBuf::from(std::env::var_os("APPDATA").context("APPDATA 경로를 찾을 수 없습니다.")?);
    #[cfg(not(windows))]
    let base = std::env::home_dir()
        .context("홈 폴더를 찾을 수 없습니다.")?
        .join("Library/Application Support");
    Ok(base.join("lite-ide"))
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn legacy<T: serde::de::DeserializeOwned + Default>(dir: &Path, file: &str) -> T {
    fs::read(dir.join(file))
        .ok()
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or_default()
}

impl State {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        match fs::read(path) {
            Ok(bytes) => {
                return serde_json::from_slice(&bytes)
                    .context("네이티브 작업 기록을 읽지 못해 자동 저장을 중단했습니다.");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        // 기존 Electron의 프로젝트와 검증 가능한 대화 ID만 복사합니다. 명령과 초안은 재실행하지 않습니다.
        let mut state = Self::default();
        for path in legacy::<Vec<PathBuf>>(dir, "projects.json") {
            if path.is_absolute() {
                state.projects.push(path)
            }
        }
        let settings: serde_json::Value = legacy(dir, "settings.json");
        state.preferences =
            serde_json::from_value(settings["notifications"].clone()).unwrap_or_default();
        if let Some(file) = settings["notifications"]["customSound"]["fileName"].as_str()
            && Path::new(file).components().count() == 1
        {
            state.preferences.custom = dir.join("notification-sounds").join(file);
        }
        if let Some(browser) = settings["browser"]["browser"].as_str() {
            state.preferences.browser = browser.to_string();
        }
        if let Some(days) = settings["sessionTabRetentionDays"].as_u64() {
            state.preferences.retention = days as u32;
        }
        if let Some(defaults) = settings["projects"].as_object() {
            for (path, options) in defaults {
                if let Ok(root) = Path::new(path).canonicalize() {
                    let task = state.tasks.entry(root).or_default();
                    task.base = options["baseRef"].as_str().unwrap_or("").into();
                    task.startup = options["startupScriptPath"].as_str().unwrap_or("").into();
                    task.manual = options["startupAutoRun"] == false;
                    task.agent = serde_json::from_value(options["agentSettings"].clone())
                        .unwrap_or_default();
                    task.model = options["model"].as_str().unwrap_or_default().to_owned();
                    task.effort = options["effort"].as_str().unwrap_or_default().to_owned();
                }
            }
        }
        import_workspace(&mut state, dir).context(
            "기존 작업을 읽지 못해 원본과 새 기록을 보존합니다. 기존 앱을 닫고 다시 시도해 주세요.",
        )?;
        let startup: serde_json::Value = legacy(dir, "startup-runs.json");
        for value in startup["required"].as_array().into_iter().flatten() {
            if let Some(root) = value
                .as_str()
                .and_then(|path| Path::new(path).canonicalize().ok())
            {
                state.tasks.entry(root).or_default().blocked = true;
            }
        }
        for path in legacy::<Vec<PathBuf>>(dir, "terminal-resume.json.update.json") {
            if let Ok(root) = path.canonicalize() {
                state.tasks.entry(root).or_default().reopen = true;
            }
        }
        for (path, id) in legacy::<Vec<(PathBuf, String)>>(dir, "terminal-resume.json.threads.json")
        {
            if path.is_absolute()
                && valid_id(&id)
                && let Ok(root) = path.canonicalize()
            {
                state.tasks.entry(root).or_default().thread = id;
            }
        }
        Ok(state)
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(file.as_file_mut(), self)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(FILE))?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn existing_workspace_gets_builtin_hangul_and_keeps_system_override() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        fs::write(
            tmp.path().join(FILE),
            r#"{"preferences":{"left":245.0,"autoCli":false},"selected":"/project/task","tasks":{"/project/task":{"thread":"aaaaaaaa-0000-1111-1234-123456789abc","reopen":true}}}"#,
        )?;
        let mut state = State::load(tmp.path())?;
        assert!(state.preferences.builtin_hangul);
        assert!(!state.preferences.auto_cli);
        assert_eq!(state.preferences.left, 245.);
        assert!(state.tasks[&state.selected].reopen);
        state.preferences.builtin_hangul = false;
        state.save(tmp.path())?;
        assert_eq!(State::load(tmp.path())?, state);
        Ok(())
    }

    #[test]
    fn legacy_data_remains_intact_and_corruption_does_not_reset_native_state() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().canonicalize()?;
        let projects = serde_json::to_vec(&[&path])?;
        fs::write(path.join("projects.json"), &projects)?;
        let id = "aaaaaaaa-0000-1111-1234-123456789abc";
        fs::write(
            path.join("terminal-resume.json.threads.json"),
            serde_json::to_vec(&[(&path, id), (&path, "--last")])?,
        )?;
        let mut state = State::load(&path)?;
        assert_eq!(state.tasks[&path].thread, id);
        state.selected = path.clone();
        state.save(&path)?;
        state.tasks.get_mut(&path).unwrap().name = "작업 A".to_string();
        state.save(&path)?;
        assert_eq!(State::load(&path)?, state);
        assert_eq!(fs::read(path.join("projects.json"))?, projects);
        fs::write(path.join(FILE), "bad")?;
        assert!(State::load(&path).is_err());
        Ok(())
    }
}

// Chromium은 문자열 앞에 Latin-1 또는 UTF-16LE 구분 바이트를 붙입니다.
fn chromium_string(value: &[u8]) -> Option<String> {
    let (&tag, bytes) = value.split_first()?;
    match tag {
        1 => Some(bytes.iter().copied().map(char::from).collect()),
        0 if bytes.len() % 2 == 0 => String::from_utf16(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
        .ok(),
        _ => None,
    }
}
fn import_workspace(state: &mut State, dir: &Path) -> Result<()> {
    use rusty_leveldb::{DB, LdbIterator};
    let source = dir.join("Local Storage/leveldb");
    if !source.join("CURRENT").exists() {
        return Ok(());
    }
    // 열린 Electron DB에는 쓰기 잠금조차 걸지 않습니다.
    let copy = tempfile::tempdir()?;
    for entry in fs::read_dir(&source)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.file_name() != "LOCK" {
            fs::copy(entry.path(), copy.path().join(entry.file_name()))?;
        }
    }
    let mut db = DB::open(copy.path(), Default::default()).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut iter = db.new_iter().map_err(|e| anyhow::anyhow!("{e}"))?;
    while let Some((key, value)) = iter.next() {
        if !key.starts_with(b"_file://") && !key.starts_with(b"_http://localhost:") {
            continue;
        }
        if key.ends_with(b"\x00\x01lite-ide.theme") {
            state.preferences.light = chromium_string(&value).as_deref() == Some("light");
        }
        if !key.ends_with(b"\x00\x01lite-ide.workspace.v3") {
            continue;
        }
        let data: serde_json::Value =
            serde_json::from_str(&chromium_string(&value).context("저장된 작업 인코딩 오류")?)?;
        for entry in data["tasks"].as_array().into_iter().flatten() {
            let Some(id) = entry["id"]
                .as_str()
                .filter(|id| crate::attachments::manifest(dir, id).is_ok())
            else {
                continue;
            };
            let Some(project) = entry["project"]
                .as_str()
                .and_then(|p| Path::new(p).canonicalize().ok())
            else {
                continue;
            };
            if !state
                .projects
                .iter()
                .any(|p| p.canonicalize().as_ref().ok() == Some(&project))
            {
                continue;
            }
            let Some(root) = entry["path"]
                .as_str()
                .and_then(|p| Path::new(p).canonicalize().ok())
            else {
                continue;
            };
            if root == project {
                continue;
            }
            let mut t = state.tasks.get(&project).cloned().unwrap_or_default();
            t.attachment_id = id.to_string();
            t.name = entry["name"].as_str().unwrap_or_default().into();
            t.shell = entry["terminalKind"] == "shell";
            if let Some(name) = entry["model"].as_str() {
                t.model = name.into();
            }
            if let Some(effort) = entry["effort"].as_str() {
                t.effort = effort.into();
            }
            if let Ok(agent) = serde_json::from_value(entry["agentSettings"].clone()) {
                t.agent = agent;
            }
            t.draft = entry["draft"].as_str().unwrap_or_default().into();
            t.thread = entry["threadId"]
                .as_str()
                .filter(|s| valid_id(s))
                .unwrap_or_default()
                .into();
            if data["taskId"] == id {
                state.selected = root.clone();
            }
            state.tasks.insert(root, t);
        }
    }
    Ok(())
}
#[cfg(test)]
#[test]
#[ignore = "기존 앱의 저장소 복사본 가져오기"]
fn import_local() -> Result<()> {
    let dir = directory()?;
    let data = State::load(&dir)?;
    let count = data
        .tasks
        .values()
        .filter(|t| !t.attachment_id.is_empty())
        .count();
    println!(
        "프로젝트 {}개 · 작업 {}개 · 대화 ID {}개",
        data.projects.len(),
        count,
        data.tasks.values().filter(|t| !t.thread.is_empty()).count()
    );
    anyhow::ensure!(
        count > 0 && !data.selected.as_os_str().is_empty(),
        "작업을 가져오지 못했습니다."
    );
    Ok(())
}
