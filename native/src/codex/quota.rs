use chrono::{DateTime, Local};
use serde_json::Value;

#[derive(Default, Debug)]
pub struct Quota {
    pub plan: String,
    pub buckets: Vec<Bucket>,
    pub credits: Option<u64>,
    pub nearest: Option<Credit>,
    pub checked: Option<DateTime<Local>>,
}
#[derive(Debug)]
pub struct Bucket {
    pub name: String,
    pub windows: Vec<Window>,
}
#[derive(Debug)]
pub struct Window {
    pub label: String,
    pub remaining: f64,
    pub reset: Option<i64>,
}
#[derive(Debug)]
pub struct Credit {
    pub title: String,
    pub granted: Option<i64>,
    pub expires: Option<i64>,
}

pub fn date(seconds: i64) -> String {
    DateTime::from_timestamp(seconds, 0)
        .map(|d| {
            d.with_timezone(&Local)
                .format("%-m. %-d. %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn countdown(reset: Option<i64>, now: i64) -> String {
    let Some(reset) = reset else {
        return "초기화 시간 미제공".into();
    };
    let m = (reset - now + 59) / 60;
    match m {
        ..=0 => "초기화 확인 중".into(),
        1..=59 => format!("{m}분 후 초기화"),
        60..=1439 => format!("{}시간 {}분 후 초기화", m / 60, m % 60),
        _ => format!("{}일 {}시간 후 초기화", m / 1440, m % 1440 / 60),
    }
}
pub fn parse(data: &Value) -> Quota {
    let now = Local::now();
    let mut quota = Quota {
        checked: Some(now),
        ..Default::default()
    };
    let entries: Vec<_> = match data["rateLimitsByLimitId"].as_object() {
        Some(map) if !map.is_empty() => map.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        _ => vec![(
            data["rateLimits"]["limitId"].as_str().unwrap_or("codex"),
            &data["rateLimits"],
        )],
    };
    for (id, bucket) in entries {
        let mut windows = Vec::new();
        for key in ["primary", "secondary"] {
            let item = &bucket[key];
            let Some(used) = item["usedPercent"].as_f64() else {
                continue;
            };
            let label = match item["windowDurationMins"].as_u64().unwrap_or(0) {
                0 if key == "primary" => "기본 한도".into(),
                0 => "추가 한도".into(),
                n if n % 10080 == 0 => format!("{}주", n / 10080),
                n if n % 1440 == 0 => format!("{}일", n / 1440),
                n if n % 60 == 0 => format!("{}시간", n / 60),
                n => format!("{n}분"),
            };
            windows.push(Window {
                label,
                remaining: (100. - used).clamp(0., 100.),
                reset: item["resetsAt"].as_i64().filter(|v| *v > 0),
            });
        }
        if windows.is_empty() {
            continue;
        }
        if quota.plan.is_empty() {
            quota.plan = bucket["planType"].as_str().unwrap_or("").to_owned();
        }
        let name = bucket["limitName"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        quota.buckets.push(Bucket {
            name: name.to_owned(),
            windows,
        });
        if quota.buckets.len() == 1 && matches!(id, "codex" | "default") {
            quota.buckets[0].name.clear();
        }
    }
    if quota.buckets.len() > 1 && quota.buckets[0].name.is_empty() {
        quota.buckets[0].name = "Codex".into();
    }
    if quota.plan.is_empty() {
        quota.plan = data["rateLimits"]["planType"]
            .as_str()
            .unwrap_or("")
            .to_owned();
    }
    if let Some(c) = quota.plan.get_mut(..1) {
        c.make_ascii_uppercase();
    }
    let reset = &data["rateLimitResetCredits"];
    quota.credits = reset["availableCount"].as_u64();
    quota.nearest = reset["credits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| {
            c["status"] == "available"
                && c["expiresAt"].as_i64().is_none_or(|v| v > now.timestamp())
        })
        .min_by_key(|c| c["expiresAt"].as_i64().unwrap_or(i64::MAX))
        .map(|c| Credit {
            title: c["title"].as_str().unwrap_or("").into(),
            granted: c["grantedAt"].as_i64(),
            expires: c["expiresAt"].as_i64(),
        });
    quota
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weekly_only_and_credit_expiry() {
        let q = parse(
            &serde_json::json!({"rateLimitsByLimitId":{"codex":{"planType":"pro","secondary":{"windowDurationMins":10080,"usedPercent":2}}},"rateLimitResetCredits":{"availableCount":2,"credits":[{"status":"available","expiresAt":1},{"status":"available","expiresAt":null},{"status":"available","expiresAt":4102444800_i64}]}}),
        );
        assert_eq!(q.plan, "Pro");
        let w = &q.buckets[0].windows[0];
        assert_eq!((w.label.as_str(), w.remaining), ("1주", 98.));
        assert_eq!(q.nearest.unwrap().expires, Some(4102444800));
        assert_eq!(countdown(Some(3660), 0), "1시간 1분 후 초기화");
    }
}
