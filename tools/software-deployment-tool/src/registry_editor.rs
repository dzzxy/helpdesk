use crate::{model::{Request, Result}, win::{self, wide}};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{Foundation::*, System::Registry::*};

use windows_sys::Win32::{
    Security::{Authorization::*, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_DACL_PROTECTED},
    Storage::FileSystem::{READ_CONTROL, WRITE_DAC, WRITE_OWNER},
};

pub const PERMISSIONS: &str = "registry-editor-permissions";
pub const WRITE_PERMISSIONS: &str = "registry-editor-write-permissions";
const SECURITY_INFORMATION: u32 = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;

pub fn editable_permissions(path: &str) -> bool {
    let Some((root, rest)) = split_path(path) else { return false; };
    let Some((first, subkey)) = rest.split_once('\\') else { return false; };
    !subkey.is_empty() && match root {
        "HKEY_LOCAL_MACHINE" => first.eq_ignore_ascii_case("SOFTWARE"),
        "HKEY_USERS" => first.starts_with("S-1-"),
        _ => false,
    }
}

pub fn validate_permission_edit(request: &Request) -> Result<()> {
    validate_path(&request.key, request.registry_view)?;
    if !editable_permissions(&request.key) {
        return Err("权限修改适用于 HKLM\\SOFTWARE 和 HKU\\SID 下的子项。".into());
    }
    if request.registry_edit.expected.len() != 64 || !request.registry_edit.expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("请重新读取该注册表项的权限。".into());
    }
    if request.value.len() > 30_000 || request.value.contains('\0') {
        return Err("SDDL 长度超限或包含无效字符。".into());
    }
    parse_permissions(request.value.trim()).map(|_| ())
}

pub const ROOTS: [&str; 5] = [
    "HKEY_CLASSES_ROOT", "HKEY_CURRENT_USER", "HKEY_LOCAL_MACHINE", "HKEY_USERS", "HKEY_CURRENT_CONFIG",
];
const ALIASES: [&str; 5] = ["HKCR", "HKCU", "HKLM", "HKU", "HKCC"];
const MAX_VALUE: u32 = 32_768;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Edit {
    pub name: String,
    pub kind: u32,
    pub expected: String,
}

pub fn validate_path(path: &str, view: u32) -> Result<()> {
    if split_path(path).is_none() || path.contains('\0') || !matches!(view, 32 | 64) {
        return Err("请指定有效的注册表根项和 32 位或 64 位视图。".into());
    }
    Ok(())
}

fn split_path(path: &str) -> Option<(&'static str, &str)> {
    let path = path.trim().trim_end_matches('\\');
    let (prefix, rest) = path.split_once('\\').unwrap_or((path, ""));
    let path = if prefix.eq_ignore_ascii_case("Computer") || prefix == "计算机" { rest } else { path };
    let (name, rest) = path.split_once('\\').unwrap_or((path, ""));
    let index = ROOTS.iter().zip(ALIASES).position(|(root, alias)| {
        name.eq_ignore_ascii_case(root) || name.eq_ignore_ascii_case(alias)
    })?;
    Some((ROOTS[index], rest))
}

pub fn canonical_path(path: &str) -> Option<String> {
    let (root, rest) = split_path(path)?;
    Some(if rest.is_empty() { root.into() } else { format!("{root}\\{rest}") })
}

pub fn current_user_path(path: &str) -> bool {
    split_path(path).is_some_and(|(root, _)| root == "HKEY_CURRENT_USER")
}

pub fn type_name(kind: u32) -> &'static str {
    match kind {
        REG_SZ => "REG_SZ",
        REG_EXPAND_SZ => "REG_EXPAND_SZ",
        REG_MULTI_SZ => "REG_MULTI_SZ",
        REG_DWORD => "REG_DWORD",
        REG_QWORD => "REG_QWORD",
        REG_BINARY => "REG_BINARY",
        REG_NONE => "REG_NONE",
        _ => "其他类型",
    }
}

