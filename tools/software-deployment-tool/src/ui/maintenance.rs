use super::*;

pub(super) const REGISTRY_PAGE: i32 = 12;
pub(super) const POLICY_PAGE: i32 = 13;
pub(super) const UPDATE_PAGE: i32 = 14;
pub(super) const REGISTRY_PERMISSIONS: i32 = 889;
pub(super) const REGISTRY_TREE: i32 = 890;
pub(super) const GROUP_INPUT: i32 = 891;
pub(super) const GROUP_USERS: i32 = 892;
pub(super) const GROUP_ADMINS: i32 = 893;
pub(super) const GROUP_APPLY: i32 = 894;
const GROUP_LABEL: i32 = 896;
pub(super) const ROOT: i32 = 875;
pub(super) const PATH: i32 = 876;
pub(super) const VIEW: i32 = 877;
pub(super) const UP: i32 = 878;
pub(super) const EDIT: i32 = 879;
pub(super) const SCOPE: i32 = 880;
pub(super) const INSTALL_UPDATE: i32 = 881;
pub(super) const DELETE_REGISTRY_VALUE: i32 = 882;
pub(super) const UPDATE_CONTEXT: i32 = 883;
pub(super) const UPDATE_TITLE: i32 = 884;
pub(super) const UPDATE_DETAIL: i32 = 885;
pub(super) const INSTALL_ALL_UPDATES: i32 = 888;

pub(super) struct SelectedUpdate {
    pub target: String,
    pub id: String,
    pub revision: i32,
    pub license_hash: String,
    pub title: String,
    pub kb: String,
}

impl SelectedUpdate {
    pub(super) fn apply(&self, request: &mut Request) {
        request.key.clone_from(&self.id);
        request.value = self.revision.to_string();
        request.sha256.clone_from(&self.license_hash);
        request.arguments.clone_from(&self.title);
    }
}

fn installable_update(row: &serde_json::Value) -> bool {
    matches!(row["operation"].as_str(), Some(crate::windows_update::CHECK | crate::windows_update::OPTIONAL))
        && row["data"]["update"]["updateId"].is_string()
        && matches!(row["state"].as_str(), Some("可用" | "失败" | "失败 / 未完成" | "已取消"))
}

