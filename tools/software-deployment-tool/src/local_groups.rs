use crate::{model::{Request, Result}, win::{self, wide}};
use serde_json::{json, Value};
use std::{ptr::null_mut, sync::atomic::{AtomicBool, Ordering}};
use windows_sys::Win32::{Foundation::*, NetworkManagement::NetManagement::*, Security::{*, Authorization::ConvertSidToStringSidW}};

pub const PAGE: i32 = 16;
pub const CHECK: &str = "local-groups-check";
pub const ADD: &str = "local-groups-add";
const GROUPS: [(&str, u32); 2] = [("Users", 545), ("Administrators", 544)];

pub fn validate(request: &Request) -> Result<()> {
    let account = request.key.trim();
    let qualified = account.split_once('\\').or_else(|| account.split_once('@'));
    if account.len() > 512 || account.chars().any(char::is_control) || !qualified.is_some_and(|(first, last)| {
        !first.is_empty() && !last.is_empty() && !first.contains(['\\', '@']) && !last.contains(['\\', '@'])
    }) {
        return Err("请输入 域\\账号、电脑名\\账号 或 账号@域。".into());
    }
    if request.operation == ADD && (!matches!(request.value.as_str(), "users" | "admins" | "both") || !request.sha256.starts_with("S-1-")) {
        return Err("请先检查名称并选择要加入的本地组。".into());
    }
    Ok(())
}

fn error(label: &str, code: u32) -> String {
    format!("{label}（{code}）：{}", std::io::Error::from_raw_os_error(code as i32))
}

struct NetBuffer(*mut u8);
impl Drop for NetBuffer {
    fn drop(&mut self) { if !self.0.is_null() { unsafe { NetApiBufferFree(self.0.cast()); } } }
}

fn sid_text(sid: PSID) -> Result<String> {
    unsafe {
        let mut text = null_mut();
        win::check(ConvertSidToStringSidW(sid, &mut text), "读取 SID 失败")?;
        let value = win::string(text);
        LocalFree(text.cast());
        Ok(value)
    }
}

fn name_from_sid(server: &[u16], sid: PSID) -> Result<(String, String)> {
    let mut name = [0u16; 512];
    let mut domain = [0u16; 512];
    let (mut name_len, mut domain_len, mut kind) = (512, 512, 0);
    unsafe {
        win::check(LookupAccountSidW(server.as_ptr(), sid, name.as_mut_ptr(), &mut name_len,
            domain.as_mut_ptr(), &mut domain_len, &mut kind), "解析 SID 名称失败")?;
        Ok((win::string(domain.as_ptr()), win::string(name.as_ptr())))
    }
}

fn lookup(server: &[u16], name: &str) -> Result<[u32; 17]> {
    let mut sid = [0u32; 17];
    let mut domain = [0u16; 512];
    let (mut sid_len, mut domain_len, mut kind) = (68, 512, 0);
    unsafe {
        win::check(LookupAccountNameW(server.as_ptr(), wide(name).as_ptr(), sid.as_mut_ptr().cast(),
            &mut sid_len, domain.as_mut_ptr(), &mut domain_len, &mut kind), "目标电脑无法解析这个账号")?;
    }
    if kind != SidTypeUser { return Err("请选择已有的用户账号。".into()); }
    Ok(sid)
}

fn members(server: &[u16], group: &[u16], sid: PSID) -> Result<(bool, Vec<String>)> {
    let mut names = Vec::new();
    let mut present = false;
    let mut resume = 0;
    loop {
        let (mut read, mut total) = (0, 0);
        let mut buffer = NetBuffer(null_mut());
        let old = resume;
        let status = unsafe {
            NetLocalGroupGetMembers(server.as_ptr(), group.as_ptr(), 2, &mut buffer.0, 64 * 1024,
                &mut read, &mut total, &mut resume)
        };
        if status != ERROR_SUCCESS && status != ERROR_MORE_DATA { return Err(error("查询本地组成员失败", status)); }
        if read != 0 {
            if buffer.0.is_null() { return Err("目标返回了无效的组成员数据。".into()); }
            let entries = unsafe { std::slice::from_raw_parts(buffer.0.cast::<LOCALGROUP_MEMBERS_INFO_2>(), read as usize) };
            for item in entries {
                if !item.lgrmi2_sid.is_null() {
                    present |= unsafe { EqualSid(sid, item.lgrmi2_sid) } != 0;
                }
                if names.len() < 500 {
                    let name = unsafe { win::string(item.lgrmi2_domainandname) };
                    names.push(if name.is_empty() && !item.lgrmi2_sid.is_null() {
                        sid_text(item.lgrmi2_sid)?
                    } else { name });
                }
            }
        }
        if status == ERROR_SUCCESS { return Ok((present, names)); }
        if resume == old { return Err("目标组的成员列表未能完整读取。".into()); }
    }
}