fn number(value: &str) -> Result<u64> {
    let value = value.trim();
    let parsed = if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16)
    } else {
        value.parse()
    };
    parsed.map_err(|_| "请输入有效的十进制或 0x 十六进制整数。".into())
}

fn encode(kind: u32, text: &str) -> Result<Vec<u8>> {
    let bytes = match kind {
        REG_SZ | REG_EXPAND_SZ if !text.contains('\0') => wide(text).into_iter().flat_map(u16::to_le_bytes).collect(),
        REG_DWORD => u32::try_from(number(text)?).map_err(|_| "数据超出 DWORD 范围。")?.to_le_bytes().to_vec(),
        REG_QWORD => number(text)?.to_le_bytes().to_vec(),
        REG_BINARY => {
            let hex: Vec<_> = text.bytes().filter(|byte| !byte.is_ascii_whitespace()).collect();
            if hex.len() % 2 != 0 || !hex.iter().all(u8::is_ascii_hexdigit) {
                return Err("请输入十六进制字节，例如 01 FF A0。".into());
            }
            hex.chunks_exact(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
        }
        REG_MULTI_SZ => {
            let values: Vec<String> = serde_json::from_str(text).map_err(|_| "请输入 JSON 字符串列表，例如 [\"第一行\",\"第二行\"]。")?;
            if values.iter().any(|value| value.is_empty() || value.contains('\0')) {
                return Err("多字符串值不能包含空字符串或 NUL。".into());
            }
            let mut units = Vec::new();
            for value in &values { units.extend(wide(value)); }
            if values.is_empty() { units.push(0); }
            units.push(0);
            units.into_iter().flat_map(u16::to_le_bytes).collect()
        }
        _ => return Err("此值类型或数据格式不支持编辑。".into()),
    };
    if bytes.len() > MAX_VALUE as usize { return Err("编辑数据超过 32 KiB。".into()); }
    Ok(bytes)
}

fn editable_text(kind: u32, bytes: &[u8]) -> Option<String> {
    let text = match kind {
        REG_DWORD => u32::from_le_bytes(bytes.try_into().ok()?).to_string(),
        REG_QWORD => u64::from_le_bytes(bytes.try_into().ok()?).to_string(),
        REG_BINARY => bytes.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" "),
        REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ if bytes.len() % 2 == 0 => {
            let units: Vec<_> = bytes.chunks_exact(2).map(|part| u16::from_le_bytes([part[0], part[1]])).collect();
            let text = String::from_utf16(&units).ok()?;
            if kind == REG_MULTI_SZ {
                let content = text.strip_suffix("\0\0")?;
                let values: Vec<_> = if content.is_empty() { Vec::new() } else { content.split('\0').collect() };
                serde_json::to_string(&values).ok()?
            } else {
                text.strip_suffix('\0')?.to_owned()
            }
        }
        _ => return None,
    };
    (text.encode_utf16().count() <= 30_000 && !text.contains(['\r', '\n']) && encode(kind, &text).ok()? == bytes).then_some(text)
}

fn fingerprint(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

pub fn validate_existing_value(request: &Request) -> Result<()> {
    validate_path(&request.key, request.registry_view)?;
    let edit = &request.registry_edit;
    if split_path(&request.key).is_some_and(|(root, _)| matches!(root, "HKEY_CURRENT_USER" | "HKEY_CLASSES_ROOT")) {
        return Err("修改用户值请使用 HKU 下的用户 SID；修改计算机的类注册请使用 HKLM\\Software\\Classes。".into());
    }
    if edit.name.contains('\0') || edit.expected.len() != 64 || !edit.expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("请从最新浏览结果中选择要修改的值。".into());
    }
    Ok(())
}

pub fn validate_edit(request: &Request) -> Result<()> {
    validate_existing_value(request)?;
    encode(request.registry_edit.kind, &request.value).map(|_| ())
}