impl Ui {
    pub(super) unsafe fn build_maintenance(&mut self) {
        unsafe {
            for (id, page, options) in [
                (ROOT, REGISTRY_PAGE, crate::registry_editor::ROOTS.as_slice()),
                (VIEW, REGISTRY_PAGE, &["64 位视图", "32 位视图"]),
                (SCOPE, POLICY_PAGE, &["计算机和所选用户", "仅计算机"]),
            ] {
                self.add(id, "COMBOBOX", "", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32, 236, 0, 1, 1, page);
                for option in options {
                    SendMessageW(self.handle(id), CB_ADDSTRING, 0, wide(option).as_ptr() as isize);
                }
                SendMessageW(self.handle(id), CB_SETCURSEL, if id == ROOT { 2 } else { 0 }, 0);
            }
            let page = crate::local_groups::PAGE;
            self.add(GROUP_LABEL, "STATIC", "要加入的账号", SS_LEFT, 236, 0, 1, 1, page);
            self.add(GROUP_INPUT, "EDIT", "", WS_TABSTOP | ES_AUTOHSCROLL as u32, 236, 0, 1, 1, page);
            self.add(GROUP_USERS, "BUTTON", "Users", WS_TABSTOP | BS_AUTOCHECKBOX as u32, 236, 0, 1, 1, page);
            self.add(GROUP_ADMINS, "BUTTON", "Administrators", WS_TABSTOP | BS_AUTOCHECKBOX as u32, 236, 0, 1, 1, page);
            self.add(GROUP_APPLY, "BUTTON", "加入选中的组…", WS_TABSTOP, 236, 0, 1, 1, page);
            SendMessageW(self.handle(GROUP_INPUT), EM_SETCUEBANNER, 0, wide("账号@域、域\\账号或目标电脑名\\账号").as_ptr() as isize);
            self.add(PATH, "EDIT", "HKEY_LOCAL_MACHINE", WS_TABSTOP | ES_AUTOHSCROLL as u32, 236, 0, 1, 1, REGISTRY_PAGE);
            self.add(UP, "BUTTON", "上一级", WS_TABSTOP, 236, 0, 1, 1, REGISTRY_PAGE);
            self.add(EDIT, "BUTTON", "修改选中值…", WS_TABSTOP, 236, 0, 1, 1, REGISTRY_PAGE);
            self.add(DELETE_REGISTRY_VALUE, "BUTTON", "删除选中值…", WS_TABSTOP, 236, 0, 1, 1, REGISTRY_PAGE);
            self.add(REGISTRY_TREE, "SysTreeView32", "", WS_TABSTOP | WS_BORDER | TVS_HASLINES | TVS_HASBUTTONS | TVS_LINESATROOT | TVS_SHOWSELALWAYS, 236, 0, 1, 1, REGISTRY_PAGE);
            self.registry_tree_sync("", &[]);
            self.add(REGISTRY_PERMISSIONS, "BUTTON", "权限…", WS_TABSTOP, 236, 0, 1, 1, REGISTRY_PAGE);
            self.add(INSTALL_UPDATE, "BUTTON", "安装所选更新…", WS_TABSTOP, 236, 0, 1, 1, UPDATE_PAGE);
            self.add(INSTALL_ALL_UPDATES, "BUTTON", "安装全部普通更新…", WS_TABSTOP, 236, 0, 1, 1, UPDATE_PAGE);
            self.add(UPDATE_CONTEXT, "STATIC", "更新任务", SS_LEFT, 236, 0, 1, 1, UPDATE_PAGE);
            self.add(UPDATE_TITLE, "STATIC", "尚未选择更新", SS_LEFT, 236, 0, 1, 1, UPDATE_PAGE);
            self.add(UPDATE_DETAIL, "STATIC", "检查完成后，选中更新查看名称及目标电脑。", SS_LEFT, 236, 0, 1, 1, UPDATE_PAGE);
            SendMessageW(self.handle(UPDATE_TITLE), WM_SETFONT, self.title_font as usize, 1);
        }
    }

