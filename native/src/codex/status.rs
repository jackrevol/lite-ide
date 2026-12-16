use serde::Deserialize;
use serde_json::Value;

// 대화 본문과 도구 출력은 터미널로 그대로 전달하고 상태 판정에 필요한 필드만 읽습니다.
#[derive(Deserialize)]
pub(super) struct Turn {
    #[serde(default)]
    pub status: Value,
}

#[derive(Deserialize)]
struct Notification {
    method: String,
    params: Params,
}
#[derive(Deserialize)]
struct Params {
    #[serde(rename = "threadId")]
    id: String,
    #[serde(default)]
    status: Value,
    turn: Option<Turn>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Connected,
    Disconnected,
    Startup,
    Running,
    Waiting,
    Completed,
    Idle,
    Failed,
    Interrupted,
}
impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connecting => "연결 중",
            Self::Connected => "연결됨",
            Self::Disconnected => "연결 안 됨",
            Self::Startup => "Startup 스크립트 실행 중",
            Self::Running => "작업 중",
            Self::Waiting => "질문 대기 중",
            Self::Completed => "작업 완료됨",
            Self::Idle => "작업 완료됨 · 입력 대기 중",
            Self::Failed => "작업 완료됨 · 작업 실패",
            Self::Interrupted => "작업 완료됨 · 작업 중단",
        }
    }
    pub fn active(self) -> bool {
        matches!(self, Self::Running | Self::Waiting)
    }
    pub fn finished(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Idle | Self::Failed | Self::Interrupted
        )
    }
    pub(super) fn read(status: &Value, turn: &Value) -> Self {
        if status["activeFlags"].as_array().is_some_and(|flags| {
            flags
                .iter()
                .any(|v| matches!(v.as_str(), Some("waitingOnUserInput" | "waitingOnApproval")))
        }) {
            return Self::Waiting;
        }
        if status["type"] == "systemError" {
            return Self::Failed;
        }
        match turn.as_str() {
            Some("completed") => Self::Completed,
            Some("failed") => Self::Failed,
            Some("interrupted") => Self::Interrupted,
            Some("inProgress") => Self::Running,
            _ => match status["type"].as_str() {
                Some("active") => Self::Running,
                Some("idle") => Self::Idle,
                Some("notLoaded") => Self::Completed,
                _ => Self::Disconnected,
            },
        }
    }
    pub fn thread(thread: &Value) -> Self {
        let turn = thread["turns"]
            .as_array()
            .and_then(|list| list.last())
            .map_or(&Value::Null, |t| &t["status"]);
        Self::read(&thread["status"], turn)
    }
    pub fn notification(text: &str) -> Option<(String, Self)> {
        if ![
            "thread/status/changed",
            "turn/started",
            "turn/completed",
            "thread/closed",
        ]
        .iter()
        .any(|s| text.contains(s))
        {
            return None;
        }
        let Notification { method, params } = serde_json::from_str(text).ok()?;
        let state = match method.as_str() {
            "thread/status/changed" => Self::read(&params.status, &Value::Null),
            "turn/started" => Self::Running,
            "turn/completed" => match params.turn.as_ref().and_then(|t| t.status.as_str()) {
                Some("failed") => Self::Failed,
                Some("interrupted") => Self::Interrupted,
                _ => Self::Completed,
            },
            "thread/closed" => Self::Disconnected,
            _ => return None,
        };
        Some((params.id, state))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn waiting_wins_and_finished_turn_is_not_running() {
        for flag in ["waitingOnUserInput", "waitingOnApproval"] {
            assert_eq!(
                Status::thread(
                    &json!({"status":{"type":"active","activeFlags":[flag]},"turns":[{"status":"completed"}]})
                ),
                Status::Waiting
            );
        }
        for (turn, state) in [
            ("completed", Status::Completed),
            ("failed", Status::Failed),
            ("interrupted", Status::Interrupted),
            ("inProgress", Status::Running),
        ] {
            assert_eq!(
                Status::thread(&json!({"status":{"type":"active"},"turns":[{"status":turn}]})),
                state
            );
        }
        assert_eq!(
            Status::notification(
                r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"status":"completed"}}}"#
            ),
            Some(("t".into(), Status::Completed))
        );
        assert!(!Status::Waiting.finished());
    }
}
