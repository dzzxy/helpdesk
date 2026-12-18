use crate::{model::{Request, Result}, win, worker};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, os::windows::process::CommandExt, path::Path, process::{Command, Stdio}, time::{Duration, Instant}};
use windows::{
    Win32::{
        Foundation::{VARIANT_FALSE, VARIANT_TRUE},
        System::{Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize}, UpdateAgent::*},
    },
    core::{BSTR, Interface},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub const CHECK: &str = "windows-update-check";
pub const OPTIONAL: &str = "windows-update-optional";
pub const INSTALL: &str = "windows-update-install";

pub fn matches(operation: &str) -> bool { matches!(operation, CHECK | OPTIONAL | INSTALL) }

fn selection_query(id: &str, revision: &str) -> Result<String> {
    let guid = id.len() == 36 && id.bytes().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) { byte == b'-' } else { byte.is_ascii_hexdigit() }
    });
    let revision = revision.parse::<i32>().ok().filter(|number| *number > 0);
    let Some(revision) = revision.filter(|_| guid) else { return Err("更新 ID 或版本号无效，请重新扫描。".into()); };
    Ok(format!("UpdateID='{id}' and RevisionNumber={revision} and IsInstalled=0 and IsHidden=0"))
}

pub fn validate_selection(request: &Request) -> Result<()> {
    selection_query(&request.key, &request.value)?;
    if !request.sha256.is_empty() && (request.sha256.len() != 64 || !request.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())) {
        return Err("更新许可标识无效，请重新扫描。".into());
    }
    Ok(())
}

fn criteria(operation: &str) -> Result<&'static str> {
    match operation {
        CHECK => Ok("IsInstalled=0 and IsHidden=0 and BrowseOnly=0"),
        OPTIONAL => Ok("IsInstalled=0 and IsHidden=0 and BrowseOnly=1"),
        _ => Err("未知的 Windows 更新检查类型。".into()),
    }
}

fn label(operation: &str) -> &str {
    if operation == OPTIONAL { "可选更新" } else { "普通更新" }
}

fn wua<T>(step: &str, result: windows::core::Result<T>) -> Result<T> {
    result.map_err(|error| format!("{step}失败（0x{:08X}）{}", error.code().0 as u32, error.message()))
}

fn with_searcher<T>(action: impl FnOnce(&IUpdateSession, &IUpdateSearcher) -> Result<T>) -> Result<T> {
    struct Com;
    impl Drop for Com { fn drop(&mut self) { unsafe { CoUninitialize(); } } }
    unsafe {
        wua("初始化 Windows Update", CoInitializeEx(None, COINIT_MULTITHREADED).ok())?;
        let _com = Com;
        let session: IUpdateSession = wua("打开 Windows Update 会话", CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER))?;
        wua("设置检查会话", session.SetClientApplicationID(&BSTR::from("CorpInstaller")))?;
        let searcher = wua("创建 Windows Update 搜索器", session.CreateUpdateSearcher())?;
        wua("启用联机检查", searcher.SetOnline(VARIANT_TRUE))?;
        action(&session, &searcher)
    }
}

pub fn license_hash(text: &str) -> String { format!("{:x}", Sha256::digest(text.as_bytes())) }

