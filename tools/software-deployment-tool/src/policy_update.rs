use crate::{admin, model::{Request, Result}, win::{self, Handle}};
use serde_json::{Value, json};
use std::{path::Path, process::{Command, Stdio}, os::windows::process::CommandExt, ptr::null_mut, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::*, System::{RemoteDesktop::WTSQueryUserToken, Threading::*}};

pub fn active_session(selected: u32) -> Result<u32> {
    let sessions = win::sessions(None)?;
    let active: Vec<_> = sessions.as_array().into_iter().flatten()
        .filter(|row| row["state"] == "Active")
        .filter_map(|row| row["sessionId"].as_u64().and_then(|id| u32::try_from(id).ok()).filter(|id| *id != 0))
        .collect();
    match (selected, active.as_slice()) {
        (0, [session]) => Ok(*session),
        (0, []) => Err("目标电脑没有活动登录用户。".into()),
        (0, _) => Err("目标电脑有多个活动用户，请检测登录会话并选择一位用户。".into()),
        (id, sessions) if sessions.contains(&id) => Ok(id),
        _ => Err("已选择的登录会话不再活动，请重新检测。".into()),
    }
}

fn computer_update(program: &str, cancel: &Path, deadline: Instant) -> Result<u32> {
    let mut child = win::io(Command::new(program).args(["/force", "/target:computer", "/wait:-1"])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW).spawn())?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code().map(|code| code as u32).ok_or("未收到计算机策略退出码。".into()),
            Ok(None) if !cancel.exists() && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().map_or_else(|| "计算机策略刷新已取消或超时，实际应用结果待确认。".into(), |error| error.to_string()));
            }
        }
    }
}

fn user_update(program: &str, directory: &str, session: u32, cancel: &Path, deadline: Instant) -> Result<u32> {
    admin::privilege("SeTcbPrivilege")?;
    admin::privilege("SeAssignPrimaryTokenPrivilege")?;
    admin::privilege("SeIncreaseQuotaPrivilege")?;
    let mut token = null_mut();
    unsafe { win::check(WTSQueryUserToken(session, &mut token), "无法打开活动用户会话")?; }
    let token = Handle(token);
    let job = admin::Job::new()?;
    let process = admin::spawn_hidden_as(token.0, program, "/force /target:user /wait:-1", directory)?;
    if let Err(error) = job.assign(process.handle.0) {
        unsafe { TerminateProcess(process.handle.0, 1); }
        return Err(error);
    }
    process.resume()?;
    loop {
        match unsafe { WaitForSingleObject(process.handle.0, 200) } {
            WAIT_OBJECT_0 => {
                let mut code = 0;
                unsafe { win::check(GetExitCodeProcess(process.handle.0, &mut code), "无法读取用户策略退出码")?; }
                return Ok(code);
            }
            WAIT_TIMEOUT if !cancel.exists() && Instant::now() < deadline => (),
            WAIT_TIMEOUT => return Err("用户策略刷新已取消或超时，实际应用结果待确认。".into()),
            _ => return Err(win::error("等待用户策略刷新失败")),
        }
    }
}

pub fn run(request: &Request, directory: &Path) -> Result<Value> {
    request.validate()?;
    let cancel = directory.join("cancel.signal");
    if cancel.exists() { return Err("组策略刷新已取消。".into()); }
    let program = crate::worker::expand("%SystemRoot%\\System32\\gpupdate.exe");
    let working_directory = Path::new(&program).parent().and_then(Path::to_str).ok_or("无法确定系统目录。")?;
    let deadline = Instant::now() + Duration::from_secs(request.timeout as u64);
    let session = (request.value == "both").then(|| active_session(request.session));
    let computer = computer_update(&program, &cancel, deadline);
    let user = session.map(|session| session.and_then(|session| {
        if cancel.exists() || Instant::now() >= deadline { return Err("任务已取消或超时，用户策略尚未启动。".into()); }
        user_update(&program, working_directory, session, &cancel, deadline)
    }));
    let status = |result: &Result<u32>| match result {
        Ok(0) => "成功".into(),
        Ok(code) => format!("失败，退出码 {code}"),
        Err(error) => error.clone(),
    };
    let computer_ok = matches!(computer, Ok(0));
    let user_ok = user.as_ref().is_none_or(|result| matches!(result, Ok(0)));
    let message = match &user {
        Some(user) => format!("计算机策略 {}。用户策略 {}。", status(&computer), status(user)),
        None => format!("计算机策略 {}。", status(&computer)),
    };
    let state = if cancel.exists() { "Cancelled" }
        else if computer_ok && user_ok { "Succeeded" }
        else if computer_ok || matches!(user, Some(Ok(0))) { "PartialSuccess" }
        else if Instant::now() >= deadline { "Unconfirmed" }
        else { "Failed" };
    Ok(json!({"state":state,"message":message,"computerExitCode":computer.ok(),"userExitCode":user.and_then(Result::ok)}))
}
