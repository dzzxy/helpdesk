use super::*;
use serde_json::Value;

const SUBJECTS: [(&str, &str); 4] = [
    ("SY", "SYSTEM"), ("BA", "Administrators"), ("BU", "Users"), ("AU", "Authenticated Users"),
];
const ACTIONS: [&str; 5] = ["高级权限详情", "添加规则", "修改规则", "删除规则", "更改所有者"];
const LEVELS: [&str; 3] = ["读取", "读取和写入", "完全控制"];
const MASKS: [&str; 3] = ["KR", "KRKW", "KA"];

fn account(code: &str) -> &str {
    match code {
        "SY" | "S-1-5-18" => "SYSTEM",
        "BA" | "S-1-5-32-544" => "Administrators",
        "BU" | "S-1-5-32-545" => "Users",
        "AU" | "S-1-5-11" => "Authenticated Users",
        "WD" | "S-1-1-0" => "Everyone",
        "CO" | "S-1-3-0" => "CREATOR OWNER",
        "AC" | "S-1-15-2-1" => "ALL APPLICATION PACKAGES",
        _ => code,
    }
}

fn level(mask: &str) -> &str {
    match mask {
        "KR" | "0x20019" => "读取",
        "KRKW" | "KWKR" | "0x2001f" => "读取和写入",
        "KA" | "0xf003f" => "完全控制",
        _ => "特殊权限",
    }
}

struct Acl<'a> { owner: &'a str, flags: &'a str, entries: Vec<&'a str> }

impl<'a> Acl<'a> {
    fn parse(sddl: &'a str) -> Option<Self> {
        let (owner, dacl) = sddl.strip_prefix("O:")?.split_once("D:")?;
        let start = dacl.find('(').unwrap_or(dacl.len());
        let mut entries = Vec::new();
        let mut begin = start;
        let mut depth = 0usize;
        let mut quoted = false;
        let mut escaped = false;
        for (index, ch) in dacl.char_indices().skip_while(|(index, _)| *index < start) {
            if escaped { escaped = false; continue; }
            if quoted && ch == '\\' { escaped = true; continue; }
            if ch == '"' { quoted = !quoted; continue; }
            if quoted { continue; }
            match ch {
                '(' => { if depth == 0 { begin = index; } depth += 1; }
                ')' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 { entries.push(&dacl[begin..=index]); }
                }
                _ if depth == 0 => return None,
                _ => {}
            }
        }
        if depth != 0 || quoted { return None; }
        Some(Self { owner, flags: &dacl[..start], entries })
    }

    fn compose(&self, owner: &str, selected: Option<usize>, replacement: &str) -> String {
        let mut out = format!("O:{owner}D:{}", self.flags);
        for (index, entry) in self.entries.iter().enumerate() {
            out.push_str(if selected == Some(index) { replacement } else { entry });
        }
        if selected.is_none() { out.push_str(replacement); }
        out
    }
}

fn fields(entry: &str) -> Vec<&str> {
    entry.trim_start_matches('(').strip_suffix(')').unwrap_or(entry).splitn(7, ';').collect()
}

fn source(flags: &str) -> &str {
    if flags.contains("ID") { "继承" } else { "显式" }
}

fn scope(flags: &str) -> &str {
    match (flags.contains("CI") || flags.contains("OI"), flags.contains("IO"), flags.contains("NP")) {
        (true, true, true) => "仅直接子项",
        (true, true, false) => "仅子项",
        (true, false, true) => "此项及直接子项",
        (true, false, false) => "此项及子项",
        _ => "仅此项",
    }
}

fn describe(entry: &str, advanced: bool) -> String {
    let parts = fields(entry);
    if parts.len() < 6 { return "无法解析的规则".into(); }
    let effect = match parts[0] { "A" | "OA" | "XA" | "ZA" => "允许", "D" | "OD" | "XD" | "ZD" => "拒绝", _ => "其他" };
    let mut line = format!("{}  ·  {effect}  ·  {}", account(parts[5]), level(parts[2]));
    if advanced { line.push_str(&format!("  ·  {}  ·  {}  ·  {}", source(parts[1]), scope(parts[1]), parts[2])); }
    line
}