fn scan(operation: &str) -> Result<Value> {
    let query = criteria(operation)?;
    with_searcher(|_, searcher| unsafe {
        let result = wua("检查 Windows 更新", searcher.Search(&BSTR::from(query)))?;
        let code = wua("读取 Windows Update 检查状态", result.ResultCode())?.0;

        let mut warnings = Vec::new();
        let collect_warnings = (|| -> Result<()> {
            let collection = wua("读取 Windows Update 警告", result.Warnings())?;
            for index in 0..wua("读取警告数量", collection.Count())? {
                let warning = wua("读取检查警告", collection.get_Item(index))?;
                let code = wua("读取警告代码", warning.HResult())? as u32;
                let message = warning.Message().map(|value| value.to_string()).unwrap_or_default();
                warnings.push(format!("0x{code:08X} {message}").trim_end().to_owned());
            }
            Ok(())
        })();
        if let Err(error) = collect_warnings { warnings.push(error); }

        let mut updates = Vec::new();
        if code == orcSucceeded.0 || code == orcSucceededWithErrors.0 {
            let collection = wua("读取更新列表", result.Updates())?;
            for index in 0..wua("读取更新数量", collection.Count())? {
                let entry = (|| -> Result<Value> {
                    let update = wua("读取更新项", collection.get_Item(index))?;
                    let title = wua("读取更新名称", update.Title())?.to_string();
                    let kind = match wua("读取更新类型", update.Type())?.0 {
                        1 => "软件",
                        2 => "驱动程序",
                        _ => "其他",
                    };
                    let ids = (|| -> Result<Vec<String>> {
                        let kb = wua("读取更新 KB 编号", update.KBArticleIDs())?;
                        (0..wua("读取 KB 编号数量", kb.Count())?).map(|index| {
                            wua("读取 KB 编号", kb.get_Item(index)).map(|id| format!("KB{id}"))
                        }).collect()
                    })().unwrap_or_else(|error| {
                        warnings.push(format!("{title}：{error}"));
                        Vec::new()
                    });
                    let identity = wua("读取更新标识", update.Identity())?;
                    let id = wua("读取更新 ID", identity.UpdateID())?.to_string();
                    let revision = wua("读取更新版本", identity.RevisionNumber())?;
                    let accepted = wua("读取更新许可状态", update.EulaAccepted())? == VARIANT_TRUE;
                    let license = if accepted { None } else { Some(wua("读取更新许可", update.EulaText())?.to_string()) };
                    Ok(json!({"title":title,"kind":kind,"kb":ids.join(", "),"updateId":id,"revision":revision,"eula":license}))
                })();
                match entry {
                    Ok(update) => updates.push(update),
                    Err(error) => warnings.push(error),
                }
            }
        }
        Ok(receipt(operation, code, updates, warnings))
    })
}

fn result_error(step: &str, status: i32, hresult: i32) -> String {
    format!("{step}返回 WUA 状态 {status}，错误码 0x{:08X}。", hresult as u32)
}