fn open(path: &str, view: u32, access: u32) -> Result<win::Reg> {
    let (root, rest) = split_path(path).ok_or("注册表根项无效。")?;
    let hive = match root {
        "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        "HKEY_USERS" => HKEY_USERS,
        "HKEY_CLASSES_ROOT" => HKEY_CLASSES_ROOT,
        "HKEY_CURRENT_CONFIG" => HKEY_CURRENT_CONFIG,
        _ => return Err("注册表根项无效。".into()),
    };
    open_under(hive, rest, path, view, access)
}

fn open_under(hive: HKEY, rest: &str, path: &str, view: u32, access: u32) -> Result<win::Reg> {
    let view = if view == 32 { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY };
    let mut key = null_mut();
    let code = unsafe { RegOpenKeyExW(hive, wide(rest).as_ptr(), 0, access | view, &mut key) };
    if code != ERROR_SUCCESS { return Err(format!("打开 {path} 失败：{}", std::io::Error::from_raw_os_error(code as i32))); }
    Ok(win::Reg(key))
}

fn read(key: HKEY, name: &str) -> Result<(u32, Vec<u8>)> {
    let name = wide(name);
    let mut kind = 0;
    let mut length = 0;
    let status = unsafe { RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, null_mut(), &mut length) };
    if status != ERROR_SUCCESS { return Err(format!("读取值失败（{status}）。")); }
    if length > MAX_VALUE { return Err(format!("数据大小 {length} 字节。")); }
    let mut bytes = vec![0u8; (length as usize).max(1)];
    let status = unsafe { RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, bytes.as_mut_ptr(), &mut length) };
    if status != ERROR_SUCCESS { return Err(format!("读取值失败（{status}）。")); }
    bytes.truncate(length as usize);
    Ok((kind, bytes))
}

fn resolved_path(request: &Request) -> Result<String> {
    validate_path(&request.key, request.registry_view)?;
    let (root, rest) = split_path(&request.key).ok_or("注册表根项无效。")?;
    let path = if root == "HKEY_CURRENT_USER" {
        let session = crate::policy_update::active_session(request.session)?;
        let sid = crate::admin::session_user_sid(session)?;
        if rest.is_empty() { format!("HKEY_USERS\\{sid}") } else { format!("HKEY_USERS\\{sid}\\{rest}") }
    } else {
        canonical_path(&request.key).ok_or("注册表根项无效。")?
    };
    Ok(path)
}

pub fn permissions(request: &Request) -> Result<Value> {
    let path = resolved_path(request)?;
    let key = open(&path, request.registry_view, READ_CONTROL)?;
    let mut result = permission_rows(&path, request.registry_view, &read_permissions(key.0)?)?;
    result["requestedPath"] = json!(canonical_path(&request.key));
    Ok(result)
}

struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) { unsafe { LocalFree(self.0); } }
}

struct Permissions {
    owner: String,
    protected: bool,
    sddl: String,
}

fn read_permissions(key: HKEY) -> Result<Permissions> {
    let mut size = 0;
    let status = unsafe { RegGetKeySecurity(key, SECURITY_INFORMATION, null_mut(), &mut size) };
    if status != ERROR_INSUFFICIENT_BUFFER || size == 0 || size > 1024 * 1024 {
        return Err(format!("查询注册表权限大小失败（{status}）。"));
    }
    let mut buffer = vec![0u32; (size as usize).div_ceil(4)];
    let descriptor = buffer.as_mut_ptr().cast();
    let status = unsafe { RegGetKeySecurity(key, SECURITY_INFORMATION, descriptor, &mut size) };
    if status != ERROR_SUCCESS {
        return Err(format!("读取注册表项权限失败：{}", std::io::Error::from_raw_os_error(status as i32)));
    }
    snapshot(descriptor)
}