fn choice(values: &[String], index: usize) -> Result<usize> {
    values.get(index).and_then(|value| value.parse().ok()).ok_or_else(|| "请选择一个选项。".into())
}

fn principal(index: usize, sid: &str) -> Result<String> {
    if let Some((code, _)) = SUBJECTS.get(index) { return Ok((*code).into()); }
    let sid = sid.trim();
    if !sid.strip_prefix("S-1-").is_some_and(|tail| tail.split('-').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))) {
        return Err("请输入有效的账户 SID，例如 S-1-5-32-545。".into());
    }
    Ok(sid.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_registry_acl_without_changing_inherited_or_special_rules() {
        let sddl = "O:SYD:PAI(A;OICI;KR;;;BA)(A;CIID;KA;;;SY)(XA;;KR;;;BU;(@User.Department == \"IT\"))";
        let acl = Acl::parse(sddl).unwrap();
        assert_eq!(account(acl.owner), "SYSTEM");
        assert_eq!(acl.entries.len(), 3);
        assert!(describe(acl.entries[0], true).contains("Administrators  ·  允许  ·  读取"));
        assert!(describe(acl.entries[1], true).contains("继承"));
        assert_eq!(acl.compose("BA", None, ""), sddl.replacen("O:SY", "O:BA", 1));
        assert_eq!(scope("CINP"), "此项及直接子项");
        assert!(principal(4, "S-1-5-32-545)D:").is_err());
    }
}

impl Ui {
    pub(super) fn registry_security_result(&mut self, result: &Value) {
        let Some(sddl) = result["data"]["entries"].as_array().into_iter().flatten().find(|entry| entry["kind"] == "SDDL") else {
            if let Some(error) = result["detail"].as_str() { self.set(STATUS, error); }
            return;
        };
        let row = serde_json::json!({
            "data": sddl, "computer": result["computer"], "path": result["data"]["path"],
            "requestedPath": result["data"]["requestedPath"], "view": result["data"]["view"]
        });
        if let Err(error) = self.registry_security_dialog(&row) { self.set(STATUS, &error); }
    }

