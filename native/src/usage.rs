use anyhow::Result;
use chrono::{DateTime, Datelike, Days, Local, NaiveDate};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

fn price(model: &str) -> Option<[f64; 3]> {
    Some(match model {
        "gpt-6.2-astra" => [8., 0.4, 40.],
        "gpt-6.2-sol" | "gpt-6.1-sol" => [2., 0.1, 10.],
        "gpt-6-astra" => [10., 1., 50.],
        "gpt-6.1-terra" => [1., 0.05, 5.],
        "gpt-6-sol" => [2., 0.2, 10.],
        "gpt-6-luna" => [0.1, 0.01, 0.5],
        "gpt-5.6-sol" => [4., 0.4, 20.],
        "gpt-5.6-terra" => [2., 0.2, 12.],
        "gpt-5.6-luna" => [0.2, 0.02, 1.2],
        _ => return None,
    })
}
#[derive(Default, Copy, Clone)]
pub struct Amount {
    pub tokens: u64,
    pub missing: u64,
    usd: f64,
}
impl Amount {
    fn add(&mut self, v: Self) {
        self.tokens += v.tokens;
        self.missing += v.missing;
        self.usd += v.usd;
    }
    pub fn estimate(&self) -> String {
        if self.tokens == 0 {
            return "기록 없음".into();
        }
        if self.tokens == self.missing {
            return "환산 정보 없음".into();
        }
        let mut label = if self.usd > 0. && self.usd < 0.01 {
            "$0.01 미만".into()
        } else {
            let cents = (self.usd * 100.).round() as u64;
            format!("${}.{:02}", number(cents / 100), cents % 100)
        };
        if self.missing > 0 {
            label.push_str(" · 일부");
        }
        label
    }
}
pub fn number(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
pub struct Period {
    pub label: &'static str,
    pub from: NaiveDate,
    pub through: NaiveDate,
    pub total: Amount,
}
pub struct History {
    pub periods: [Period; 4],
    pub days: BTreeMap<NaiveDate, Amount>,
}
struct Summary {
    modified: SystemTime,
    len: u64,
    records: HashMap<String, (NaiveDate, Amount)>,
}
#[derive(Default)]
struct Cache {
    files: HashMap<PathBuf, Summary>,
    date: Option<NaiveDate>,
}
pub fn history() -> Result<History> {
    static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
    let home = std::env::var_os("CODEX_HOME")
        .map(Into::into)
        .unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".codex"));
    let mut cache = CACHE.lock().unwrap_or_else(|err| err.into_inner());
    cache.collect(&home, Local::now().date_naive())
}
impl Cache {
    fn collect(&mut self, home: &Path, now: NaiveDate) -> Result<History> {
        if self.date != Some(now) {
            self.files.clear();
            self.date = Some(now);
        }
        let first = now.with_day(1).unwrap();
        let last = first - Days::new(1);
        let prev = last.with_day(1).unwrap();
        let mut files = HashMap::new();
        let mut dirs = vec![home.join("sessions"), home.join("archived_sessions")];
        while let Some(dir) = dirs.pop() {
            if !dir.exists() {
                continue;
            }
            for entry in fs::read_dir(dir)?.flatten() {
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if !entry.file_type()?.is_file()
                    || !entry.file_name().to_string_lossy().starts_with("rollout-")
                    || !path.extension().is_some_and(|e| e == "jsonl")
                {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                let modified = meta.modified()?;
                let len = meta.len();
                if DateTime::<Local>::from(modified).date_naive() < prev {
                    continue;
                }
                if let Some(old) = self.files.remove(&path)
                    && old.modified == modified
                    && old.len == len
                {
                    files.insert(path, old);
                    continue;
                }
                let Ok(file) = fs::File::open(&path) else {
                    continue;
                };
                let mut seen = HashMap::new();
                let mut models = HashMap::new();
                let mut openai = false;
                for line in BufReader::new(file).lines().map_while(Result::ok) {
                    if !["session_meta", "turn_context", "token_usage_record"]
                        .iter()
                        .any(|t| line.contains(t))
                    {
                        continue;
                    }
                    let Ok(row) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    let p = &row["payload"];
                    let turn = p["turn_id"].as_str().unwrap_or("");
                    match row["type"].as_str() {
                        Some("session_meta") => openai = p["model_provider"] == "openai",
                        Some("turn_context") if openai && !turn.is_empty() => {
                            models.insert(
                                turn.to_owned(),
                                p["model"].as_str().unwrap_or("").to_owned(),
                            );
                        }
                        Some("token_usage_record") => {
                            let Some(id) = p["response_id"].as_str() else {
                                continue;
                            };
                            let Some(date) = row["timestamp"]
                                .as_str()
                                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                                .map(|t| t.with_timezone(&Local).date_naive())
                            else {
                                continue;
                            };
                            if date < prev || date > now {
                                continue;
                            }
                            let usage = &p["usage"];
                            let (Some(input), Some(output)) = (
                                usage["input_tokens"].as_u64(),
                                usage["output_tokens"].as_u64(),
                            ) else {
                                continue;
                            };
                            let cached = usage["cached_input_tokens"].as_u64().unwrap_or(0);
                            if cached > input || input > 1 << 52 || output > 1 << 52 {
                                continue;
                            }
                            let mut amount = Amount {
                                tokens: input + output,
                                ..Default::default()
                            };
                            if let Some([a, b, c]) = models.get(turn).and_then(|s| price(s))
                                && usage["cache_write_input_tokens"]
                                    .as_u64()
                                    .unwrap_or_default()
                                    == 0
                            {
                                amount.usd = (a * (input - cached) as f64
                                    + b * cached as f64
                                    + c * output as f64)
                                    / 1e6;
                            } else {
                                amount.missing = amount.tokens;
                            }
                            let item = seen.entry(id.to_owned()).or_insert((date, amount));
                            if item.1.missing > 0 {
                                *item = (date, amount)
                            }
                        }
                        _ => {}
                    }
                }
                files.insert(
                    path,
                    Summary {
                        modified,
                        len,
                        records: seen,
                    },
                );
            }
        }
        self.files = files;
        let mut merged = HashMap::new();
        for summary in self.files.values() {
            for (id, record) in &summary.records {
                let item = merged.entry(id).or_insert(*record);
                if item.1.missing > 0 {
                    *item = *record;
                }
            }
        }
        let mut days: BTreeMap<NaiveDate, Amount> = BTreeMap::new();
        for (date, amount) in merged.into_values() {
            days.entry(date).or_default().add(amount);
        }
        Ok(History::from_days(days, now))
    }
}
impl History {
    fn from_days(days: BTreeMap<NaiveDate, Amount>, now: NaiveDate) -> Self {
        let first = now.with_day(1).unwrap();
        let last = first - Days::new(1);
        let prev = last.with_day(1).unwrap();
        let periods = [
            ("이번 달", first, now),
            ("지난달", prev, last),
            ("최근 7일", now - Days::new(6), now),
            ("최근 30일", now - Days::new(29), now),
        ]
        .map(|(label, from, through)| {
            let mut total = Amount::default();
            for (_, v) in days.range(from..=through) {
                total.add(*v);
            }
            Period {
                label,
                from,
                through,
                total,
            }
        });
        Self { periods, days }
    }
    pub fn fixture() -> Self {
        let now = Local::now().date_naive();
        Self::from_days(
            BTreeMap::from([(
                now,
                Amount {
                    tokens: 1000000,
                    usd: 2.,
                    missing: 0,
                },
            )]),
            now,
        )
    }
}
#[cfg(test)]
#[test]
fn deduplicates_and_prices() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("sessions");
    fs::create_dir(&dir)?;
    let now = Local::now();
    let usage = serde_json::json!({"type":"token_usage_record","timestamp":now.to_rfc3339(),"payload":{"response_id":"a","turn_id":"t","usage":{"input_tokens":1000000,"cached_input_tokens":500000,"output_tokens":100}}});
    let rows = format!(
        "{}\n{}\n{usage}\n{usage}\n",
        serde_json::json!({"type":"session_meta","payload":{"model_provider":"openai"}}),
        serde_json::json!({"type":"turn_context","payload":{"turn_id":"t","model":"gpt-6.2-sol"}})
    );
    fs::write(dir.join("rollout-a.jsonl"), rows)?;
    let mut cache = Cache::default();
    let history = cache.collect(tmp.path(), now.date_naive())?;
    let warm = cache.collect(tmp.path(), now.date_naive())?;
    assert_eq!(
        warm.periods[0].total.tokens,
        history.periods[0].total.tokens
    );
    fs::write(dir.join("rollout-a.jsonl"), "")?;
    assert_eq!(
        cache.collect(tmp.path(), now.date_naive())?.periods[0]
            .total
            .tokens,
        0
    );
    assert_eq!(history.periods[0].total.tokens, 1000100);
    assert_eq!(history.periods[0].total.estimate(), "$1.05");
    assert_eq!(number(1000100), "1,000,100");
    assert_eq!(history.periods[1].total.estimate(), "기록 없음");
    Ok(())
}