fn install(request: &Request, manifest: &Path) -> Result<Value> {
    validate_selection(request)?;
    let query = selection_query(&request.key, &request.value)?;
    let cancel = manifest.with_file_name("cancel.signal");
    worker::write_stage(request, manifest, "核对中", "正在确认所选更新是否仍可安装");
    with_searcher(|session, searcher| unsafe {
        let result = wua("重新确认所选更新", searcher.Search(&BSTR::from(query)))?;
        let code = wua("读取检查状态", result.ResultCode())?.0;
        if code != orcSucceeded.0 {
            let warning = result.Warnings().ok().and_then(|items| items.get_Item(0).ok());
            return Err(warning.and_then(|item| item.HResult().ok())
                .map_or_else(|| format!("重新检查失败（WUA 状态 {code}）。"), |code_hex| result_error("重新检查", code, code_hex)));
        }
        let updates = wua("读取所选更新", result.Updates())?;
        if wua("核对更新数量", updates.Count())? != 1 {
            return Err("所选版本已安装、已替代或不再可用，请重新检查更新。".into());
        }
        let update = wua("读取所选更新", updates.get_Item(0))?;
        let identity = wua("核对更新标识", update.Identity())?;
        let id = wua("核对更新 ID", identity.UpdateID())?.to_string();
        let revision = wua("核对更新版本", identity.RevisionNumber())?;
        if !id.eq_ignore_ascii_case(&request.key) || request.value.parse::<i32>() != Ok(revision) {
            return Err("目标机返回的更新标识与选择不匹配，请重新检查。".into());
        }
        let title = wua("读取更新名称", update.Title())?.to_string();
        let behavior = wua("读取安装交互要求", update.InstallationBehavior())?;
        if wua("检查安装交互要求", behavior.CanRequestUserInput())? == VARIANT_TRUE {
            return Err("该更新可能需要目标机用户交互，无法后台安装。".into());
        }
        let installer = wua("创建更新安装器", session.CreateUpdateInstaller())?;
        if wua("检查 Windows Update 是否正在安装", installer.IsBusy())? == VARIANT_TRUE {
            return Err("目标机已有 Windows 更新安装任务，请稍后重试。".into());
        }
        if wua("检查是否需要先重启", installer.RebootRequiredBeforeInstallation())? == VARIANT_TRUE {
            return Err("目标机已有待完成的重启，重启后请重新检查更新。".into());
        }
        let quiet: IUpdateInstaller2 = wua("打开后台安装接口", installer.cast())?;
        wua("启用后台安装", quiet.SetForceQuiet(VARIANT_TRUE))?;
        wua("关闭安装源提示", installer.SetAllowSourcePrompts(VARIANT_FALSE))?;
        let selection: IUpdateCollection = wua("创建所选更新列表", CoCreateInstance(&UpdateCollection, None, CLSCTX_INPROC_SERVER))?;
        wua("加入所选更新", selection.Add(&update))?;
        if cancel.exists() { return Ok(json!({"state":"Cancelled","message":"已在下载前取消。"})); }
        if wua("核对许可接受状态", update.EulaAccepted())? != VARIANT_TRUE {
            let license = wua("读取安装许可", update.EulaText())?.to_string();
            if license.trim().is_empty() || license_hash(&license) != request.sha256 {
                return Err("所选更新需要确认当前许可，请重新检查并阅读许可后再安装。".into());
            }
            wua("接受所选更新许可", update.AcceptEula())?;
        }
        if wua("检查更新下载状态", update.IsDownloaded())? != VARIANT_TRUE {
            let downloader = wua("创建更新下载器", session.CreateUpdateDownloader())?;
            wua("设置下载项", downloader.SetUpdates(&selection))?;
            worker::write_stage(request, manifest, "下载中", "Windows Update 正在下载所选更新");
            let result = wua("下载所选更新", downloader.Download())?;
            let item = wua("读取所选更新下载结果", result.GetUpdateResult(0))?;
            let status = wua("读取下载状态", item.ResultCode())?.0;
            let hresult = wua("读取下载错误码", item.HResult())?;
            if status != orcSucceeded.0 || hresult < 0 {
                return Err(result_error("下载所选更新", status, hresult));
            }
        }
        if cancel.exists() { return Ok(json!({"state":"Cancelled","message":"已在安装前取消。"})); }
        wua("设置安装项", installer.SetUpdates(&selection))?;
        worker::write_stage(request, manifest, "安装中", "Windows Update 正在安装所选更新");
        let result = wua("安装所选更新", installer.Install())?;
        let checked = (|| -> Result<Value> {
            let item = wua("读取所选更新安装结果", result.GetUpdateResult(0))?;
            let status = wua("读取安装状态", item.ResultCode())?.0;
            let hresult = wua("读取安装错误码", item.HResult())?;
            let reboot = wua("读取重启状态", result.RebootRequired())? == VARIANT_TRUE
                || wua("读取更新重启状态", item.RebootRequired())? == VARIANT_TRUE;
            Ok(installation_receipt(&title, status, hresult, reboot))
        })();
        Ok(checked.unwrap_or_else(|error| json!({"state":"Unconfirmed","message":error})))
    })
}

fn installation_receipt(title: &str, code: i32, hresult: i32, reboot: bool) -> Value {
    let state = match code {
        2 if hresult >= 0 => "Succeeded",
        3 => "PartialSuccess",
        5 => "Cancelled",
        _ => "Failed",
    };
    let mut message = if state == "Succeeded" { format!("已安装 {title}。") } else { result_error("安装所选更新", code, hresult) };
    if reboot { message.push_str("需要重启。"); }
    json!({"state":state,"message":message,"title":title,"resultCode":code,"hresult":format!("0x{:08X}", hresult as u32),"rebootRequired":reboot})
}
fn receipt(operation: &str, code: i32, updates: Vec<Value>, warnings: Vec<String>) -> Value {
    let state = match code {
        2 if warnings.is_empty() => "Succeeded",
        2 | 3 => "PartialSuccess",
        5 => "Cancelled",
        _ => "Failed",
    };
    let mut message = match state {
        "Succeeded" if updates.is_empty() => format!("目前没有可用的{}。", label(operation)),
        "Succeeded" => format!("找到 {} 项{}。", updates.len(), label(operation)),
        "PartialSuccess" => format!("检查不完整，已返回 {} 项{}（WUA 状态 {code}）。", updates.len(), label(operation)),
        "Cancelled" => format!("Windows Update 已中止检查（WUA 状态 {code}）。"),
        _ => format!("Windows Update 检查失败（WUA 状态 {code}）。"),
    };
    if let Some(warning) = warnings.first() { message.push_str(&format!(" {warning}")); }
    json!({"state":state,"message":message,"resultCode":code,"warnings":warnings,"updates":updates,"scope":label(operation)})
}