pub fn run(computer: &str, request: &Request, cancelled: &AtomicBool) -> Result<Value> {
    validate(request)?;
    let server = wide(&format!("\\\\{computer}"));
    let mut info = NetBuffer(null_mut());
    let status = unsafe { NetServerGetInfo(server.as_ptr(), 101, &mut info.0) };
    if status != ERROR_SUCCESS { return Err(error("无法确认目标电脑类型", status)); }
    if info.0.is_null() { return Err("目标未返回电脑类型。".into()); }
    let flags = unsafe { (*info.0.cast::<SERVER_INFO_101>()).sv101_type };
    if flags & (SV_TYPE_DOMAIN_CTRL | SV_TYPE_DOMAIN_BAKCTRL) != 0 {
        return Err("此功能只管理成员服务器和工作站的本地组。".into());
    }

    let mut sid = lookup(&server, &request.key)?;
    let sid = sid.as_mut_ptr().cast();
    let id = sid_text(sid)?;
    let (domain, name) = name_from_sid(&server, sid)?;
    let account = if domain.is_empty() { name } else { format!("{domain}\\{name}") };
    let writing = request.operation == ADD;
    if writing && request.sha256 != id { return Err("账号 SID 已变化，请重新检查名称。".into()); }
    let mut rows = Vec::new();
    for (index, (label, rid)) in GROUPS.into_iter().enumerate() {
        if writing && !matches!((request.value.as_str(), index), ("both", _) | ("users", 0) | ("admins", 1)) { continue; }
        let result = (|| -> Result<Value> {
            if cancelled.load(Ordering::Relaxed) { return Err("此组已取消。".into()); }
            let mut alias = [0u32; 17];
            let mut size = 68;
            win::check(unsafe { CreateWellKnownSid(if rid == 544 { WinBuiltinAdministratorsSid } else { WinBuiltinUsersSid },
                null_mut(), alias.as_mut_ptr().cast(), &mut size) }, "构造本地组 SID 失败")?;
            let (_, group) = name_from_sid(&server, alias.as_mut_ptr().cast())?;
            let group = wide(&group);
            let (present, names) = members(&server, &group, sid)?;
            if !writing || present {
                return Ok(json!({"group":label,"members":names,"ok":true,"status":if present {"已是成员"} else {"尚未加入"}}));
            }
            if cancelled.load(Ordering::Relaxed) { return Err("此组已取消。".into()); }
            let member = LOCALGROUP_MEMBERS_INFO_0 { lgrmi0_sid:sid };
            let status = unsafe { NetLocalGroupAddMembers(server.as_ptr(), group.as_ptr(), 0, (&member as *const LOCALGROUP_MEMBERS_INFO_0).cast(), 1) };
            if status != ERROR_SUCCESS && status != ERROR_MEMBER_IN_ALIAS { return Err(error("添加成员失败", status)); }
            match members(&server, &group, sid) {
                Ok((true, names)) => Ok(json!({"group":label,"members":names,"ok":true,"status":if status == ERROR_SUCCESS {"已添加并回读验证"} else {"已是成员"}})),
                _ => Ok(json!({"group":label,"ok":false,"unconfirmed":true,
                    "status":"请求已提交，但回读未确认，请重新检查名称。"})),
            }
        })();
        rows.push(result.unwrap_or_else(|reason| json!({"group":label,"ok":false,"status":reason})));
    }
    let succeeded = rows.iter().filter(|row| row["ok"] == true).count();
    let status = if succeeded == rows.len() { "Succeeded" }
        else if succeeded != 0 { "PartialSuccess" }
        else if rows.iter().any(|row| row["unconfirmed"] == true) { "Unconfirmed" }
        else if cancelled.load(Ordering::Relaxed) { "Cancelled" }
        else { "Failed" };
    let summary = rows.iter().filter_map(|row| Some(format!("{} · {}", row["group"].as_str()?, row["status"].as_str()?))).collect::<Vec<_>>().join("；");
    Ok(json!({"state":status,"message":format!("{account} · {summary}"),"input":request.key,
        "identity":account,"sid":id,"operator":request.account,"groups":rows}))
}

pub fn display(receipt: &Value) -> String {
    let Some(groups) = receipt["groups"].as_array() else { return String::new(); };
    let mut lines = vec![format!("已解析账号  {}", receipt["identity"].as_str().unwrap_or_default())];
    if let Some(input) = receipt["input"].as_str().filter(|input| input.contains('@')) {
        lines.push(format!("输入的域账号  {input}"));
    }
    lines.push(format!("SID  {}", receipt["sid"].as_str().unwrap_or_default()));
    for group in groups {
        lines.push(String::new());
        lines.push(format!("{} · {}", group["group"].as_str().unwrap_or_default(), group["status"].as_str().unwrap_or_default()));
        if let Some(names) = group["members"].as_array() {
            lines.extend(names.iter().filter_map(Value::as_str).map(str::to_owned));
            if names.len() == 500 { lines.push("列表最多显示 500 位成员。".into()); }
        }
    }
    lines.join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_a_qualified_account_and_a_checked_sid_for_writes() {
        let mut request = Request { operation: CHECK.into(), key: "person@example.test".into(), ..Default::default() };
        assert!(validate(&request).is_ok());
        request.key = "person".into();
        assert!(validate(&request).is_err());
        request.key = "EXAMPLE\\person".into();
        request.operation = ADD.into();
        request.value = "both".into();
        assert!(validate(&request).is_err());
        request.sha256 = "S-1-5-21-1-2-3-4".into();
        assert!(validate(&request).is_ok());
    }
}