    fn registry_security_dialog(&mut self, row: &Value) -> Result<()> {
        use crate::form::{Field, show};
        let path = row["path"].as_str().ok_or("未收到注册表路径。")?;
        let sddl = row["data"]["data"].as_str().ok_or("未收到权限数据。")?;
        let expected = row["data"]["expected"].as_str().ok_or("请重新读取权限。")?;
        let acl = Acl::parse(sddl).ok_or("无法解析此项的权限描述符。")?;
        let host = row["computer"].as_str().ok_or("未收到目标电脑。")?;
        let view = self.registry_view();
        let requested = row["requestedPath"].as_str().unwrap_or(path);
        let unchanged = || model::hosts(&self.text(TARGET)).is_ok_and(|hosts| hosts.len() == 1 && hosts[0].eq_ignore_ascii_case(host))
            && row["view"] == view
            && crate::registry_editor::canonical_path(&self.text(maintenance::PATH)).is_some_and(|input| input.eq_ignore_ascii_case(requested));
        if !unchanged() { return Err("目标电脑、路径或视图已变化，请重新读取权限。".into()); }
        let writable = crate::registry_editor::editable_permissions(requested) && !acl.entries.is_empty();
        let mode = if writable { "可申请修改，Windows 会检查账号权限" } else { "只读 · 此项不在权限编辑范围内，或没有可编辑的规则列表" };
        let description = format!("{host}  ·  {view} 位  ·  {mode}\n{path}");
        let details = |advanced| {
            let entries = acl.entries.iter().map(|entry|describe(entry, advanced)).collect::<Vec<_>>().join("\r\n");
            let inherit = if acl.flags.contains('P') { "已禁用继承" } else { "允许继承" };
            let list = if entries.is_empty() { "没有单独列出的规则" } else { &entries };
            format!("所有者　{}\r\n权限继承　{inherit}\r\n\r\n{list}", account(acl.owner))
        };
        let mut advanced = false;
        loop {
            let mut actions = ACTIONS;
            if advanced { actions[0] = "关闭"; }
            let actions = if writable { &actions[..] } else { &actions[..1] };
            let form = vec![Field::memo(&details(advanced)), Field::choice("操作", actions, 0)];
            let title = if advanced { "高级注册表权限" } else { "注册表项权限" };
            let Some(values) = show(self.window, title, &description, form)? else { return Ok(()); };
            let action = choice(&values, 1)?;
            if action == 0 {
                if advanced { return Ok(()); }
                advanced = true;
                continue;
            }
            if !writable { return Ok(()); }
            let names = ["SYSTEM", "Administrators", "Users", "Authenticated Users", "输入 SID"];
            let updated = match action {
                1 => {
                    let form = vec![Field::choice("账户或组", &names, 2), Field::text("自定义账户 SID", ""),
                        Field::choice("规则类型", &["允许", "拒绝"], 0), Field::choice("权限", &LEVELS, 0)];
                    let Some(values) = show(self.window, "添加注册表权限", &description, form)? else { continue; };
                    let sid = principal(choice(&values, 0)?, &values[1])?;
                    let effect = if choice(&values, 2)? == 0 { "A" } else { "D" };
                    let mask = MASKS[choice(&values, 3)?];
                    let rule = format!("({effect};;{mask};;;{sid})");
                    let mut next = acl.entries.clone();
                    let before = next.iter().position(|entry| {
                        let parts = fields(entry);
                        parts.get(1).is_some_and(|flags| flags.contains("ID"))
                            || (effect == "D" && !matches!(parts.first(), Some(&"D" | &"OD" | &"XD" | &"ZD")))
                    }).unwrap_or(next.len());
                    next.insert(before, &rule);
                    format!("O:{}D:{}{}", acl.owner, acl.flags, next.concat())
                }
                2 | 3 => {
                    let choices = acl.entries.iter().map(|entry|describe(entry, true)).collect::<Vec<_>>();
                    let labels = choices.iter().map(String::as_str).collect::<Vec<_>>();
                    let Some(values) = show(self.window, if action == 2 { "选择要修改的规则" } else { "选择要删除的规则" },
                        &description, vec![Field::choice("访问规则", &labels, 0)])? else { continue; };
                    let index = choice(&values, 0)?;
                    let parts = fields(acl.entries[index]);
                    if parts.len() != 6 || !matches!(parts[0], "A" | "D") || parts[1].contains("ID") {
                        return Err("请选中一条显式的允许或拒绝规则。继承规则请到来源项调整。".into());
                    }
                    let replacement = if action == 2 {
                        let Some(values) = show(self.window, "修改注册表权限", &description, vec![
                            Field::choice("权限", &LEVELS, LEVELS.iter().position(|label| *label == level(parts[2])).unwrap_or(0)),
                        ])? else { continue; };
                        format!("({};{};{};;;{})", parts[0], parts[1], MASKS[choice(&values, 0)?], parts[5])
                    } else { String::new() };
                    acl.compose(acl.owner, Some(index), &replacement)
                }
                4 => {
                    let Some(values) = show(self.window, "更改注册表项所有者", &description, vec![
                        Field::choice("新所有者", &names, 1), Field::text("自定义账户 SID", ""),
                    ])? else { continue; };
                    acl.compose(&principal(choice(&values, 0)?, &values[1])?, None, "")
                }
                _ => return Ok(()),
            };
            let value = crate::registry_editor::normalize_permissions(&updated)?;
            if value == sddl { return Ok(()); }
            let prompt = format!("{description}\n\n确定{}？若调整的是可继承的规则，子项可能受影响。", ACTIONS[action]);
            if unsafe { MessageBoxW(self.window, wide(&prompt).as_ptr(), wide("确认权限修改").as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } != IDYES { continue; }
            if !unchanged() { return Err("目标电脑、路径或视图已变化，请重新读取权限。".into()); }
            let edit = crate::registry_editor::Edit { expected: expected.into(), ..Default::default() };
            self.launch_operation(Some(crate::registry_editor::WRITE_PERMISSIONS), Some((edit, value)), Vec::new(), None);
            return Ok(());
        }
    }
}
