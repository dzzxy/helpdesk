use super::*;
use std::{collections::HashMap,sync::mpsc,time::Duration};
pub(super) const MESSAGE:u32=WM_APP+25;
use serde_json::Value;

pub(super) struct Selection {
    pub id: u32,
    pub account: String,
    pub rows: Vec<Value>,
}

type Selections = HashMap<String, Selection>;
pub(super) struct Prompt {
    pub rows: Vec<(String, Vec<Value>)>,
    pub explicit: bool,
    pub reply: mpsc::Sender<Result<Selections>>,
}

fn selection(rows: Vec<Value>, index: usize) -> Result<Selection> {
    let row = rows.get(index).ok_or("未选择有效登录会话。")?;
    let id = row["sessionId"].as_u64().ok_or("无效的会话 ID。")? as u32;
    let account = row["account"].as_str().ok_or("未收到会话账号。")?.to_owned();
    Ok(Selection { id, account, rows })
}
pub(super) fn select(window:usize,targets:&[String],credentials:&Credentials,request:&Request,cancel:&AtomicBool,report:&Reporter)->Result<Selections>{
    let explicit = matches!(request.operation.as_str(), "install" | "run" | "bcu-uninstall" |
        "elevation-create" | "elevation-preview" | "elevation-discover" | "elevation-approve")
        || request.operation == "distribute" && request.distribution.destination_preset.starts_with("User");
    let legacy = request.operation == "policy-update" && request.value == "both"
        || matches!(request.operation.as_str(), "registry-editor-browse" | crate::registry_editor::PERMISSIONS)
            && crate::registry_editor::current_user_path(&request.key);
    if !(explicit || legacy)||request.session!=0{return Ok(HashMap::new());}
    use std::sync::{Mutex,atomic::AtomicUsize};
    let next=AtomicUsize::new(0);let collected=Mutex::new(Vec::new());
    std::thread::scope(|scope|{for _ in 0..4.min(targets.len()){scope.spawn(||{
        let _identity=match crate::win::NetworkIdentity::new(credentials){Ok(identity)=>identity,Err(error)=>{report(error);return;}};
        loop{
            if cancel.load(Ordering::Relaxed){break;}let index=next.fetch_add(1,Ordering::Relaxed);let Some(host)=targets.get(index)else{break;};
            let scope = if explicit { "已登录会话（含已断开）" } else { "活动登录用户" };
            report(format!("{host}：自动检测目标{scope}…"));
            let sessions=match win::sessions(Some(host)){Ok(value)=>value,Err(error)=>{report(format!("{host}：会话预检失败：{error}"));continue;}};
            let choices = sessions.as_array().into_iter().flatten()
                .filter(|row| win::logged_on_session(row) && (explicit || row["state"] == "Active"))
                .cloned().collect::<Vec<_>>();
            if let Ok(mut result)=collected.lock(){result.push((index,host.clone(),choices));}
        }
    });}});
    if cancel.load(Ordering::Relaxed){return Err("已取消会话选择。".into());}
    let mut collected=collected.into_inner().map_err(|_|"会话检测状态异常。")?;collected.sort_by_key(|(index,_,_)|*index);
    let mut selected=HashMap::new();let mut rows=Vec::new();
    for (_,host,choices) in collected {
        match choices.as_slice() {
            [choice] if !explicit || choice["state"] == "Active" => { selected.insert(host, selection(choices, 0)?); }
            [] => (),
            _ => rows.push((host, choices)),
        }
    }
    for group in rows.chunks(6){
        let (sender,receiver)=mpsc::channel();let pointer=Box::into_raw(Box::new(Prompt{rows:group.to_vec(),explicit,reply:sender}));
        if unsafe{PostMessageW(window as HWND,MESSAGE,0,pointer as isize)}==0{unsafe{drop(Box::from_raw(pointer));}return Err("无法显示会话选择窗口。".into());}
        loop{
            if cancel.load(Ordering::Relaxed){return Err("已取消会话选择。".into());}
            match receiver.recv_timeout(Duration::from_millis(100)){Ok(result)=>{selected.extend(result?);break;},Err(mpsc::RecvTimeoutError::Timeout)=>(),Err(_)=>return Err("会话选择窗口已经关闭。".into())}
        }
    }
    Ok(selected)
}
pub(super) fn show(owner:HWND,prompt:Prompt,closing:bool){
    let outcome=if closing{Err("窗口正在关闭。".into())}else{(||->Result<Selections>{
        let fields=prompt.rows.iter().map(|(host,choices)|{
            let mut labels = Vec::new();
            if prompt.explicit { labels.push("请选择登录会话".to_owned()); }
            for row in choices {
                let account = row["account"].as_str().unwrap_or_default();
                let state = win::session_state_label(row["state"].as_str().unwrap_or_default());
                labels.push(if prompt.explicit { format!("{account} · 会话 {} · {state}", row["sessionId"]) }
                    else { format!("{account} · 会话 {}", row["sessionId"]) });
            }
            let labels = labels.iter().map(String::as_str).collect::<Vec<_>>();
            crate::form::Field::choice(host, &labels, 0)
        }).collect();
        let hint = if prompt.explicit { "请选择本次操作的使用者。若任务需要用户操作桌面，请先恢复所选会话的连接。" }
            else { "以下电脑有多个活动会话。为每台电脑选择本次操作的使用者；只有一个活动会话的电脑已自动选择。" };
        let Some(values)=crate::form::show(owner,"选择目标登录会话",hint,fields)?else{return Err("已取消会话选择，未下发本批操作。".into());};
        prompt.rows.iter().zip(values).map(|((host,choices),value)|{
            let index=value.parse::<usize>().map_err(|_|"未选择有效登录会话。")?;
            let index = index.checked_sub(usize::from(prompt.explicit)).ok_or("请为每台电脑选择登录会话。")?;
            Ok((host.clone(), selection(choices.clone(), index)?))
        }).collect()
    })()};let _=prompt.reply.send(outcome);
}
