use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

pub fn key(root: &Path) -> String {
    format!("{:x}", Sha256::digest(root.to_string_lossy().as_bytes()))
}
pub fn manifest(dir: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.is_empty()
            && id.len() <= 100
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "첨부 목록 ID가 잘못되었습니다."
    );
    Ok(dir
        .join("attachments/native-references")
        .join(format!("{id}.json")))
}
pub fn migrate(path: &Path) -> Result<()> {
    let dir = path.parent().context("첨부 폴더 오류")?;
    let legacy = dir
        .parent()
        .context("첨부 경로 오류")?
        .join("references")
        .join(path.file_name().context("첨부 이름 오류")?);
    if !path.exists() && legacy.is_file() {
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        std::io::copy(&mut fs::File::open(legacy)?, tmp.as_file_mut())?;
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}
fn mime(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(&[255, 216, 255]) {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

pub fn stage(path: &Path, files: &[PathBuf]) -> Result<Vec<String>> {
    ensure!(
        !files.is_empty() && files.len() <= 20,
        "한 번에 1~20개 파일을 선택해 주세요."
    );
    let dir = path.parent().context("첨부 목록 경로 오류")?;
    fs::create_dir_all(dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    migrate(path)?;
    let mut db = match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => json!({"next":1,"files":{}}),
        Err(e) => return Err(e.into()),
    };
    let mut next = db["next"]
        .as_u64()
        .filter(|v| *v > 0 && *v < u64::MAX - 20)
        .context("첨부 목록 손상")?;
    ensure!(db["files"].is_object(), "첨부 목록 형식 오류");
    let mut total = 0;
    let mut refs = vec![];
    let mut staged = vec![];
    for file in files {
        let size = file.metadata()?.len();
        ensure!(
            file.is_file() && size <= 50 * 1024 * 1024,
            "일반 파일 하나당 최대 50MB까지 첨부할 수 있습니다."
        );
        total += size;
        ensure!(
            total <= 100 * 1024 * 1024,
            "한 번에 총 100MB까지 첨부할 수 있습니다."
        );
        let name = file
            .file_name()
            .and_then(|s| s.to_str())
            .context("파일 이름 오류")?;
        let folder = tempfile::Builder::new()
            .prefix("file-")
            .tempdir_in(dir.parent().unwrap())?;
        let target = folder.path().join(name);
        let data = fs::read(file)?;
        ensure!(
            data.len() as u64 == size,
            "첨부 도중 파일 크기가 변경되었습니다."
        );
        let image = mime(&data).is_some();
        ensure!(
            image
                || !matches!(
                    file.extension()
                        .and_then(|x| x.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "gif"
                ),
            "이미지를 읽을 수 없습니다."
        );
        fs::write(&target, &data)?;
        let reference = format!("[파일#{next}]");
        ensure!(
            db["files"].get(&reference).is_none(),
            "이미 사용 중인 첨부 번호입니다."
        );
        db["files"][&reference] = json!({"reference":reference,"name":name,"path":crate::git::cli_path(&target)?,"size":size,"digest":format!("{:x}",Sha256::digest(&data)),"kind":if image{"image"}else{"file"}});
        staged.push(folder);
        refs.push(reference);
        next += 1;
    }
    db["next"] = json!(next);
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(tmp.as_file_mut(), &db)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    for folder in staged {
        let _ = folder.keep();
    }
    Ok(refs)
}

pub fn history(path: &Path) -> Result<Vec<(String, String)>> {
    migrate(path)?;
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let db: Value = serde_json::from_slice(&data)?;
    let mut files = Vec::new();
    for (code, item) in db["files"].as_object().context("첨부 목록 형식 오류")? {
        let Some(n) = code
            .strip_prefix("[파일#")
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        if item["reference"] == code.as_str()
            && let Some(name) = item["name"].as_str()
        {
            files.push((n, code.clone(), name.to_owned()));
        }
    }
    files.sort_unstable_by_key(|f| std::cmp::Reverse(f.0));
    Ok(files
        .into_iter()
        .map(|(_, code, name)| (code, name))
        .collect())
}

pub fn clipboard(path: &Path) -> Result<String> {
    let image = arboard::Clipboard::new()?.get_image()?;
    ensure!(
        image.bytes.len() <= 100 * 1024 * 1024,
        "이미지가 너무 큽니다."
    );
    let tmp = tempfile::tempdir()?;
    let target = tmp.path().join("클립보드.png");
    let mut encoder = png::Encoder::new(
        fs::File::create(&target)?,
        image.width.try_into()?,
        image.height.try_into()?,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header()?.write_image_data(&image.bytes)?;
    Ok(stage(path, &[target])?.remove(0))
}

fn handle(path: &Path, request: &Value) -> Result<Value> {
    let params = &request["params"];
    match request["method"].as_str().unwrap_or("") {
        "initialize" => Ok(
            json!({"protocolVersion":params["protocolVersion"].as_str().unwrap_or("2024-11-05"),"capabilities":{"tools":{}},"serverInfo":{"name":"lite-ide-attachments","version":env!("CARGO_PKG_VERSION")}}),
        ),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(
            json!({"tools":[{"name":"resolve_attachment","description":"Read an attachment referenced inline as [파일#N]. Call for each reference. Returns the path and image content if applicable.","inputSchema":{"type":"object","properties":{"reference":{"type":"string"}},"required":["reference"],"additionalProperties":false}}]}),
        ),
        "tools/call" => {
            ensure!(
                params["name"] == "resolve_attachment",
                "지원하지 않는 첨부 도구입니다."
            );
            let code = params["arguments"]["reference"]
                .as_str()
                .context("첨부 번호가 필요합니다.")?;
            ensure!(
                code.strip_prefix("[파일#")
                    .and_then(|s| s.strip_suffix(']'))
                    .is_some_and(|s| s.parse::<u64>().is_ok()),
                "첨부 번호가 잘못되었습니다."
            );
            let db: Value = serde_json::from_slice(&fs::read(path)?)?;
            let item = &db["files"][code];
            ensure!(item["reference"] == code, "이 작업의 첨부가 아닙니다.");
            let root = path
                .parent()
                .and_then(Path::parent)
                .context("경로 오류")?
                .canonicalize()?;
            let target =
                Path::new(item["path"].as_str().context("첨부 경로 오류")?).canonicalize()?;
            ensure!(
                target.starts_with(&root)
                    && target.is_file()
                    && target.metadata()?.len() <= 50 * 1024 * 1024,
                "첨부 파일을 확인할 수 없습니다."
            );
            let data = fs::read(&target)?;
            ensure!(
                item["digest"] == format!("{:x}", Sha256::digest(&data)),
                "첨부 파일이 변경되었습니다."
            );
            let mut content = vec![json!({"type":"text","text":item.to_string()})];
            if let Some(kind) = mime(&data) {
                content.push(json!({"type":"image","mimeType":kind,"data":STANDARD.encode(data)}));
            }
            Ok(json!({"content":content}))
        }
        _ => bail!("지원하지 않는 MCP 요청입니다."),
    }
}
pub fn serve(path: PathBuf) -> Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(request) = serde_json::from_str::<Value>(&line?) else {
            continue;
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        let result = handle(&path, &request).unwrap_or_else(
            |e| json!({"isError":true,"content":[{"type":"text","text":e.to_string()}]}),
        );
        writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"result":result}))?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_failed_batch_keeps_numbering_and_names() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = manifest(dir.path(), "retry")?;
        let first = dir.path().join("첫 번째.txt");
        fs::write(&first, "파일")?;
        let second = dir.path().join("두 번째.txt");
        let batch = [first, second];
        assert!(stage(&path, &batch).is_err());
        assert!(history(&path)?.is_empty());
        fs::write(&batch[1], "복구")?;
        assert_eq!(stage(&path, &batch)?, ["[파일#1]", "[파일#2]"]);
        assert_eq!(
            history(&path)?,
            vec![
                ("[파일#2]".into(), "두 번째.txt".into()),
                ("[파일#1]".into(), "첫 번째.txt".into())
            ]
        );
        Ok(())
    }
    #[test]
    fn numbered_files_are_durable_and_scoped() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = manifest(dir.path(), "task")?;
        let file = dir.path().join("테스트.txt");
        fs::write(&file, "원본")?;
        assert_eq!(stage(&path, std::slice::from_ref(&file))?, ["[파일#1]"]);
        fs::write(&file, "수정")?;
        assert_eq!(stage(&path, &[file])?, ["[파일#2]"]);
        let req = json!({"method":"tools/call","params":{"name":"resolve_attachment","arguments":{"reference":"[파일#1]"}}});
        let response = handle(&path, &req)?;
        let entry: Value = serde_json::from_str(response["content"][0]["text"].as_str().unwrap())?;
        assert_eq!(fs::read_to_string(entry["path"].as_str().unwrap())?, "원본");
        assert!(handle(&manifest(dir.path(), "other")?, &req).is_err());
        assert!(manifest(dir.path(), "../other").is_err());
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn preserves_legacy_references_and_rejects_tampering() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = manifest(tmp.path(), "one")?;
    let prior = tmp.path().join("attachments/references/one.json");
    fs::create_dir_all(prior.parent().unwrap())?;
    let file = tmp.path().join("a.txt");
    fs::write(&file, "read")?;
    stage(&prior, std::slice::from_ref(&file))?;
    let original = fs::read(&prior)?;
    assert_eq!(stage(&path, &[file])?, ["[파일#2]"]);
    assert_eq!(fs::read(&prior)?, original);
    let req = json!({"method":"tools/call","params":{"name":"resolve_attachment","arguments":{"reference":"[파일#1]"}}});
    let res = handle(&path, &req)?;
    let data: Value = serde_json::from_str(res["content"][0]["text"].as_str().unwrap())?;
    fs::write(data["path"].as_str().unwrap(), "changed")?;
    assert!(handle(&path, &req).is_err());
    Ok(())
}