pub fn child(manifest: &Path) -> Result<()> {
    let request = worker::read_request(manifest)?;
    let result = if request.operation == INSTALL { install(&request, manifest) } else {
        if matches!(request.operation.as_str(), CHECK | OPTIONAL) {
            worker::write_stage(&request, manifest, "检查中", "正在从目标机的更新源检查可用更新");
        }
        scan(&request.operation)
    };
    worker::write_result(&manifest.with_file_name("update-result.json"), &request.id, result)
}

pub fn run(request: &Request, manifest: &Path) -> Result<Value> {
    request.validate()?;
    let cancel = manifest.with_file_name("cancel.signal");
    if cancel.exists() { return Err("Windows 更新检查已取消。".into()); }
    let deadline = Instant::now() + Duration::from_secs(request.timeout as u64);
    let mut process = win::io(Command::new(win::current_exe()?).arg("--windows-update-scan").arg(manifest)
        .creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn())
        .map_err(|error| format!("无法启动 Windows 更新检查：{error}"))?;
    loop {
        match process.try_wait() {
            Ok(Some(status)) if status.success() => {
                let bytes = win::io(fs::read(manifest.with_file_name("update-result.json")))
                    .map_err(|error| format!("读取 Windows 更新检查回执失败：{error}"))?;
                return crate::remote::decode_result(&bytes, &request.id);
            }
            Ok(Some(status)) if request.operation == INSTALL => return Ok(json!({"state":"Unconfirmed","message":format!("更新进程异常退出（{status}），请重新检查实际安装状态。")})),
            Ok(Some(status)) => return Err(format!("Windows 更新检查进程异常退出：{status}。")),
            Ok(None) if !cancel.exists() && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            result => {
                let _ = process.kill();
                let _ = process.wait();
                if request.operation == INSTALL {
                    let reason = result.err().map_or_else(|| if cancel.exists() { "已请求取消".into() } else { "等待更新超时".into() }, |error| error.to_string());
                    return Ok(json!({"state":"Unconfirmed","message":format!("{reason}，请重新检查目标机的实际安装状态。")}));
                }
                if let Err(error) = result { return Err(format!("等待 Windows 更新检查失败：{error}")); }
                if cancel.exists() { return Ok(json!({"state":"Cancelled","message":"Windows 更新检查已取消。"})); }
                return Err("Windows 更新检查超时，未收到结果。".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_scopes_and_partial_errors_are_distinct_from_no_updates() {
        assert!(criteria(CHECK).unwrap().ends_with("BrowseOnly=0"));
        assert!(criteria(OPTIONAL).unwrap().ends_with("BrowseOnly=1"));
        let empty = receipt(OPTIONAL, 2, vec![], vec![]);
        assert_eq!(empty["state"], "Succeeded");
        assert!(empty["message"].as_str().unwrap().contains("没有可用"));
        let partial = receipt(CHECK, 3, vec![json!({"title":"KB update"})], vec!["0x80240022".into()]);
        assert_eq!(partial["state"], "PartialSuccess");
        assert_eq!(partial["updates"][0]["title"], "KB update");
        assert!(partial["message"].as_str().unwrap().contains("0x80240022"));
        assert_eq!(receipt(CHECK, 4, vec![], vec![])["state"], "Failed");
    }

    #[test]
    fn installation_is_pinned_to_exact_identity_and_reports_individual_failure() {
        let id = "11111111-2222-3333-4444-555555555555";
        assert!(selection_query(id, "12").unwrap().contains("RevisionNumber=12"));
        assert!(selection_query(id, "0 or IsInstalled=0").is_err());
        assert!(selection_query("untrusted id", "12").is_err());
        let failure = installation_receipt("test", 4, 0x8000_4002u32 as i32, false);
        assert_eq!(failure["state"], "Failed");
        assert!(failure["message"].as_str().unwrap().contains("0x80004002"));
        let installed = installation_receipt("test", 2, 0, true);
        assert_eq!(installed["state"], "Succeeded");
        assert_eq!(installed["rebootRequired"], true);
    }
}
