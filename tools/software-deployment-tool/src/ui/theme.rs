use super::*;

pub const INK: u32 = rgb(23, 41, 61);
pub const MUTED: u32 = rgb(79, 101, 123);
pub const SIDEBAR: u32 = rgb(242, 247, 252);
pub const CANVAS: u32 = rgb(238, 244, 249);
pub const WHITE: u32 = rgb(255, 255, 255);
pub const BORDER: u32 = rgb(212, 224, 234);
pub const ACCENT: u32 = rgb(16, 89, 161);
pub const ACCENT_PRESSED: u32 = rgb(12, 64, 124);
pub const SELECTED: u32 = rgb(222, 237, 252);
pub const PANEL: u32 = rgb(229, 241, 253);
pub const STRIPE: u32 = rgb(246, 249, 252);
pub const NIGHT: u32 = rgb(23, 45, 72);
const ALERT: u32 = rgb(151, 39, 54);
const ALERT_SURFACE: u32 = rgb(255, 242, 245);
const SUCCESS: u32 = rgb(0, 99, 75);
const SUCCESS_SURFACE: u32 = rgb(231, 249, 240);

const fn rgb(red: u32, green: u32, blue: u32) -> u32 { red | green << 8 | blue << 16 }

pub fn row_tone(state: &str) -> isize {
    if ["失败", "拒绝", "待确认"].iter().any(|label| state.contains(label)) { 2 }
    else if ["安装中", "下载中", "执行中", "排队", "等待执行", "核对中", "取消中"].iter().any(|label| state.contains(label)) { 1 }
    else if matches!(state, "成功" | "已安装" | "待重启") { 3 }
    else { 0 }
}

pub fn table_draw(row: &mut NMLVCUSTOMDRAW) -> LRESULT {
    match row.nmcd.dwDrawStage {
        CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW as isize,
        CDDS_ITEMPREPAINT => {
            if row.nmcd.uItemState & (CDIS_SELECTED | CDIS_HOT) == 0 {
                let (text, background) = match row.nmcd.lItemlParam {
                    1 => (ACCENT_PRESSED, PANEL),
                    2 => (ALERT, ALERT_SURFACE),
                    3 => (SUCCESS, SUCCESS_SURFACE),
                    _ if row.nmcd.dwItemSpec % 2 == 1 => (INK, STRIPE),
                    _ => (INK, WHITE),
                };
                row.clrText = text;
                row.clrTextBk = background;
            }
            CDRF_DODEFAULT as isize
        },
        _ => CDRF_DODEFAULT as isize,
    }
}
