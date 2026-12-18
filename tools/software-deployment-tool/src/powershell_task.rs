use crate::{model::{Credentials, Request, Result}, repair};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path, process::Command, sync::atomic::AtomicBool, time::Duration};
use zeroize::Zeroizing;

pub(crate) const OPERATION: &str = "powershell-script";
const MAX_SCRIPT: u64 = 256 * 1024;

pub(crate) fn script_digest(path: &str) -> Result<String> {
    let (_, digest) = read_script(path)?;
    Ok(digest)
}

fn read_script(path: &str) -> Result<(String, String)> {
    if !Path::new(path).extension().and_then(|item| item.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("ps1")) {
        return Err("请选择 .ps1 脚本。".into());
    }
    let mut bytes = Vec::new();
    File::open(path).and_then(|file| file.take(MAX_SCRIPT + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("无法读取 PowerShell 脚本：{error}"))?;
    if bytes.len() as u64 > MAX_SCRIPT {
        return Err("脚本最大支持 256 KiB。".into());
    }
    let hash = format!("{:x}", Sha256::digest(&bytes));
    let text = String::from_utf8(bytes).map_err(|_| "请将脚本保存为 UTF-8。")?;
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() || text.contains('\0') {
        return Err("PowerShell 脚本为空或包含无效字符。".into());
    }
    Ok((text.into(), hash))
}

pub(crate) fn validate_target(host: &str) -> Result<()> {
    if !host.contains('.') || host.parse::<std::net::IpAddr>().is_ok() {
        return Err("WinRM 5985 使用 Kerberos，请填写目标机的完整域名。".into());
    }
    Ok(())
}

pub(crate) fn execute(host: &str, credentials: &Credentials, request: &Request, cancel: &AtomicBool) -> Result<Value> {
    validate_target(host)?;
    let (script, digest) = read_script(&request.source)?;
    if request.sha256 != digest {
        return Err("脚本自确认后已变化，请重新选择并确认。".into());
    }
    let input = Zeroizing::new(serde_json::to_vec(&json!({
        "host": host, "account": credentials.account, "password": credentials.password, "script": script,
        "timeout": request.timeout
    })).map_err(|error| error.to_string())?);
    let mut command = Command::new(repair::powershell());
    command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand",
        &repair::encoded(include_str!("powershell_task.ps1"))]);
    let output = repair::output(command, Some(input), Duration::from_secs(request.timeout.into()), cancel)?;
    serde_json::from_str(&output).map_err(|_| "PowerShell 未返回有效任务结果。远端执行状态未知。".into())
}

pub(crate) fn display(receipt: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(code) = receipt["exitCode"].as_i64() {
        lines.push(format!("退出码 {code}"));
    }
    for (name, label) in [("output", "输出"), ("errorOutput", "错误输出"), ("error", "调用失败"), ("errorId", "错误标识")] {
        if let Some(text) = receipt[name].as_str().filter(|text| !text.trim().is_empty()) {
            lines.push(format!("{label}\r\n{}", text.trim_end()));
        }
    }
    if receipt["truncated"] == true { lines.push("输出已截断。".into()); }
    lines.join("\r\n\r\n")
}