    pub(super) unsafe fn layout_maintenance(&self, rect: &RECT) {
        unsafe {
            let px = |n: i32| (n as f64 * self.scale).round() as i32;
            let left = 241;
            let width = ((rect.right as f64 / self.scale) as i32 - left - 32).max(625);
            let bottom = (rect.bottom as f64 / self.scale) as i32;
            let cell = (width - 145) / 3;
            for control in self.controls.iter().filter(|control| GetParent(control.handle) == self.canvas) {
                ShowWindow(control.handle, SW_HIDE);
            }
            let place = |id, x, y, width, height| {
                canvas::move_control(self, self.handle(id), px(x), px(y), px(width), px(height));
                ShowWindow(self.handle(id), SW_SHOW);
            };
            place(529, 225, 10, width, 20);
            for (index, (label, id)) in [(505, TARGET), (506, ACCOUNT), (507, PASSWORD)].into_iter().enumerate() {
                let x = left + index as i32 * (cell + 12);
                place(label, x, 116, cell, 22);
                place(id, x, 146, cell, match id { TARGET => 65, ACCOUNT => 210, _ => 36 });
            }
            place(513, left + width - 106, 116, 106, 24);
            place(TIMEOUT, left + width - 106, 146, 106, 36);
            if self.page == crate::local_groups::PAGE {
                place(HINT, left, 222, width, 42);
                place(GROUP_LABEL, left, 275, 150, 22);
                place(GROUP_INPUT, left, 300, width - 134, 36);
                place(RUN, left + width - 122, 300, 122, 36);
                place(GROUP_USERS, left, 351, 125, 35);
                place(GROUP_ADMINS, left + 135, 351, 150, 35);
                place(GROUP_APPLY, left + 294, 351, 150, 35);
                place(CANCEL, left + width - 110, 351, 110, 35);
                place(STATUS, left, 400, width, 25);
                place(RESULT_TABLE, left, 432, width, (bottom - 449).max(210));
                for id in [GROUP_INPUT, GROUP_USERS, GROUP_ADMINS, GROUP_APPLY] {
                    EnableWindow(self.handle(id), (!self.busy) as i32);
                }
                return;
            }
            if self.page == UPDATE_PAGE {
                place(HINT, left, 222, width, 24);
                place(RUN, left, 254, 118, 36);
                place(SECONDARY, left + 130, 254, 118, 36);
                place(INSTALL_UPDATE, left + 260, 254, 150, 36);
                place(INSTALL_ALL_UPDATES, left + 422, 254, 168, 36);
                place(CANCEL, left + width - 110, 254, 110, 36);
                place(UPDATE_CONTEXT, left, 326, width, 20);
                place(UPDATE_TITLE, left, 348, width, 55);
                place(UPDATE_DETAIL, left, 406, width, 22);
                place(STATUS, left, 454, width, 22);
                place(RESULT_TABLE, left, 482, width, (bottom - 498).max(150));
                let first = px((width - 508).max(205)) as isize;
                SendMessageW(self.handle(RESULT_TABLE), LVM_SETCOLUMNWIDTH, 0, first);
                EnableWindow(self.handle(INSTALL_UPDATE), (!self.busy) as i32);
                EnableWindow(self.handle(INSTALL_ALL_UPDATES), (!self.busy) as i32);
                return;
            }
            place(HINT, left, 222, width, 46);
            if self.page == REGISTRY_PAGE {
                place(ROOT, left, 276, 218, 170);
                place(VIEW, left + 230, 276, 105, 145);
                place(UP, left + 347, 276, 80, 36);
                place(REGISTRY_PERMISSIONS, left + 439, 276, 100, 36);
                place(PATH, left, 324, width - 101, 36);
                place(RUN, left + width - 89, 324, 89, 36);
                place(EDIT, left, 374, 130, 36);
                place(DELETE_REGISTRY_VALUE, left + 142, 374, 130, 36);
            } else {
                place(SCOPE, left, 276, 240, 145);
                place(RUN, left + 252, 276, 130, 36);
            }
            let offset = if self.page == REGISTRY_PAGE { 46 } else { 0 };
            place(CANCEL, left + width - 110, 328 + offset, 110, 36);
            let status_x = if self.page == REGISTRY_PAGE { 284 } else { 142 };
            place(STATUS, left + status_x, 335 + offset, width - status_x - 120, 28);
            let height = (bottom - 398 - offset).max(210);
            if self.page == REGISTRY_PAGE {
                let tree_width = (width / 3).clamp(205, 310);
                place(REGISTRY_TREE, left, 379 + offset, tree_width, height);
                place(RESULT_TABLE, left + tree_width + 10, 379 + offset, width - tree_width - 10, height);
                EnableWindow(self.handle(REGISTRY_TREE), (!self.busy) as i32);
            } else {
                place(RESULT_TABLE, left, 379 + offset, width, height);
            }
            for id in [ROOT, PATH, VIEW, UP, EDIT, SCOPE, INSTALL_UPDATE, DELETE_REGISTRY_VALUE, REGISTRY_PERMISSIONS] {
                EnableWindow(self.handle(id), (!self.busy) as i32);
            }
        }
    }

    pub(super) fn registry_view(&self) -> u32 {
        if unsafe { SendMessageW(self.handle(VIEW), CB_GETCURSEL, 0, 0) } == 1 { 32 } else { 64 }
    }

    pub(super) fn policy_scope(&self) -> &str {
        if unsafe { SendMessageW(self.handle(SCOPE), CB_GETCURSEL, 0, 0) } == 1 { "computer" } else { "both" }
    }

    pub(super) fn registry_root(&self) {
        let index = unsafe { SendMessageW(self.handle(ROOT), CB_GETCURSEL, 0, 0) };
        if let Some(root) = crate::registry_editor::ROOTS.get(index as usize) { self.set(PATH, root); }
    }