fn snapshot(descriptor: PSECURITY_DESCRIPTOR) -> Result<Permissions> {
    unsafe {
        let mut control = 0;
        let mut revision = 0;
        win::check(GetSecurityDescriptorControl(descriptor, &mut control, &mut revision), "读取权限继承状态失败")?;
        let mut owner = null_mut();
        let mut defaulted = 0;
        win::check(GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted), "读取所有者失败")?;
        let mut owner_text = null_mut();
        win::check(ConvertSidToStringSidW(owner, &mut owner_text), "读取所有者 SID 失败")?;
        let owner = win::string(owner_text);
        LocalFree(owner_text.cast());

        let mut sddl_text = null_mut();
        win::check(ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor, SDDL_REVISION_1, SECURITY_INFORMATION, &mut sddl_text, null_mut(),
        ), "转换权限描述符失败")?;
        let sddl = win::string(sddl_text);
        LocalFree(sddl_text.cast());
        Ok(Permissions { owner, protected: control & SE_DACL_PROTECTED != 0, sddl })
    }
}

fn permission_rows(path: &str, view: u32, permissions: &Permissions) -> Result<Value> {
    let inheritance = if permissions.protected { "已禁用继承" } else { "允许继承" };
    Ok(json!({
        "path":path, "view":view, "message":"已读取注册表项权限。",
        "entries":[
            {"entry":"permission", "name":"所有者", "kind":"SID", "data":permissions.owner},
            {"entry":"permission", "name":"权限继承", "kind":"状态", "data":inheritance},
            {"entry":"permission", "name":"访问控制", "kind":"SDDL", "data":permissions.sddl, "expected":fingerprint(permissions.sddl.as_bytes())}
        ]
    }))
}

pub fn normalize_permissions(sddl: &str) -> Result<String> {
    Ok(parse_descriptor(sddl)?.1.sddl)
}

fn parse_permissions(sddl: &str) -> Result<(Descriptor, Permissions)> {
    let parsed = parse_descriptor(sddl)?;
    if parsed.1.sddl != sddl {
        return Err("请输入规范的所有者和 DACL 描述符。".into());
    }
    Ok(parsed)
}

fn parse_descriptor(sddl: &str) -> Result<(Descriptor, Permissions)> {
    let mut descriptor = null_mut();
    unsafe {
        win::check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(sddl).as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut(),
        ), "SDDL 格式无效")?;
        let descriptor = Descriptor(descriptor);
        let mut owner = null_mut();
        let mut present = 0;
        let mut dacl = null_mut();
        let mut defaulted = 0;
        win::check(GetSecurityDescriptorOwner(descriptor.0, &mut owner, &mut defaulted), "无法读取所有者")?;
        win::check(GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted), "无法读取访问控制列表")?;
        if owner.is_null() || present == 0 || dacl.is_null() || (*dacl).AceCount == 0 {
            return Err("SDDL 必须包含所有者和至少一条访问控制规则。".into());
        }
        let permissions = snapshot(descriptor.0)?;
        Ok((descriptor, permissions))
    }
}

pub fn write_permissions_remote(computer: &str, request: &Request, cancelled: &std::sync::atomic::AtomicBool) -> Result<Value> {
    validate_permission_edit(request)?;
    let (hive, rest) = connect_permissions(computer, request)?;
    write_permissions(hive.0, rest, request, cancelled)
}

pub fn read_permissions_remote(computer: &str, request: &Request) -> Result<Value> {
    let (hive, rest) = connect_permissions(computer, request)?;
    let path = canonical_path(&request.key).ok_or("注册表路径无效。")?;
    let key = open_under(hive.0, rest, &path, request.registry_view, READ_CONTROL)?;
    permission_rows(&path, request.registry_view, &read_permissions(key.0)?)
}

fn connect_permissions<'a>(computer: &str, request: &'a Request) -> Result<(win::Reg, &'a str)> {
    let (root, rest) = split_path(&request.key).ok_or("注册表根项无效。")?;
    let hive = if root == "HKEY_LOCAL_MACHINE" { HKEY_LOCAL_MACHINE } else { HKEY_USERS };
    let mut handle = null_mut();
    let status = unsafe { RegConnectRegistryW(wide(&format!("\\\\{computer}")).as_ptr(), hive, &mut handle) };
    if status != ERROR_SUCCESS {
        return Err(format!("Remote Registry 连接失败：{}", std::io::Error::from_raw_os_error(status as i32)));
    }
    Ok((win::Reg(handle), rest))
}

