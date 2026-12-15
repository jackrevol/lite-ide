// 원본 프로젝트의 기존 선택을 등록된 Worktree의 TUI 신뢰 조회에만 반영합니다.
// 설정 파일과 실행 권한, 거부된 경로는 변경하지 않습니다.
use super::*;
use crate::git;
use std::collections::HashSet;

pub(crate) struct WorktreeTrust {
    workspace: PathBuf,
    primary: PathBuf,
    pending: HashSet<String>,
}

fn key(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let path = git::cli_path(path).ok()?;
    #[cfg(windows)]
    let path = path.to_lowercase();
    Some(path.into())
}

impl WorktreeTrust {
    pub fn registered(workspace: &Path) -> Option<Self> {
        let workspace = workspace.canonicalize().ok()?;
        if !workspace.join(".git").is_file() {
            return None;
        }
        let primary = git::worktrees(&workspace).ok()?.first()?.root.clone();
        // .git 포인터만 복사한 폴더를 제외하려면 원본에서도 등록을 확인해야 합니다.
        if !primary.join(".git").is_dir() {
            return None;
        }
        let listed = git::worktrees(&primary).ok()?;
        if listed.first()?.root != primary || !listed.iter().skip(1).any(|t| t.root == workspace) {
            return None;
        }
        Some(Self {
            primary: key(&primary)?,
            workspace: key(&workspace)?,
            pending: HashSet::new(),
        })
    }

    pub fn track(&mut self, request: &Value) {
        let Some(id) = request["id"].as_str() else {
            return;
        };
        if !id.starts_with("tui-project-trust-read-") {
            return;
        }
        self.pending.remove(id);
        let params = &request["params"];
        if request["method"] == "config/read"
            && params["includeLayers"] == true
            && params["cwd"]
                .as_str()
                .and_then(|s| key(Path::new(s)))
                .as_ref()
                == Some(&self.workspace)
            && self.pending.len() < 32
        {
            self.pending.insert(id.into());
        }
    }

    pub fn response(&mut self, message: &Message) -> Option<Message> {
        let Message::Text(text) = message else {
            return None;
        };
        if self.pending.is_empty() || !text.contains("tui-project-trust-read-") {
            return None;
        }
        let mut response: Value = serde_json::from_str(text).ok()?;
        if !self.pending.remove(response["id"].as_str()?)
            || response.get("method").is_some()
            || response.get("error").is_some()
        {
            return None;
        }
        let result = response.get_mut("result")?;
        if result["layers"]
            .as_array()?
            .iter()
            .any(|layer| layer["name"]["type"] == "project" && !layer["disabledReason"].is_null())
        {
            return None;
        }
        let projects = result
            .get_mut("config")?
            .get_mut("projects")?
            .as_object_mut()?;
        let mut trusted = false;
        for (path, entry) in projects.iter() {
            let Some(path) = key(Path::new(path)) else {
                continue;
            };
            if path == self.workspace
                || (entry["trust_level"] == "untrusted" && self.workspace.starts_with(&path))
            {
                return None;
            }
            if path == self.primary {
                if entry["trust_level"] != "trusted" {
                    return None;
                }
                trusted = true;
            }
        }
        if !trusted {
            return None;
        }
        projects.insert(
            self.workspace.to_str()?.to_owned(),
            json!({"trust_level":"trusted"}),
        );
        Some(Message::text(response.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_only_for_matching_single_read_and_explicitly_trusted_primary() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let primary = key(&root.join("main")).unwrap();
        let workspace = key(&root.join("linked/task")).unwrap();
        let mut trust = WorktreeTrust {
            primary: primary.clone(),
            workspace: workspace.clone(),
            pending: HashSet::new(),
        };
        let id = "tui-project-trust-read-123";
        let request =
            json!({"id":id,"method":"config/read","params":{"cwd":workspace,"includeLayers":true}});
        let trusted = json!({"trust_level":"trusted"});
        let deny = json!({"trust_level":"untrusted"});
        let reply = |projects: Value, layers: Value| {
            Message::text(
                json!({"id":id,"result":{"layers":layers,"config":{"projects":projects}}})
                    .to_string(),
            )
        };
        let good = reply(json!({(primary.to_str().unwrap()):trusted}), json!([]));
        for wrong in [
            json!({"method":"config/read","id":id,"params":{"cwd":primary,"includeLayers":true}}),
            json!({"method":"config/read","id":id,"params":{"cwd":workspace,"includeLayers":false}}),
            json!({"method":"thread/start","id":id,"params":{"cwd":workspace,"includeLayers":true}}),
        ] {
            trust.track(&wrong);
            assert!(trust.response(&good).is_none());
        }
        trust.track(&request);
        let changed = trust.response(&good).unwrap();
        let result: Value = serde_json::from_str(changed.to_text()?)?;
        assert_eq!(
            result["result"]["config"]["projects"][workspace.to_str().unwrap()],
            trusted
        );
        assert!(trust.response(&good).is_none());
        let p = primary.to_str().unwrap();
        let w = workspace.to_str().unwrap();
        for projects in [
            json!({}),
            json!({(p):deny}),
            json!({(p):trusted,(w):deny}),
            json!({(p):trusted,(w):{}}),
            json!({(p):trusted,(workspace.parent().unwrap().to_str().unwrap()):deny}),
        ] {
            trust.track(&request);
            assert!(trust.response(&reply(projects, json!([]))).is_none());
        }
        trust.track(&request);
        assert!(
            trust
                .response(&reply(
                    json!({(p):trusted}),
                    json!([{"name":{"type":"project"},"disabledReason":"restricted"}])
                ))
                .is_none()
        );
        Ok(())
    }
}