    pub(super) fn registry_up(&mut self) {
        if self.busy { return; }
        let Some(path) = crate::registry_editor::canonical_path(&self.text(PATH)) else { return; };
        if let Some((parent, _)) = path.rsplit_once('\\') {
            self.set(PATH, parent);
            self.launch(None);
        }
    }

    pub(super) fn registry_open_selected(&mut self, delete: bool) {
        if self.busy { return; }
        let result = (|| -> Result<()> {
            let row = self.selected_record().ok_or("请先选中一个注册表子项或值。")?;
            let target = model::hosts(&self.text(TARGET))?;
            let path = row["path"].as_str().ok_or("请先读取注册表。")?;
            let name = row["data"]["name"].as_str().ok_or("请先选中一个注册表子项或值。")?;
            let view = self.registry_view();
            if target.len() != 1 || !row["computer"].as_str().is_some_and(|host| host.eq_ignore_ascii_case(&target[0]))
                || row["view"] != view || !crate::registry_editor::canonical_path(&self.text(PATH)).is_some_and(|input| path.eq_ignore_ascii_case(&input))
            {
                return Err("目标、路径或视图已变化，请先重新读取。".into());
            }
            if row["data"]["entry"] == "permission" {
                if delete || row["data"]["kind"] != "SDDL" { return Ok(()); }
                if !crate::registry_editor::editable_permissions(path) {
                    return Err("此路径的权限可查看。HKLM\\SOFTWARE 和 HKU\\SID 下的子项支持修改。".into());
                }
                let current = row["data"]["data"].as_str().ok_or("没有读取到权限描述符。")?;
                let expected = row["data"]["expected"].as_str().ok_or("请先读取权限。")?;
                let description = format!("{} · {view} 位\n{path}", target[0]);
                let fields = vec![crate::form::Field::text("所有者和访问控制（SDDL）", current)];
                let Some(values) = crate::form::show(self.window, "修改注册表项权限", &description, fields)? else {
                    return Ok(());
                };
                let value = values.into_iter().next().ok_or("未收到新的权限描述符。")?;
                if value.trim() != current {
                    let confirm = format!("{description}\n\n保存新的所有者和访问控制规则？继承规则可能影响子项。");
                    if unsafe { MessageBoxW(self.window, wide(&confirm).as_ptr(), wide("确认权限修改").as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } == IDYES {
                        let edit = crate::registry_editor::Edit { expected: expected.into(), ..Default::default() };
                        self.launch_operation(Some(crate::registry_editor::WRITE_PERMISSIONS), Some((edit, value)), Vec::new(), None);
                    }
                }
                return Ok(());
            }
            if row["data"]["entry"] == "key" {
                if delete { return Err("请选择一个注册表值。".into()); }
                self.set(PATH, &format!("{path}\\{name}"));
                self.launch(None);
                return Ok(());
            }
            let expected = row["data"]["expected"].as_str().ok_or("此值只读或无法安全编辑。HKCR 中的计算机类注册可从 HKLM\\Software\\Classes 浏览和修改。")?;
            let kind = row["data"]["kind"].as_u64().ok_or("未收到值类型。")? as u32;
            let current = row["data"]["data"].as_str().ok_or("未收到原值。")?;
            let label = if name.is_empty() { "(默认)" } else { name };
            let description = format!("{} · {view} 位 · {label} · {}\n{path}", target[0], crate::registry_editor::type_name(kind));
            let edit = crate::registry_editor::Edit { name: name.into(), kind, expected: expected.into() };
            if delete {
                let preview: String = current.chars().take(160).collect();
                let confirmation = format!("{description}\n\n当前数据 {preview:?}\n\n删除这个注册表值？");
                if unsafe { MessageBoxW(self.window, wide(&confirmation).as_ptr(), wide("确认删除注册表值").as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } == IDYES {
                    self.launch_operation(Some("registry-editor-delete"), Some((edit, String::new())), Vec::new(), None);
                }
                return Ok(());
            }
            let fields = vec![crate::form::Field::text("新数据", current)];
            if let Some(values) = crate::form::show(self.window, "修改注册表值", &description, fields)? {
                let value = values.into_iter().next().ok_or("未收到新数据。")?;
                if value != current {
                    let preview = |value: &str| {
                        let mut display: String = value.chars().take(160).collect();
                        if value.chars().nth(160).is_some() { display.push('…'); }
                        format!("{display:?}")
                    };
                    let confirmation = format!("{description}\n\n原数据 {}\n新数据 {}\n\n写入此值？", preview(current), preview(&value));
                    if unsafe { MessageBoxW(self.window, wide(&confirmation).as_ptr(), wide("确认注册表修改").as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } != IDYES {
                        return Ok(());
                    }
                    self.launch_operation(Some("registry-editor-write"), Some((edit, value)), Vec::new(), None);
                }
            }
            Ok(())
        })();
        if let Err(error) = result { self.set(STATUS, &error); }
    }

    pub(super) fn registry_tree_sync(&self, path: &str, entries: &[serde_json::Value]) {
        let tree = self.handle(REGISTRY_TREE);
        let roots = crate::registry_editor::ROOTS.map(|root| self.registry_tree_find_or_insert(TVI_ROOT, root));
        let mut parts = path.split('\\');
        let Some(index) = parts.next().and_then(|first| crate::registry_editor::ROOTS.iter().position(|root| root.eq_ignore_ascii_case(first))) else { return; };
        let mut parent = roots[index];
        for part in parts {
            let child = self.registry_tree_find_or_insert(parent, part);
            unsafe { SendMessageW(tree, TVM_EXPAND, TVE_EXPAND as usize, parent); }
            parent = child;
        }
        for entry in entries.iter().filter(|entry| entry["entry"] == "key") {
            if let Some(name) = entry["name"].as_str() {
                self.registry_tree_find_or_insert(parent, name);
            }
        }
        unsafe {
            SendMessageW(tree, TVM_EXPAND, TVE_EXPAND as usize, parent);
            SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, parent);
        }
    }

    fn registry_tree_find_or_insert(&self, parent: HTREEITEM, text: &str) -> HTREEITEM {
        let tree = self.handle(REGISTRY_TREE);
        unsafe {
            let mut child = if parent == TVI_ROOT { SendMessageW(tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0) }
                else { SendMessageW(tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, parent) };
            while child != 0 {
                let mut name = [0u16; 300];
                let mut data = TVITEMW { mask: TVIF_TEXT, hItem: child, pszText: name.as_mut_ptr(), cchTextMax: name.len() as i32, ..Default::default() };
                if SendMessageW(tree, TVM_GETITEMW, 0, &mut data as *mut _ as isize) != 0
                    && win::string(name.as_ptr()).eq_ignore_ascii_case(text) { return child; }
                child = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, child);
            }
        }
        let mut title = wide(text);
        let insert = TVINSERTSTRUCTW {
            hParent: parent, hInsertAfter: TVI_LAST,
            Anonymous: TVINSERTSTRUCTW_0 { item: TVITEMW { mask: TVIF_TEXT, pszText: title.as_mut_ptr(), ..Default::default() } },
        };
        unsafe { SendMessageW(self.handle(REGISTRY_TREE), TVM_INSERTITEMW, 0, &insert as *const _ as isize) }
    }

    pub(super) fn registry_tree_action(&mut self, context: bool) {
        if self.busy { return; }
        let tree = self.handle(REGISTRY_TREE);
        unsafe {
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            let mut client = point;
            ScreenToClient(tree, &mut client);
            let mut hit = TVHITTESTINFO { pt: client, ..Default::default() };
            let mut item = SendMessageW(tree, TVM_HITTEST, 0, &mut hit as *mut _ as isize);
            if item == 0 { return; }
            SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, item);
            let mut parts = Vec::new();
            while item != 0 {
                let mut name = [0u16; 300];
                let mut data = TVITEMW { mask: TVIF_TEXT, hItem: item, pszText: name.as_mut_ptr(), cchTextMax: name.len() as i32, ..Default::default() };
                if SendMessageW(tree, TVM_GETITEMW, 0, &mut data as *mut _ as isize) == 0 { return; }
                parts.push(win::string(name.as_ptr()));
                item = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_PARENT as usize, item);
            }
            parts.reverse();
            let path = parts.join("\\");
            let action = if context {
                let menu = CreatePopupMenu();
                if menu.is_null() { return; }
                AppendMenuW(menu, MF_STRING, 1, wide("读取此项").as_ptr());
                AppendMenuW(menu, MF_STRING, 2, wide("权限…").as_ptr());
                AppendMenuW(menu, MF_STRING, 3, wide("复制路径").as_ptr());
                let selected = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, 0, self.window, null());
                DestroyMenu(menu);
                selected
            } else { 1 };
            if action == 3 {
                let previous = self.text(PATH);
                let field = self.handle(PATH);
                self.set(PATH, &path);
                SendMessageW(field, EM_SETSEL, 0, -1);
                SendMessageW(field, WM_COPY, 0, 0);
                self.set(PATH, &previous);
                return;
            }
            if action != 0 {
                let current = model::hosts(&self.text(TARGET)).ok();
                if let Some((host, view)) = &self.registry_tree_context {
                    if !current.is_some_and(|hosts| hosts.len() == 1 && hosts[0].eq_ignore_ascii_case(host))
                        || u64::from(self.registry_view()) != *view {
                        self.set(STATUS, "目标电脑或视图已变化。请先用顶部路径读取，刷新目录树。");
                        return;
                    }
                }
                self.set(PATH, &path);
                if action == 2 {
                    self.launch(Some(crate::registry_editor::PERMISSIONS));
                } else {
                    self.launch(None);
                }
            }
        }
    }

    pub(super) fn registry_receipt(&mut self, data: &serde_json::Value) {
        let Some(entries) = data["data"]["entries"].as_array() else { return; };
        let path = &data["data"]["path"];
        let view = &data["data"]["view"];
        let page = REGISTRY_PAGE as usize;
        let tree_context = (data["computer"].as_str().unwrap_or_default().to_ascii_lowercase(), view.as_u64().unwrap_or_default());
        if self.registry_tree_context.as_ref() != Some(&tree_context) {
            unsafe { SendMessageW(self.handle(REGISTRY_TREE), TVM_DELETEITEM, 0, TVI_ROOT); }
            self.registry_tree_context = Some(tree_context);
        }
        self.registry_tree_sync(path.as_str().unwrap_or_default(), entries);
        self.records[page] = entries.iter().enumerate().filter(|(_, entry)| entry["entry"] != "key").map(|(index, entry)| serde_json::json!({
            "id": index.to_string(), "computer": data["computer"], "data": entry, "path": path, "view": view,
            "operation": data["operation"]
        })).collect();
        if self.records[page].is_empty() {
            self.records[page].push(serde_json::json!({"detail":"当前项没有子项或值。"}));
        }
        if let Some(path) = path.as_str() {
            self.set(PATH, path);
            if let Some(index) = crate::registry_editor::ROOTS.iter().position(|root| path.split('\\').next().is_some_and(|prefix| prefix.eq_ignore_ascii_case(root))) {
                unsafe { SendMessageW(self.handle(ROOT), CB_SETCURSEL, index, 0); }
            }
        }
    }

    pub(super) fn update_receipt(&mut self, data: serde_json::Value) {
        if data["operation"] == crate::windows_update::INSTALL {
            let stage = if data["data"]["rebootRequired"] == true && data["state"] == "成功" { "待重启" }
                else { data["state"].as_str().unwrap_or("结果待确认") };
            self.set(UPDATE_CONTEXT, &format!("安装更新 · {stage}"));
            self.set(UPDATE_DETAIL, data["detail"].as_str().unwrap_or_default());
        }
        let records = &mut self.records[UPDATE_PAGE as usize];
        records.retain(|row| row["id"] != data["id"]);
        if data["operation"] == crate::windows_update::INSTALL {
            if let Some(row) = records.iter_mut().find(|row| {
                row["computer"] == data["computer"]
                    && row["data"]["update"]["updateId"] == data["updateId"]
                    && row["data"]["update"]["revision"] == data["revision"]
            }) {
                row["state"] = if data["data"]["rebootRequired"] == true && data["state"] == "成功" {
                    serde_json::json!("待重启")
                } else {
                    data["state"].clone()
                };
                row["detail"] = data["detail"].clone();
                row["execution"] = data;
            } else {
                records.push(data);
            }
            return;
        }
        if let Some(updates) = data["data"]["updates"].as_array() {
            records.extend(updates.iter().enumerate().map(|(index, update)| serde_json::json!({
                "id": format!("{}-{index}", data["id"].as_str().unwrap_or_default()),
                "computer": data["computer"], "operation": data["operation"], "state":"可用",
                "data": {"update":update, "scope":data["data"]["scope"]}
            })));
        }
        records.push(data);
    }

    pub(super) fn update_card(&self, context: &str, title: &str, detail: &str) {
        self.set(UPDATE_CONTEXT, context);
        self.set(UPDATE_TITLE, title);
        self.set(UPDATE_DETAIL, detail);
    }

    pub(super) fn preview_selected_update(&self) {
        if self.busy || self.page != UPDATE_PAGE { return; }
        let selected = self.selected_update_rows();
        if selected.len() > 1 {
            self.update_card("所选更新", &format!("已选择 {} 项", selected.len()), "点击「安装所选更新」核对后提交。");
        } else if let Some(row) = selected.first() {
            let update = &row["data"]["update"];
            if let Some(title) = update["title"].as_str() {
                let target = row["computer"].as_str().unwrap_or_default();
                let kb = update["kb"].as_str().filter(|kb| !kb.is_empty()).map(|kb| format!(" · {kb}")).unwrap_or_default();
                let state = row["state"].as_str().unwrap_or_default();
                self.update_card("所选更新", title, &format!("{target}{kb} · {state}"));
            }
        }
    }

    pub(super) fn update_progress(&mut self, data: &serde_json::Value) {
        let operation = data["operation"].as_str().unwrap_or_default();
        let stage = data["data"]["phase"].as_str().or_else(|| data["state"].as_str()).unwrap_or("执行中");
        let detail = data["detail"].as_str().unwrap_or_default();
        if operation == crate::windows_update::INSTALL {
            if stage != "等待执行" {
                self.update_card(&format!("安装更新 · {stage}"), data["updateTitle"].as_str().unwrap_or("Windows 更新"),
                    &format!("{} · {detail}", data["computer"].as_str().unwrap_or_default()));
            }
            let records = &mut self.records[UPDATE_PAGE as usize];
            if let Some(row) = records.iter_mut().find(|row| {
                row["computer"] == data["computer"] && row["data"]["update"]["updateId"] == data["updateId"]
                    && row["data"]["update"]["revision"] == data["revision"]
            }) {
                row["state"] = serde_json::json!(stage);
            }
        } else {
            self.set(UPDATE_CONTEXT, if operation == crate::windows_update::OPTIONAL { "检查可选更新" } else { "检查普通更新" });
            self.set(UPDATE_DETAIL, &format!("{} · {detail}", data["computer"].as_str().unwrap_or_default()));
        }
    }

    pub(super) fn selected_update_rows(&self) -> Vec<serde_json::Value> {
        let shown = self.shown_records();
        let mut index = usize::MAX;
        let mut rows = Vec::new();
        loop {
            let next = unsafe { SendMessageW(self.handle(RESULT_TABLE), LVM_GETNEXTITEM, index, LVNI_SELECTED as isize) };
            if next < 0 { break; }
            index = next as usize;
            if let Some(row) = shown.get(index) { rows.push((*row).clone()); }
        }
        rows
    }

    pub(super) fn selected_update_ids(&self) -> Vec<String> {
        self.selected_update_rows().into_iter().filter_map(|row| row["id"].as_str().map(str::to_owned)).collect()
    }

    pub(super) fn restore_update_selection(&self, ids: &[String]) {
        unsafe {
            let list = self.handle(RESULT_TABLE);
            let clear = LVITEMW { stateMask:LVIS_SELECTED | LVIS_FOCUSED, ..zeroed() };
            SendMessageW(list, LVM_SETITEMSTATE, usize::MAX, (&clear as *const LVITEMW) as isize);
            for (index, row) in self.shown_records().iter().enumerate() {
                if row["id"].as_str().is_some_and(|id| ids.iter().any(|selected| selected == id)) {
                    let select = LVITEMW { stateMask:LVIS_SELECTED, state:LVIS_SELECTED, ..zeroed() };
                    SendMessageW(list, LVM_SETITEMSTATE, index, (&select as *const LVITEMW) as isize);
                }
            }
        }
    }

    pub(super) fn install_selected_updates(&mut self, all: bool) {
        if self.busy { return; }
        let result = (|| -> Result<()> {
            let targets = model::hosts(&self.text(TARGET))?;
            let rows = if all {
                self.shown_records().into_iter().filter(|row| row["operation"] == crate::windows_update::CHECK
                    && row["state"] == "可用" && installable_update(row)
                    && row["computer"].as_str().is_some_and(|host| targets.iter().any(|target| target.eq_ignore_ascii_case(host))))
                    .cloned().collect()
            } else { self.selected_update_rows() };
            if rows.is_empty() {
                return Err((if all {"请先检查普通更新，当前目标没有可安装的普通更新。"} else {"请至少选择一项更新。"}).into());
            }
            let mut selections = Vec::new();
            let mut licenses = std::collections::BTreeMap::new();
            let mut identities = std::collections::HashSet::new();
            let mut summary = Vec::new();
            for row in &rows {
                if !installable_update(row) { return Err("选中项包含汇总行或不可安装的更新，请调整选择。".into()); }
                let update = &row["data"]["update"];
                let id = update["updateId"].as_str().ok_or("请选中一条具体更新。")?;
                let revision = update["revision"].as_i64().and_then(|value| i32::try_from(value).ok()).filter(|value|*value>0).ok_or("缺少更新版本，请重新检查。")?;
                let target = row["computer"].as_str().ok_or("扫描结果缺少目标电脑。")?;
                if !targets.iter().any(|host| host.eq_ignore_ascii_case(target)) {
                    return Err("目标列表已变化，请重新检查更新。".into());
                }
                if !identities.insert((target.to_ascii_lowercase(), id.to_ascii_lowercase(), revision)) { continue; }
                let title = update["title"].as_str().unwrap_or(id);
                let kb = update["kb"].as_str().unwrap_or_default();
                let license_hash = if let Some(license) = update["eula"].as_str() {
                    if license.trim().is_empty() { return Err("未取得该更新的许可证文本。".into()); }
                    let hash = crate::windows_update::license_hash(license);
                    licenses.entry(hash.clone()).or_insert_with(|| (title, license));
                    hash
                } else { String::new() };
                let selection = SelectedUpdate { target:target.into(), id:id.into(), revision, license_hash, title:title.into(), kb:kb.into() };
                let mut validation = Request::default();
                selection.apply(&mut validation);
                crate::windows_update::validate_selection(&validation)?;
                let kind = update["kind"].as_str().unwrap_or_default();
                summary.push(format!("{target}  {kind}  {title}  {kb}"));
                selections.push(selection);
            }
            for (_, (title, license)) in licenses {
                summary.push(format!("\r\n许可证　{title}\r\n{license}"));
            }
            let instruction = format!("将下载并安装 {} 项更新。同一台电脑上的更新逐项执行。确认即接受下方列出的许可证。", selections.len());
            let Some(_) = crate::form::show(self.window, "确认安装 Windows 更新", &instruction,
                vec![crate::form::Field::memo(&summary.join("\r\n"))])? else { return Ok(()); };
            self.launch_operation(Some(crate::windows_update::INSTALL), None, selections, None);
            Ok(())
        })();
        if let Err(error) = result { self.set(STATUS, &error); }
    }
}