fn write_permissions(hive: HKEY, rest: &str, request: &Request, cancelled: &std::sync::atomic::AtomicBool) -> Result<Value> {
    let path = canonical_path(&request.key).ok_or("注册表路径无效。")?;
    let view = request.registry_view;
    let current = read_permissions(open_under(hive, rest, &path, view, READ_CONTROL)?.0)?;
    if fingerprint(current.sddl.as_bytes()) != request.registry_edit.expected {
        return Err("权限已变化，请重新读取后再修改。".into());
    }
    let (descriptor, updated) = parse_permissions(request.value.trim())?;
    if current.protected != updated.protected {
        return Err("此编辑器保留当前继承状态。".into());
    }
    let owner_changed = current.owner != updated.owner;
    let dacl_changed = current.sddl.split_once("D:").map(|(_, acl)| acl)
        != updated.sddl.split_once("D:").map(|(_, acl)| acl);
    let mut access = READ_CONTROL;
    let mut information = 0;
    if owner_changed { access |= WRITE_OWNER; information |= OWNER_SECURITY_INFORMATION; }
    if dacl_changed { access |= WRITE_DAC; information |= DACL_SECURITY_INFORMATION; }
    if information == 0 { return permission_rows(&path, view, &current); }
    let key = open_under(hive, rest, &path, view, access)?;
    if read_permissions(key.0)?.sddl != current.sddl {
        return Err("权限已变化，请重新读取后再修改。".into());
    }
    if cancelled.load(std::sync::atomic::Ordering::Relaxed) { return Err("已取消权限修改。".into()); }
    let status = unsafe { RegSetKeySecurity(key.0, information, descriptor.0) };
    if status != ERROR_SUCCESS {
        return Err(format!("修改注册表项权限失败：{}", std::io::Error::from_raw_os_error(status as i32)));
    }
    let Ok(actual) = read_permissions(key.0) else {
        return Ok(json!({"state":"Unconfirmed","message":"系统已接受权限修改，无法回读验证。"}));
    };
    let mut receipt = permission_rows(&path, view, &actual)?;
    if actual.sddl == updated.sddl {
        receipt["message"] = json!("注册表项权限已写入并回读验证。");
    } else {
        receipt["state"] = json!("Unconfirmed");
        receipt["message"] = json!("系统已接受修改，回读描述符与输入不同。请核对实际权限。");
    }
    Ok(receipt)
}

pub fn browse(request: &Request) -> Result<Value> {
    let path = resolved_path(request)?;
    let root = split_path(&path).ok_or("注册表根项无效。")?.0;
    let key = open(&path, request.registry_view, KEY_READ)?;
    let mut name = vec![0; 32768];
    let mut rows = Vec::new();
    for index in 0.. {
        let mut length = name.len() as u32;
        let code = unsafe { RegEnumKeyExW(key.0, index, name.as_mut_ptr(), &mut length, null(), null_mut(), null_mut(), null_mut()) };
        if code == ERROR_NO_MORE_ITEMS { break; }
        if code != ERROR_SUCCESS { return Err(format!("枚举子项失败（{code}）。")); }
        rows.push(json!({"name": String::from_utf16_lossy(&name[..length as usize]), "entry": "key"}));
    }
    let mut text_budget = 1024 * 1024;
    for index in 0.. {
        let mut length = name.len() as u32;
        let mut kind = 0;
        let code = unsafe { RegEnumValueW(key.0, index, name.as_mut_ptr(), &mut length, null(), &mut kind, null_mut(), null_mut()) };
        if code == ERROR_NO_MORE_ITEMS { break; }
        if code != ERROR_SUCCESS { return Err(format!("枚举值失败（{code}）。")); }
        let name = String::from_utf16_lossy(&name[..length as usize]);
        let (kind, display, expected) = match read(key.0, &name) {
            Ok((kind, bytes)) => match editable_text(kind, &bytes).filter(|text| text.len() <= text_budget) {
                Some(text) => {
                    text_budget -= text.len();
                    (kind, text, Some(fingerprint(&bytes)))
                }
                None => (kind, format!("{} 字节（预览不可用）", bytes.len()), None),
            },
            Err(error) => (kind, error, None),
        };
        let expected = expected.filter(|_| root != "HKEY_CLASSES_ROOT");
        rows.push(json!({"name":name,"entry":"value","kind":kind,"data":display,"expected":expected}));
    }
    let message = format!("已读取 {} 个子项和注册表值。", rows.len());
    Ok(json!({"path":path,"view":request.registry_view,"entries":rows,"message":message}))
}

fn open_unchanged_value(request: &Request) -> Result<win::Reg> {
    validate_existing_value(request)?;
    let edit = &request.registry_edit;
    let key = open(&request.key, request.registry_view, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let (kind, previous) = read(key.0, &edit.name)?;
    if kind != edit.kind || fingerprint(&previous) != edit.expected { return Err("注册表值已变化，请重新读取后再修改。".into()); }
    Ok(key)
}

fn refreshed(request: &Request, message: &str) -> Value {
    match browse(request) {
        Ok(mut data) => { data["message"] = json!(message); data },
        Err(error) => json!({"message":format!("{message}重新读取列表失败：{error}")}),
    }
}

pub fn write(request: &Request) -> Result<Value> {
    let edit = &request.registry_edit;
    let kind = edit.kind;
    let bytes = encode(kind, &request.value)?;
    let key = open_unchanged_value(request)?;
    let status = unsafe { RegSetValueExW(key.0, wide(&edit.name).as_ptr(), 0, kind, bytes.as_ptr(), bytes.len() as u32) };
    if status != ERROR_SUCCESS { return Err(format!("写入注册表失败（{status}）。")); }
    if !read(key.0, &edit.name).is_ok_and(|(actual_kind, actual)| actual_kind == kind && actual == bytes) {
        return Ok(json!({"state":"Unconfirmed","message":"已写入，但未能回读验证。请重新读取此项。"}));
    }
    Ok(refreshed(request, "注册表值已写入并回读验证。"))
}

pub fn delete(request: &Request) -> Result<Value> {
    let key = open_unchanged_value(request)?;
    let name = wide(&request.registry_edit.name);
    let status = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
    if status != ERROR_SUCCESS { return Err(format!("删除注册表值失败（{status}）。")); }
    let mut length = 0;
    let verification = unsafe { RegQueryValueExW(key.0, name.as_ptr(), null(), null_mut(), null_mut(), &mut length) };
    if verification != ERROR_FILE_NOT_FOUND {
        return Ok(json!({"state":"Unconfirmed","message":format!("已请求删除，但未能确认该值已移除（{verification}）。请重新读取。")}));
    }
    Ok(refreshed(request, "注册表值已删除并回读验证。"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{Security::TOKEN_QUERY, System::Threading::{GetCurrentProcess, OpenProcessToken}};

    #[test]
    fn canonicalizes_full_names_aliases_and_regedit_paths() {
        for (alias, root) in ALIASES.into_iter().zip(ROOTS) {
            assert_eq!(canonical_path(alias).as_deref(), Some(root));
            assert_eq!(canonical_path(&format!("计算机\\{alias}\\Software")), Some(format!("{root}\\Software")));
            assert_eq!(canonical_path(&format!("Computer\\{}\\Software", root.to_lowercase())), Some(format!("{root}\\Software")));
        }
        assert!(current_user_path("HKEY_CURRENT_USER\\Software"));
        assert!(current_user_path("Computer\\HKCU"));
        assert!(canonical_path("HKEY_UNKNOWN").is_none());
    }

    #[test]
    fn supported_registry_values_roundtrip_without_changing_type_or_data() {
        for (kind, text) in [
            (REG_SZ, "上海"),
            (REG_EXPAND_SZ, "%SystemRoot%\\System32"),
            (REG_DWORD, "4294967295"),
            (REG_QWORD, "18446744073709551615"),
            (REG_BINARY, "00 1A FF"),
            (REG_MULTI_SZ, r#"["第一行","second | entry"]"#),
            (REG_MULTI_SZ, "[]"),
        ] {
            let bytes = encode(kind, text).unwrap();
            assert_eq!(editable_text(kind, &bytes).as_deref(), Some(text));
        }
        assert!(encode(REG_DWORD, "0x100000000").is_err());
        assert!(encode(REG_BINARY, "A").is_err());
        assert!(editable_text(REG_SZ, &[b'A', 0]).is_none());
    }

    #[test]
    fn browses_child_and_edits_existing_default_value_with_stale_check() {
        let root_name = format!("CorpRustRegistryTest-{}", crate::model::new_id());
        let child_name = format!("{root_name}\\Child");
        struct Fixture(String);
        impl Drop for Fixture {
            fn drop(&mut self) {
                unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()); }
            }
        }
        let _fixture = Fixture(root_name.clone());
        for path in [&root_name, &child_name] {
            let mut handle = null_mut();
            let status = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, null(), REG_OPTION_VOLATILE, KEY_SET_VALUE, null(), &mut handle, null_mut()) };
            assert_eq!(status, ERROR_SUCCESS);
            let key = win::Reg(handle);
            if path == &child_name {
                let bytes = 1u32.to_le_bytes();
                assert_eq!(unsafe { RegSetValueExW(key.0, wide("").as_ptr(), 0, REG_DWORD, bytes.as_ptr(), bytes.len() as u32) }, ERROR_SUCCESS);
            }
        }
        let mut token = null_mut();
        assert_ne!(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }, 0);
        let token = win::Handle(token);
        let sid = crate::approved::identity::user_sid(token.0).unwrap();
        let mut request = Request { key:format!("HKU\\{sid}\\{root_name}"), ..Default::default() };
        let snapshot = permissions(&request).unwrap();
        assert!(snapshot["entries"][0]["data"].as_str().unwrap().starts_with("S-1-"));
        let acl = &snapshot["entries"][2];
        let sddl = acl["data"].as_str().unwrap();
        assert!(sddl.contains("D:"));
        let cancellation = std::sync::atomic::AtomicBool::new(false);
        let mut permission_request = request.clone();
        permission_request.registry_edit.expected = acl["expected"].as_str().unwrap().to_owned();
        permission_request.value = format!("{sddl}(A;;KR;;;S-1-5-113)");
        let changed = write_permissions(HKEY_CURRENT_USER, &root_name, &permission_request, &cancellation).unwrap();
        assert!(changed["entries"][2]["data"].as_str().unwrap().contains("(A;;KR;;;S-1-5-113)"));
        assert!(write_permissions(HKEY_CURRENT_USER, &root_name, &permission_request, &cancellation).unwrap_err().contains("已变化"));
        assert!(!editable_permissions(r"HKLM\SYSTEM\CurrentControlSet\Services\DoSvc"));
        assert!(editable_permissions(r"HKLM\SOFTWARE\Example"));
        assert!(parse_permissions("O:BAD:").is_err());
        let root = browse(&request).unwrap();
        assert_eq!(root["entries"][0]["name"], "Child");
        request.key.push_str("\\Child");
        let data = browse(&request).unwrap();
        let value = &data["entries"][0];
        assert_eq!(value["name"], "");
        assert_eq!(value["data"], "1");
        request.registry_edit = Edit { name:String::new(), kind:REG_DWORD, expected:value["expected"].as_str().unwrap().into() };
        request.value = "0x2".into();
        let result = write(&request).unwrap();
        assert_eq!(result["entries"][0]["data"], "2");
        assert!(write(&request).unwrap_err().contains("已变化"));
        assert!(delete(&request).unwrap_err().contains("已变化"));
        request.registry_edit.expected = result["entries"][0]["expected"].as_str().unwrap().into();
        let deleted = delete(&request).unwrap();
        assert!(deleted["entries"].as_array().unwrap().is_empty());
        assert!(deleted["message"].as_str().unwrap().contains("已删除"));
        request.key.truncate(request.key.rfind('\\').unwrap());
        assert_eq!(browse(&request).unwrap()["entries"][0]["name"], "Child");
    }
}
