//! 設定欄と未保存の編集内容を所有する。未編集の表示方法だけ実行状態に追従する。
use super::{
    commands::{queue, Command},
    native::{font, title, wide, WindowClass},
};
use crate::{
    catalog::{application_choices, device_choices},
    config::{Mode, OverlayMode, Settings},
    key_binding::{
        default_hotkeys, key_choices, Hotkey, KeyMode, ModifierSide, HOTKEY_COUNT, HOTKEY_LABELS,
    },
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    time::{Duration, Instant},
};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        UI::{Controls::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};
const TOKEN_EDIT: i32 = 332;
const TOKEN_SHOW: i32 = 356;
const TOKEN_COPY: i32 = 357;
const TAB_NAMES: [&str; 2] = ["基本設定", "キー設定"];

fn mark_label(label: HWND, changed: bool) {
    let caption = text(label);
    if changed != caption.ends_with('＊') {
        if changed {
            set_text(label, &format!("{caption}＊"));
        } else {
            set_text(label, caption.trim_end_matches('＊'));
        }
    }
}

fn set_token_mask(owner: HWND, masked: bool) {
    unsafe {
        if let Ok(edit) = GetDlgItem(Some(owner), TOKEN_EDIT) {
            SendMessageW(
                edit,
                EM_SETPASSWORDCHAR,
                Some(WPARAM(if masked { 0x25cf } else { 0 })),
                None,
            );
            let _ = InvalidateRect(Some(edit), None, true);
        }
        if let Ok(button) = GetDlgItem(Some(owner), TOKEN_SHOW) {
            set_text(button, if masked { "表示" } else { "隠す" });
        }
    }
}

fn copy_token(owner: HWND, write: impl FnOnce(HWND, &[u16]) -> bool) -> bool {
    let Ok(edit) = (unsafe { GetDlgItem(Some(owner), TOKEN_EDIT) }) else {
        return false;
    };
    write(owner, &wide(&text(edit).trim()))
}

fn token_copy_tooltip(owner: HWND, instance: windows::Win32::Foundation::HINSTANCE) {
    unsafe {
        let Ok(button) = GetDlgItem(Some(owner), TOKEN_COPY) else {
            return;
        };
        let Ok(tip) = CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            PCWSTR::null(),
            WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            Some(owner),
            None,
            Some(instance),
            None,
        ) else {
            return;
        };
        let info = TTTOOLINFOW {
            cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
            uFlags: TTF_IDISHWND | TTF_SUBCLASS,
            hwnd: owner,
            uId: button.0 as usize,
            lpszText: PWSTR(
                windows::core::w!(
                    "編集中の値をコピー。未適用の値は適用するまで接続に使われません。"
                )
                .0
                .cast_mut(),
            ),
            ..Default::default()
        };
        SendMessageW(
            tip,
            TTM_ADDTOOLW,
            None,
            Some(LPARAM(&info as *const _ as isize)),
        );
    }
}

fn clipboard_write(owner: HWND, value: &[u16]) -> bool {
    clipboard_write_impl(owner, value, false)
}

fn clipboard_write_impl(owner: HWND, value: &[u16], require_empty: bool) -> bool {
    use windows::Win32::{
        Foundation::{GlobalFree, HANDLE},
        System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT},
    };
    unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(value)) else {
            return false;
        };
        let data = GlobalLock(memory).cast::<u16>();
        if data.is_null() {
            let _ = GlobalFree(Some(memory));
            return false;
        }
        std::ptr::copy_nonoverlapping(value.as_ptr(), data, value.len());
        let _ = GlobalUnlock(memory);
        if OpenClipboard(Some(owner)).is_err() {
            let _ = GlobalFree(Some(memory));
            return false;
        }
        let ok = (!require_empty || CountClipboardFormats() == 0)
            && EmptyClipboard().is_ok()
            && SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))).is_ok();
        let _ = CloseClipboard();
        if !ok {
            let _ = GlobalFree(Some(memory));
        }
        ok
    }
}

const SETTINGS_CLASS: &str = "VoiceMixerSpkSettingsV1";
const SETTINGS_WIDTH: i32 = 840;
const SETTINGS_HEIGHT: i32 = 612;
const CONTENT_OFFSET: i32 = 72;
const HOTKEY_BASE: usize = 1000;
const APPLICATION_CONTROL: usize = 302;
const BACKEND_CONTROL: usize = 365;
use crate::config::OutputBackend;
const TAB: usize = 12;
const BROWSER_HELP: usize = 350;
const BROWSER_SETUP_HELP: usize = 352;
const REPOSITORY_LINK: usize = 353;
const SEPARATOR_STYLE: u32 = 0x10; // Win32 SS_ETCHEDHORZ
unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_DRAWITEM if l.0 != 0 => {
            let item = unsafe { &*(l.0 as *const DRAWITEMSTRUCT) };
            if matches!(
                item.CtlID as usize,
                BROWSER_HELP | BROWSER_SETUP_HELP | REPOSITORY_LINK
            ) {
                draw_help_link(item);
                return LRESULT(1);
            }
        }
        WM_SETCURSOR
            if matches!(
                unsafe { GetDlgCtrlID(HWND(w.0 as *mut _)) } as usize,
                BROWSER_HELP | BROWSER_SETUP_HELP | REPOSITORY_LINK
            ) =>
        {
            unsafe {
                if let Ok(cursor) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(Some(cursor));
                }
            }
            return LRESULT(1);
        }
        WM_NOTIFY if l.0 != 0 => {
            let header = unsafe { &*(l.0 as *const NMHDR) };
            if header.idFrom == TAB && header.code == TCN_SELCHANGE {
                match unsafe { SendMessageW(header.hwndFrom, TCM_GETCURSEL, None, None).0 } {
                    0 => queue(Command::BasicPage),
                    1 => queue(Command::KeyPage),
                    _ => {}
                }
                return LRESULT(0);
            }
        }
        WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => set_token_mask(hwnd, true),
        WM_CLOSE => {
            set_token_mask(hwnd, true);
            queue(Command::Cancel);
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = w.0 & 0xffff;
            let notification = w.0 >> 16;
            // 通知が続いてもメッセージ処理後に一度だけ再比較する。
            if [
                BN_CLICKED as usize,
                CBN_SELCHANGE as usize,
                EN_CHANGE as usize,
            ]
            .contains(&notification)
            {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
                }
            }
            if notification == 0 {
                if id == TOKEN_SHOW as usize {
                    if let Ok(edit) = unsafe { GetDlgItem(Some(hwnd), TOKEN_EDIT) } {
                        let visible =
                            unsafe { SendMessageW(edit, EM_GETPASSWORDCHAR, None, None).0 } == 0;
                        set_token_mask(hwnd, visible);
                    }
                    return LRESULT(0);
                }
                if id == TOKEN_COPY as usize {
                    let ok = copy_token(hwnd, clipboard_write);
                    if let Ok(message) = unsafe { GetDlgItem(Some(hwnd), 334) } {
                        set_text(
                            message,
                            if ok {
                                "コピーしました"
                            } else {
                                "コピーできませんでした"
                            },
                        );
                    }
                    return LRESULT(0);
                }
                if (345..=347).contains(&id) {
                    queue(Command::InputChanged);
                    return LRESULT(0);
                }
                if (HOTKEY_BASE..HOTKEY_BASE + HOTKEY_COUNT * 10).contains(&id)
                    && (id - HOTKEY_BASE) % 10 == 0
                {
                    queue(Command::KeyChanged);
                    return LRESULT(0);
                }
                let command = match id {
                    1 => {
                        set_token_mask(hwnd, true);
                        Some(Command::Save)
                    }
                    2 => {
                        set_token_mask(hwnd, true);
                        Some(Command::Cancel)
                    }
                    BROWSER_HELP => Some(Command::BrowserInstallHelp),
                    BROWSER_SETUP_HELP => Some(Command::BrowserSetupHelp),
                    REPOSITORY_LINK => Some(Command::OpenRepository),
                    _ => Command::from_id(id),
                };
                if let Some(command) = command {
                    queue(command);
                }
            } else if notification == CBN_SELCHANGE as usize
                && (BACKEND_CONTROL..BACKEND_CONTROL + 2).contains(&id)
            {
                queue(Command::OutputBackendChanged);
            } else if notification == CBN_SELCHANGE as usize && id == APPLICATION_CONTROL {
                queue(Command::AppChanged);
            } else if notification == CBN_SELCHANGE as usize
                && (HOTKEY_BASE + 5..HOTKEY_BASE + HOTKEY_COUNT * 10).contains(&id)
                && (id - HOTKEY_BASE - 5) % 10 == 0
            {
                if let Ok(combo) = unsafe { GetDlgItem(Some(hwnd), id as i32) } {
                    if selected(combo) == 0 {
                        if let Ok(enabled) = unsafe { GetDlgItem(Some(hwnd), id as i32 - 5) } {
                            check(enabled, false);
                        }
                    }
                }
                queue(Command::KeyChanged);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}
fn draw_help_link(item: &DRAWITEMSTRUCT) {
    unsafe {
        let saved = SaveDC(item.hDC);
        FillRect(item.hDC, &item.rcItem, GetSysColorBrush(COLOR_BTNFACE));
        let font = SendMessageW(item.hwndItem, WM_GETFONT, None, None);
        SelectObject(item.hDC, HGDIOBJ(font.0 as *mut _));
        SetBkMode(item.hDC, TRANSPARENT);
        let color = if item.itemState.0 & ODS_DISABLED.0 != 0 {
            COLORREF(GetSysColor(COLOR_GRAYTEXT))
        } else {
            COLORREF(0x00aa4400)
        };
        SetTextColor(item.hDC, color);
        let mut value: Vec<u16> = text(item.hwndItem).encode_utf16().collect();
        let mut rect = item.rcItem;
        rect.left += 3;
        DrawTextW(
            item.hDC,
            &mut value,
            &mut rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let mut size = windows::Win32::Foundation::SIZE::default();
        let _ = GetTextExtentPoint32W(item.hDC, &value, &mut size);
        let pen = CreatePen(PS_SOLID, 1, color);
        let old = SelectObject(item.hDC, pen.into());
        let y = (rect.top + rect.bottom + size.cy) / 2 - 2;
        let _ = MoveToEx(item.hDC, rect.left, y, None);
        let _ = LineTo(item.hDC, rect.left + size.cx, y);
        SelectObject(item.hDC, old);
        let _ = DeleteObject(pen.into());
        if item.itemState.0 & ODS_FOCUS.0 != 0 {
            let _ = DrawFocusRect(item.hDC, &item.rcItem);
        }
        let _ = RestoreDC(item.hDC, saved);
    }
}
fn text(hwnd: HWND) -> String {
    unsafe {
        let mut buffer = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
        let len = GetWindowTextW(hwnd, &mut buffer);
        String::from_utf16_lossy(&buffer[..len as usize])
    }
}
fn set_text(hwnd: HWND, value: &str) {
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide(value).as_ptr()));
    }
}
fn selected(hwnd: HWND) -> usize {
    unsafe { SendMessageW(hwnd, CB_GETCURSEL, None, None).0 as usize }
}
fn checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, None, None).0 == 1 }
}
fn check(hwnd: HWND, value: bool) {
    unsafe {
        SendMessageW(hwnd, BM_SETCHECK, Some(WPARAM(value as usize)), None);
    }
}
const MODIFIER_CHOICES: [&str; 5] = ["不要", "左", "右", "左|右", "左&右"];
fn modifier_index(enabled: bool, side: ModifierSide) -> usize {
    match (enabled, side) {
        (false, _) => 0,
        (true, ModifierSide::Left) => 1,
        (true, ModifierSide::Right) => 2,
        (true, ModifierSide::Either) => 3,
        (true, ModifierSide::Both) => 4,
    }
}
fn read_modifier(hwnd: HWND) -> (bool, ModifierSide) {
    match selected(hwnd) {
        1 => (true, ModifierSide::Left),
        2 => (true, ModifierSide::Right),
        3 => (true, ModifierSide::Either),
        4 => (true, ModifierSide::Both),
        _ => (false, ModifierSide::Either),
    }
}
fn combo_items(hwnd: HWND, values: impl IntoIterator<Item = String>, index: usize) {
    unsafe {
        SendMessageW(hwnd, CB_RESETCONTENT, None, None);
        for value in values {
            SendMessageW(
                hwnd,
                CB_ADDSTRING,
                None,
                Some(LPARAM(wide(&value).as_ptr() as isize)),
            );
        }
        SendMessageW(hwnd, CB_SETCURSEL, Some(WPARAM(index)), None);
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            SendMessageW(
                hwnd,
                CB_SETDROPPEDWIDTH,
                Some(WPARAM((rect.right - rect.left) as usize)),
                None,
            );
        }
    }
}
pub(super) struct SettingsWindow {
    hwnd: HWND,
    basic_labels: [HWND; 5],
    key_labels: [HWND; HOTKEY_COUNT],
    marked_tabs: Cell<[bool; 2]>,
    font: HFONT,
    base: Settings,
    keys: [[HWND; 7]; HOTKEY_COUNT],
    devices: [HWND; 3],
    device_values: [Vec<(String, String)>; 3],
    app: HWND,
    app_detail: HWND,
    app_values: Vec<(PathBuf, String)>,
    outputs: [HWND; 2],
    output_backends: [HWND; 2],
    asio_devices: [HWND; 2],
    wdm_devices: [HWND; 2],
    asio_values: [Vec<String>; 2],
    wdm_values: [Vec<String>; 2],
    asio_channels: [[HWND; 2]; 2],
    asio_channel_labels: [[HWND; 2]; 2],
    route_labels: [HWND; 2],
    route_preview: RefCell<Option<(String, Instant)>>,
    route_note: RefCell<String>,
    operation_message: RefCell<String>,
    inputs: [HWND; 3],
    input_controls: RefCell<[Vec<HWND>; 3]>,
    building_input: Cell<usize>,
    port: HWND,
    token: HWND,
    stream: HWND,
    overlay: HWND,
    overlay_edited: bool,
    startup: HWND,
    labels: [HWND; 2],
    pages: RefCell<[Vec<HWND>; 2]>,
    building_page: Cell<usize>,
    tab: HWND,
    applying: Cell<bool>,
    message: HWND,
    _class: WindowClass,
}
impl SettingsWindow {
    pub(super) fn new(settings: &Settings, icon: HICON, warning: &str) -> Result<Self, String> {
        unsafe {
            let class = WindowClass::register(
                SETTINGS_CLASS,
                Some(settings_proc),
                HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut _),
            )?;
            let instance = class.instance();
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: SETTINGS_WIDTH,
                bottom: SETTINGS_HEIGHT,
            };
            AdjustWindowRectEx(&mut rect, style, false, WS_EX_CONTROLPARENT)
                .map_err(|e| e.to_string())?;
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                PCWSTR(wide(SETTINGS_CLASS).as_ptr()),
                PCWSTR(wide(&title()).as_ptr()),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .map_err(|e| e.to_string())?;
            let mut s = Self {
                hwnd,
                basic_labels: [HWND::default(); 5],
                key_labels: [HWND::default(); HOTKEY_COUNT],
                marked_tabs: Cell::new([false; 2]),
                font: font(16),
                base: settings.clone(),
                keys: [[HWND::default(); 7]; HOTKEY_COUNT],
                devices: [HWND::default(); 3],
                device_values: std::array::from_fn(|_| Vec::new()),
                app: HWND::default(),
                app_detail: HWND::default(),
                app_values: Vec::new(),
                outputs: [HWND::default(); 2],
                output_backends: [HWND::default(); 2],
                asio_devices: [HWND::default(); 2],
                wdm_devices: [HWND::default(); 2],
                asio_values: std::array::from_fn(|_| Vec::new()),
                wdm_values: std::array::from_fn(|_| Vec::new()),
                asio_channels: [[HWND::default(); 2]; 2],
                asio_channel_labels: [[HWND::default(); 2]; 2],
                route_labels: [HWND::default(); 2],
                route_preview: RefCell::new(None),
                route_note: RefCell::new(String::new()),
                operation_message: RefCell::new(warning.into()),
                inputs: [HWND::default(); 3],
                input_controls: RefCell::new(std::array::from_fn(|_| Vec::new())),
                building_input: Cell::new(3),
                port: HWND::default(),
                token: HWND::default(),
                stream: HWND::default(),
                overlay: HWND::default(),
                overlay_edited: false,
                startup: HWND::default(),
                labels: [HWND::default(); 2],
                pages: RefCell::new(std::array::from_fn(|_| Vec::new())),
                building_page: Cell::new(2),
                tab: HWND::default(),
                applying: Cell::new(false),
                message: HWND::default(),
                _class: class,
            };
            for size in [ICON_SMALL, ICON_BIG] {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(size as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
            if !InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_TAB_CLASSES,
            })
            .as_bool()
            {
                return Err("設定タブを初期化できません".into());
            }
            s.tab = s.control(
                "SysTabControl32",
                "",
                TCS_FIXEDWIDTH | WS_CLIPSIBLINGS.0,
                TAB,
                10,
                12,
                820,
                476,
            )?;
            SendMessageW(s.tab, TCM_SETITEMSIZE, None, Some(LPARAM((32 << 16) | 145)));
            for (index, name) in TAB_NAMES.iter().enumerate() {
                let mut name = wide(name);
                let item = TCITEMW {
                    mask: TCIF_TEXT,
                    pszText: PWSTR(name.as_mut_ptr()),
                    ..Default::default()
                };
                if SendMessageW(
                    s.tab,
                    TCM_INSERTITEMW,
                    Some(WPARAM(index)),
                    Some(LPARAM(&item as *const _ as isize)),
                )
                .0 == -1
                {
                    return Err("設定タブを作成できません".into());
                }
            }
            s.building_page.set(0);
            s.basic_labels[0] = s.label("オーバーレイ表示", 20, 59, 165)?;
            s.overlay = s.combo(333, 190, 56, 622)?;
            combo_items(
                s.overlay,
                ["オフ", "数秒表示", "常時表示"].map(str::to_owned),
                match settings.overlay_mode {
                    OverlayMode::Off => 0,
                    OverlayMode::Brief => 1,
                    OverlayMode::Always => 2,
                },
            );
            s.basic_labels[1] = s.label("ログイン時のモード", 20, 97, 165)?;
            s.startup = s.combo(335, 190, 94, 622)?;
            combo_items(
                s.startup,
                [
                    "前回のモード",
                    "再生デバイス",
                    "アプリ",
                    "ブラウザ",
                    "送信停止",
                ]
                .map(str::to_owned),
                match settings.startup_mode {
                    None => 0,
                    Some(Mode::Device) => 1,
                    Some(Mode::Application) => 2,
                    Some(Mode::Browser) => 3,
                    Some(Mode::Stopped) => 4,
                },
            );
            s.inputs[0] = s.control(
                "BUTTON",
                "入力スピーカーを使用する",
                BS_AUTOCHECKBOX as u32,
                345,
                20,
                132,
                350,
                28,
            )?;
            check(s.inputs[0], settings.input_enabled[0]);
            s.control(
                "BUTTON",
                "再読込",
                BS_PUSHBUTTON as u32,
                Command::Refresh as usize,
                700,
                132,
                112,
                28,
            )?;
            s.building_input.set(0);
            s.devices[0] = s.combo(301, 20, 164, 792)?;
            s.building_input.set(3);
            s.inputs[1] = s.control(
                "BUTTON",
                "入力アプリを使用する",
                BS_AUTOCHECKBOX as u32,
                346,
                20,
                198,
                350,
                28,
            )?;
            check(s.inputs[1], settings.input_enabled[1]);
            s.building_input.set(1);
            s.app = s.combo(APPLICATION_CONTROL, 20, 228, 792)?;
            s.app_detail = s.control(
                "EDIT",
                "",
                ES_READONLY as u32 | ES_AUTOHSCROLL as u32,
                303,
                20,
                262,
                792,
                25,
            )?;
            s.building_input.set(3);
            s.inputs[2] = s.control(
                "BUTTON",
                "入力ブラウザを使用する",
                BS_AUTOCHECKBOX as u32,
                347,
                20,
                294,
                350,
                28,
            )?;
            check(s.inputs[2], settings.input_enabled[2]);
            s.control(
                "BUTTON",
                "インストール案内",
                BS_OWNERDRAW as u32,
                BROWSER_HELP,
                410,
                294,
                180,
                28,
            )?;
            s.control(
                "BUTTON",
                "設定案内",
                BS_OWNERDRAW as u32,
                BROWSER_SETUP_HELP,
                610,
                294,
                202,
                28,
            )?;
            s.building_input.set(2);
            s.basic_labels[2] = s.label("ポート", 20, 327, 76)?;
            s.port = s.edit(&settings.browser_port.to_string(), 330, 96, 324, 82)?;
            s.basic_labels[3] = s.label("ストリームキー", 190, 327, 136)?;
            s.stream = s.edit(&settings.browser_stream_key, 331, 330, 324, 482)?;
            s.basic_labels[4] = s.label("認証トークン", 20, 365, 118)?;
            s.token = s.control(
                "EDIT",
                &settings.browser_token,
                (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
                TOKEN_EDIT as usize,
                140,
                362,
                490,
                25,
            )?;
            s.control(
                "BUTTON",
                "表示",
                BS_PUSHBUTTON as u32,
                TOKEN_SHOW as usize,
                640,
                362,
                78,
                25,
            )?;
            s.control(
                "BUTTON",
                "コピー",
                BS_PUSHBUTTON as u32,
                TOKEN_COPY as usize,
                728,
                362,
                84,
                25,
            )?;
            s.building_input.set(3);
            for i in 0..2 {
                let y = 404 + i as i32 * 40;
                s.route_labels[i] = s.control(
                    "STATIC",
                    &format!("出力{}", i + 1),
                    0,
                    360 + i,
                    20,
                    y + 2,
                    58,
                    22,
                )?;
                s.outputs[i] = s.control(
                    "BUTTON",
                    "有効",
                    BS_AUTOCHECKBOX as u32,
                    310 + i,
                    744,
                    y,
                    68,
                    28,
                )?;
                check(s.outputs[i], settings.outputs[i].enabled);
                s.labels[i] = s.edit(&settings.output_labels[i], 340 + i, 80, y, 150)?;
                s.output_backends[i] = s.combo(BACKEND_CONTROL + i, 239, y, 155)?;
                let backend = settings.outputs[i].selection.backend;
                let index = OutputBackend::ALL
                    .iter()
                    .position(|choice| *choice == backend)
                    .unwrap_or(0);
                combo_items(
                    s.output_backends[i],
                    OutputBackend::ALL.map(|choice| choice.label().to_owned()),
                    index,
                );
                s.devices[i + 1] = s.combo(320 + i, 402, y, 330)?;
                s.wdm_devices[i] = s.combo(367 + i, 402, y, 330)?;
                s.asio_devices[i] = s.combo(369 + i, 402, y, 207)?;
                for (channel, label) in ["L", "R"].into_iter().enumerate() {
                    let x = 615 + channel as i32 * 58;
                    let control = 371 + i * 4 + channel * 2;
                    s.asio_channel_labels[i][channel] =
                        s.control("STATIC", label, 0, control, x, y + 4, 15, 22)?;
                    s.asio_channels[i][channel] = s.edit(
                        &settings.outputs[i].selection.channels[channel].to_string(),
                        control + 1,
                        x + 16,
                        y,
                        36,
                    )?;
                }
            }
            s.control(
                "BUTTON",
                "GitHub（公開リポジトリ）",
                BS_OWNERDRAW as u32,
                REPOSITORY_LINK,
                20,
                CONTENT_OFFSET + 496,
                300,
                32,
            )?;
            s.building_page.set(1);
            s.build_hotkeys(settings)?;
            s.building_page.set(2);
            s.control(
                "BUTTON",
                "初期値に戻す",
                BS_PUSHBUTTON as u32,
                Command::ResetPage as usize,
                334,
                CONTENT_OFFSET + 496,
                166,
                32,
            )?;
            // 経路の予告が折り返しても適用結果の行を残す。
            s.message = s.control("STATIC", warning, 0, 334, 20, 494, 792, 66)?;
            s.control(
                "BUTTON",
                "適用",
                BS_DEFPUSHBUTTON as u32,
                Command::Save as usize,
                514,
                CONTENT_OFFSET + 496,
                148,
                32,
            )?;
            s.control(
                "BUTTON",
                "閉じる",
                BS_PUSHBUTTON as u32,
                Command::Cancel as usize,
                676,
                CONTENT_OFFSET + 496,
                136,
                32,
            )?;
            token_copy_tooltip(s.hwnd, s._class.instance());
            s.refresh()?;
            s.input_selection_changed();
            s.set_page(0);
            s.refresh_marks();
            Ok(s)
        }
    }
    fn build_hotkeys(&mut self, settings: &Settings) -> Result<(), String> {
        let choices = key_choices();
        self.label("設定", 20, 68, 180)?;
        for (label, x) in [
            ("Ctrl", 274),
            ("Shift", 350),
            ("Alt", 426),
            ("Windows", 502),
        ] {
            self.label(label, x, 68, 70)?;
        }
        self.label("キー", 580, 68, 100)?;
        self.label("モード", 696, 68, 116)?;
        self.control("STATIC", "", SEPARATOR_STYLE, 351, 20, 174, 792, 2)?;
        self.label("入力", 20, 188, 180)?;
        for (index, y) in [(5, 96), (4, 132), (0, 216), (1, 252), (2, 288), (3, 324)] {
            self.key_labels[index] = self.label(HOTKEY_LABELS[index], 20, y, 184)?;
            let key = &settings.hotkeys[index];
            let mut row = [HWND::default(); 7];
            // IDと保存配列は従来の意味を維持し、作成順と座標を表示順にする。
            row[0] = self.control(
                "BUTTON",
                "有効",
                BS_AUTOCHECKBOX as u32,
                HOTKEY_BASE + index * 10,
                208,
                y,
                60,
                28,
            )?;
            check(row[0], key.is_assigned());
            for (column, enabled, side, x) in [
                (2, key.ctrl, key.ctrl_side, 274),
                (1, key.shift, key.shift_side, 350),
                (4, key.alt, key.alt_side, 426),
                (3, key.win, key.win_side, 502),
            ] {
                row[column] = self.combo(HOTKEY_BASE + index * 10 + column, x, y, 70)?;
                combo_items(
                    row[column],
                    MODIFIER_CHOICES.map(str::to_owned),
                    modifier_index(enabled, side),
                );
            }
            row[5] = self.combo(HOTKEY_BASE + index * 10 + 5, 580, y, 108)?;
            let label = if key.key == "None" {
                "なし"
            } else {
                &key.key
            };
            let selected = choices.iter().position(|value| value == label).unwrap_or(0);
            combo_items(row[5], choices.iter().cloned(), selected);
            row[6] = self.combo(HOTKEY_BASE + index * 10 + 6, 696, y, 116)?;
            combo_items(
                row[6],
                ["共存".into(), "上書き".into()],
                usize::from(key.mode == KeyMode::Override),
            );
            self.keys[index] = row;
        }
        self.control(
            "STATIC",
            "共存：同じキー入力を他のアプリにも渡し、SpkRouterでも操作します。",
            0,
            354,
            20,
            384,
            792,
            24,
        )?;
        self.control(
            "STATIC",
            "上書き：他のアプリへのキー入力を可能な範囲で抑止し、SpkRouterで操作します。",
            0,
            355,
            20,
            420,
            792,
            24,
        )?;
        Ok(())
    }
    pub(super) fn reset_page(&mut self) {
        let page = unsafe { SendMessageW(self.tab, TCM_GETCURSEL, None, None).0 };
        if page == 1 {
            for (index, key) in default_hotkeys().iter().enumerate() {
                self.set_hotkey(index, key);
            }
            self.key_selection_changed();
        } else if page == 0 {
            let defaults = Settings::default();
            for (i, id) in [
                &defaults.device_id,
                &defaults.outputs[0].endpoint_id,
                &defaults.outputs[1].endpoint_id,
            ]
            .into_iter()
            .enumerate()
            {
                if let Some(index) = self.device_values[i].iter().position(|v| &v.0 == id) {
                    unsafe {
                        SendMessageW(self.devices[i], CB_SETCURSEL, Some(WPARAM(index)), None);
                    }
                }
            }
            if let Some(index) = self
                .app_values
                .iter()
                .position(|v| v.0 == defaults.application_path)
            {
                unsafe {
                    SendMessageW(self.app, CB_SETCURSEL, Some(WPARAM(index)), None);
                }
            }
            unsafe {
                SendMessageW(self.overlay, CB_SETCURSEL, Some(WPARAM(2)), None);
            }
            self.overlay_edited = true;
            for (handle, label) in self.labels.into_iter().zip(&defaults.output_labels) {
                set_text(handle, label);
            }
            for (handle, enabled) in self.inputs.into_iter().zip(defaults.input_enabled) {
                check(handle, enabled);
            }
            self.app_path();
            self.input_selection_changed();
            for hwnd in self.output_backends {
                unsafe {
                    SendMessageW(hwnd, CB_SETCURSEL, Some(WPARAM(0)), None);
                }
            }
            self.output_backend_changed();
        }
        self.refresh_marks();
    }
    pub(super) fn key_selection_changed(&self) {
        for (index, row) in self.keys.iter().enumerate() {
            let available = index >= 3 || checked(self.inputs[index]);
            let enabled = available && checked(row[0]) && !self.applying.get();
            unsafe {
                let _ = EnableWindow(row[0], available && !self.applying.get());
            }
            for hwnd in &row[1..] {
                unsafe {
                    let _ = EnableWindow(*hwnd, enabled);
                }
            }
        }
    }
    pub(super) fn input_selection_changed(&self) {
        for (index, controls) in self.input_controls.borrow().iter().enumerate() {
            for hwnd in controls {
                unsafe {
                    let _ =
                        EnableWindow(*hwnd, checked(self.inputs[index]) && !self.applying.get());
                }
            }
        }
        self.key_selection_changed();
    }
    pub(super) fn applied(&mut self, settings: &Settings) {
        self.base = settings.clone();
        self.overlay_edited = false;
        for (row, key) in self.keys.iter().zip(&settings.hotkeys) {
            check(row[0], key.enabled);
        }
        self.input_selection_changed();
        self.refresh_marks();
        self.message("適用しました");
    }
    fn overlay_mode(&self) -> OverlayMode {
        match selected(self.overlay) {
            0 => OverlayMode::Off,
            1 => OverlayMode::Brief,
            _ => OverlayMode::Always,
        }
    }
    pub(super) fn sync_runtime(&mut self, settings: &Settings) {
        // 一度でも未適用の変更を認めた欄は、その後に実行値と一致しても保持する。
        self.overlay_edited |= self.overlay_mode() != self.base.overlay_mode;
        if !self.overlay_edited && settings.overlay_mode != self.base.overlay_mode {
            let index = match settings.overlay_mode {
                OverlayMode::Off => 0,
                OverlayMode::Brief => 1,
                OverlayMode::Always => 2,
            };
            unsafe {
                SendMessageW(self.overlay, CB_SETCURSEL, Some(WPARAM(index)), None);
            }
        }
        let overlay_changed = self.base.overlay_mode != settings.overlay_mode;
        self.base.mode = settings.mode;
        self.base.overlay_mode = settings.overlay_mode;
        if overlay_changed {
            self.refresh_marks();
        }
    }
    fn control(
        &self,
        class: &str,
        value: &str,
        style: u32,
        id: usize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Result<HWND, String> {
        unsafe {
            let instance = self._class.instance();
            let tab = if class == "STATIC" {
                WINDOW_STYLE(0)
            } else {
                WS_TABSTOP
            };
            let hwnd = CreateWindowExW(
                if class == "EDIT" {
                    WS_EX_CLIENTEDGE
                } else {
                    WINDOW_EX_STYLE(0)
                },
                PCWSTR(wide(class).as_ptr()),
                PCWSTR(wide(value).as_ptr()),
                WS_CHILD | WS_VISIBLE | tab | WINDOW_STYLE(style),
                x,
                y,
                width,
                height,
                Some(self.hwnd),
                Some(HMENU(id as *mut _)),
                Some(instance.into()),
                None,
            )
            .map_err(|e| e.to_string())?;
            if self.building_page.get() < 2 {
                self.pages.borrow_mut()[self.building_page.get()].push(hwnd);
            }
            if self.building_input.get() < 3 {
                self.input_controls.borrow_mut()[self.building_input.get()].push(hwnd);
            }
            SendMessageW(
                hwnd,
                WM_SETFONT,
                Some(WPARAM(self.font.0 as usize)),
                Some(LPARAM(1)),
            );
            Ok(hwnd)
        }
    }
    fn label(&self, value: &str, x: i32, y: i32, width: i32) -> Result<HWND, String> {
        self.control("STATIC", value, 0, 0, x, y, width, 24)
    }
    fn combo(&self, id: usize, x: i32, y: i32, width: i32) -> Result<HWND, String> {
        self.control(
            "COMBOBOX",
            "",
            CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
            id,
            x,
            y,
            width,
            270,
        )
    }
    fn edit(&self, value: &str, id: usize, x: i32, y: i32, width: i32) -> Result<HWND, String> {
        self.control("EDIT", value, ES_AUTOHSCROLL as u32, id, x, y, width, 28)
    }
    pub(super) fn message(&self, value: &str) {
        *self.operation_message.borrow_mut() = value.into();
        self.refresh_message();
    }
    fn refresh_message(&self) {
        let operation = self.operation_message.borrow();
        let route = self.route_note.borrow();
        let basic = unsafe { SendMessageW(self.tab, TCM_GETCURSEL, None, None).0 } == 0;
        let value = if !basic || route.is_empty() {
            operation.clone()
        } else if operation.is_empty() {
            route.clone()
        } else {
            format!("{operation}\n{route}")
        };
        set_text(self.message, &value);
    }
    pub(super) fn app_path(&self) {
        let value = self
            .app_values
            .get(selected(self.app))
            .map(|v| v.0.to_string_lossy().into_owned())
            .unwrap_or_default();
        set_text(self.app_detail, &value);
    }
    pub(super) fn refresh(&mut self) -> Result<(), String> {
        // 候補更新だけで未保存の入力やチェック状態を変更しない。
        let current: [(String, String); 3] = std::array::from_fn(|i| {
            self.device_values[i]
                .get(selected(self.devices[i]))
                .cloned()
                .unwrap_or_else(|| {
                    if i == 0 {
                        (self.base.device_id.clone(), self.base.device_name.clone())
                    } else {
                        (
                            self.base.outputs[i - 1].endpoint_id.clone(),
                            self.base.outputs[i - 1].name.clone(),
                        )
                    }
                })
        });
        let app = self
            .app_values
            .get(selected(self.app))
            .map(|v| v.0.clone())
            .unwrap_or_else(|| self.base.application_path.clone());
        let mut choices: [Vec<(String, String)>; 3] = std::array::from_fn(|_| Vec::new());
        for i in 0..3 {
            choices[i] = device_choices(&current[i].0, &current[i].1)?;
        }
        for i in 0..3 {
            let index = choices[i]
                .iter()
                .position(|v| v.0 == current[i].0)
                .unwrap_or(0);
            combo_items(
                self.devices[i],
                choices[i].iter().map(|v| v.1.clone()),
                index,
            );
        }
        self.device_values = choices;
        self.app_values = application_choices(&app);
        let index = self.app_values.iter().position(|v| v.0 == app).unwrap_or(0);
        combo_items(self.app, self.app_values.iter().map(|v| v.1.clone()), index);
        self.refresh_alternate_outputs();
        self.app_path();
        Ok(())
    }
    fn selected_backend(&self, i: usize) -> OutputBackend {
        OutputBackend::ALL
            .get(selected(self.output_backends[i]))
            .copied()
            .unwrap_or_default()
    }

    fn refresh_alternate_outputs(&mut self) {
        let catalog = audio_mixer_backend::windows::render_bridge::catalog().unwrap_or_default();
        let asio = catalog.asio;
        let wdm: Vec<_> = catalog
            .wdm
            .devices
            .into_iter()
            .filter(|device| device.channels >= 2)
            .map(|device| device.name)
            .collect();
        for i in 0..2 {
            let base = &self.base.outputs[i].selection;
            refill_alternate(
                self.asio_devices[i],
                &mut self.asio_values[i],
                &asio,
                if base.backend == OutputBackend::Asio {
                    &base.device
                } else {
                    ""
                },
            );
            refill_alternate(
                self.wdm_devices[i],
                &mut self.wdm_values[i],
                &wdm,
                if base.backend == OutputBackend::WdmKs {
                    &base.device
                } else {
                    ""
                },
            );
        }
    }

    pub(super) fn output_backend_changed(&self) {
        let basic = unsafe { SendMessageW(self.tab, TCM_GETCURSEL, None, None).0 } == 0;
        for i in 0..2 {
            let backend = self.selected_backend(i);
            let visibility = [
                (self.devices[i + 1], backend.windows_endpoint()),
                (self.asio_devices[i], backend == OutputBackend::Asio),
                (self.wdm_devices[i], backend == OutputBackend::WdmKs),
            ]
            .into_iter()
            .chain(
                self.asio_channels[i]
                    .into_iter()
                    .chain(self.asio_channel_labels[i])
                    .map(|hwnd| (hwnd, backend == OutputBackend::Asio)),
            );
            for (hwnd, visible) in visibility {
                unsafe {
                    let _ = ShowWindow(hwnd, if basic && visible { SW_SHOW } else { SW_HIDE });
                }
            }
        }
        self.preview_routes();
    }

    pub(super) fn preview_routes(&self) {
        if unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) } != 0 {
            self.refresh_marks();
        }
        self.preview_routes_with(crate::engine::routing::endpoint_id);
    }
    fn preview_routes_with(&self, resolve: impl Fn(&str) -> Result<String, String>) {
        use crate::engine::routing::same_endpoint;
        if self.applying.get()
            || unsafe { SendMessageW(self.tab, TCM_GETCURSEL, None, None).0 } != 0
        {
            return;
        }
        let enabled = self.outputs.map(checked);
        let backends = [self.selected_backend(0), self.selected_backend(1)];
        let ids = std::array::from_fn::<_, 3, _>(|i| {
            if i > 0 && !backends[i - 1].windows_endpoint() {
                return "";
            }
            self.device_values[i]
                .get(selected(self.devices[i]))
                .map_or("", |v| v.0.as_str())
        });
        let input_on = checked(self.inputs[0]);
        let key = format!(
            "{ids:?}:{enabled:?}:{backends:?}:{input_on}:{}",
            self.base.mode as usize
        );
        let mut preview = self.route_preview.borrow_mut();
        if preview
            .as_ref()
            .is_some_and(|(old, at)| old == &key && at.elapsed() < Duration::from_secs(2))
        {
            return;
        }

        *preview = Some((key, Instant::now()));
        let resolved = ids.map(|id| {
            if id.is_empty() {
                None
            } else {
                resolve(id).ok()
            }
        });
        let mut notes = Vec::new();
        for i in 0..2 {
            let collision =
                input_on && same_endpoint(resolved[0].as_deref(), resolved[i + 1].as_deref());
            let active = collision && enabled[i] && self.base.mode == Mode::Device;
            set_text(
                self.route_labels[i],
                &format!(
                    "出力{}{}",
                    i + 1,
                    if active {
                        " !"
                    } else if collision {
                        " △"
                    } else {
                        ""
                    }
                ),
            );
            if active {
                notes.push(format!(
                    "出力{}：入力と同じデバイスです。別のデバイスを選択してください。",
                    i + 1
                ));
            } else if enabled[i] && input_on && !backends[i].windows_endpoint() {
                notes.push(format!(
                    "出力{}：再生デバイス入力との循環は機器の配線・設定も確認してください。",
                    i + 1
                ));
            } else if collision {
                notes.push(format!(
                    "出力{}：再生デバイス入力と同時に使用できません。",
                    i + 1
                ));
            } else if (enabled[i] && resolved[i + 1].is_none() && !ids[i + 1].is_empty())
                || (i == 0 && input_on && resolved[0].is_none() && !ids[0].is_empty())
            {
                notes.push(format!("出力{}：デバイス未接続または経路未確認。", i + 1));
            }
        }
        if enabled == [true, true] && same_endpoint(resolved[1].as_deref(), resolved[2].as_deref())
        {
            notes.push(
                if ids[1] == ids[2] {
                    "出力1と2に同じデバイスは指定できません。"
                } else {
                    "出力1と2は同じ実デバイスです。出力1を優先します。"
                }
                .into(),
            );
        }
        let note = notes.join(" / ");
        if *self.route_note.borrow() != note {
            *self.route_note.borrow_mut() = note;
            self.refresh_message();
        }
    }
    fn hotkey(&self, index: usize) -> Hotkey {
        let row = &self.keys[index];
        let key = text(row[5]);
        let (shift, shift_side) = read_modifier(row[1]);
        let (ctrl, ctrl_side) = read_modifier(row[2]);
        let (win, win_side) = read_modifier(row[3]);
        let (alt, alt_side) = read_modifier(row[4]);
        Hotkey {
            enabled: checked(row[0]) && key != "なし",
            shift,
            shift_side,
            ctrl,
            ctrl_side,
            win,
            win_side,
            alt,
            alt_side,
            key: if key == "なし" { "None".into() } else { key },
            mode: if selected(row[6]) == 1 {
                KeyMode::Override
            } else {
                KeyMode::Coexist
            },
        }
    }

    fn read_selection(&self, row: usize) -> Result<crate::config::OutputSelection, String> {
        let mut selection = crate::config::OutputSelection {
            backend: self.selected_backend(row),
            ..Default::default()
        };
        if !selection.backend.windows_endpoint() {
            let (values, combo) = match selection.backend {
                OutputBackend::Asio => (&self.asio_values[row], self.asio_devices[row]),
                _ => (&self.wdm_values[row], self.wdm_devices[row]),
            };
            selection.device = values.get(selected(combo)).cloned().unwrap_or_default();
        }
        if selection.backend == OutputBackend::Asio {
            let [left, right] = self.asio_channels[row].map(text);
            selection.channels = [
                left.trim()
                    .parse()
                    .map_err(|_| "ASIO左チャンネルの番号を確認してください")?,
                right
                    .trim()
                    .parse()
                    .map_err(|_| "ASIO右チャンネルの番号を確認してください")?,
            ];
        }
        Ok(selection)
    }

    fn startup_mode(&self) -> Option<Mode> {
        match selected(self.startup) {
            1 => Some(Mode::Device),
            2 => Some(Mode::Application),
            3 => Some(Mode::Browser),
            4 => Some(Mode::Stopped),
            _ => None,
        }
    }

    fn refresh_marks(&self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
        }
        let saved = &self.base;
        let browser = checked(self.inputs[2]);
        let fields = [
            self.overlay_mode() != saved.overlay_mode,
            self.startup_mode() != saved.startup_mode,
            browser && text(self.port).trim().parse::<u16>().ok() != Some(saved.browser_port),
            browser && text(self.stream).trim() != saved.browser_stream_key,
            browser && text(self.token).trim() != saved.browser_token,
        ];
        for (label, dirty) in self.basic_labels.into_iter().zip(fields) {
            mark_label(label, dirty);
        }
        let mut basic = fields.contains(&true);
        // 再読込で表示名や並びが変わっても保存対象のIDが同じなら変更扱いにしない。
        let device_changed = |i: usize, id: &str| {
            self.device_values[i]
                .get(selected(self.devices[i]))
                .is_none_or(|v| v.0 != id)
        };
        for (i, label) in self.inputs.into_iter().enumerate() {
            let changed = checked(label) != saved.input_enabled[i]
                || match i {
                    0 => device_changed(0, &saved.device_id),
                    1 => self
                        .app_values
                        .get(selected(self.app))
                        .is_none_or(|v| v.0 != saved.application_path),
                    _ => false,
                };
            mark_label(label, changed);
            basic |= changed;
        }
        for (i, output) in saved.outputs.iter().enumerate() {
            let changed = checked(self.outputs[i]) != output.enabled
                || text(self.labels[i]).trim() != saved.output_labels[i]
                || device_changed(i + 1, &output.endpoint_id)
                || self.read_selection(i).as_ref().ok() != Some(&output.selection);
            // 出力番号の「!」「△」は経路警告専用に残す。
            mark_label(self.outputs[i], changed);
            basic |= changed;
        }
        let mut keys = false;
        for (i, key) in saved.hotkeys.iter().enumerate() {
            // 「不要」の修飾キーは保存済みの左右情報があっても表示上は同じ。
            let mut current = self.hotkey(i);
            if !current.shift {
                current.shift_side = key.shift_side;
            }
            if !current.ctrl {
                current.ctrl_side = key.ctrl_side;
            }
            if !current.win {
                current.win_side = key.win_side;
            }
            if !current.alt {
                current.alt_side = key.alt_side;
            }
            let changed = current != *key || checked(self.keys[i][0]) != key.is_assigned();
            mark_label(self.key_labels[i], changed);
            keys |= changed;
        }
        let tabs = [basic, keys];
        let previous = self.marked_tabs.replace(tabs);
        for (i, changed) in tabs.into_iter().enumerate() {
            if previous[i] == changed {
                continue;
            }
            let mut name = wide(&format!(
                "{}{}",
                TAB_NAMES[i],
                if changed { "＊" } else { "" }
            ));
            let item = TCITEMW {
                mask: TCIF_TEXT,
                pszText: PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            unsafe {
                SendMessageW(
                    self.tab,
                    TCM_SETITEMW,
                    Some(WPARAM(i)),
                    Some(LPARAM(&item as *const _ as isize)),
                );
            }
        }
    }

    pub(super) fn read(&self) -> Result<Settings, String> {
        let mut settings = self.base.clone();
        settings.input_enabled = self.inputs.map(checked);
        settings.hotkeys = std::array::from_fn(|i| self.hotkey(i));
        for i in 0..3 {
            let (id, name) = self.device_values[i]
                .get(selected(self.devices[i]))
                .cloned()
                .ok_or("再生デバイスを選択してください")?;
            // 未接続の表示注記を設定名へ積み重ねない。
            let name = name.trim_end_matches("（未接続）").to_owned();
            if i == 0 {
                settings.device_id = id;
                settings.device_name = name;
            } else {
                settings.outputs[i - 1].endpoint_id = id;
                settings.outputs[i - 1].name = name;
                let row = i - 1;
                let output = &mut settings.outputs[row];
                output.enabled = checked(self.outputs[row]);
                output.selection = self.read_selection(row)?;
            }
        }
        settings.application_path = self
            .app_values
            .get(selected(self.app))
            .map(|v| v.0.clone())
            .ok_or("アプリを選択してください")?;
        if settings.input_enabled[2] {
            settings.browser_port = text(self.port)
                .trim()
                .parse()
                .map_err(|_| "ポートは1〜65535で指定してください")?;
            settings.browser_token = text(self.token).trim().to_owned();
            settings.browser_stream_key = text(self.stream).trim().to_owned();
        }
        settings.overlay_mode = self.overlay_mode();
        settings.startup_mode = self.startup_mode();
        settings.output_labels = self.labels.map(|label| text(label).trim().to_owned());
        settings.validate()?;
        Ok(settings)
    }
}
fn refill_alternate(combo: HWND, values: &mut Vec<String>, candidates: &[String], saved: &str) {
    let current = values
        .get(selected(combo))
        .map(String::as_str)
        .unwrap_or(saved)
        .to_owned();
    *values = std::iter::once(String::new())
        .chain(candidates.iter().cloned())
        .collect();
    if !values.contains(&current) {
        values.push(current.clone());
    }
    let index = values.iter().position(|name| *name == current).unwrap_or(0);
    combo_items(
        combo,
        values.iter().map(|name| {
            if name.is_empty() {
                "未選択".into()
            } else if candidates.contains(name) {
                name.clone()
            } else {
                format!("{name}（未接続）")
            }
        }),
        index,
    );
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteObject(self.font.into());
        }
    }
}

impl SettingsWindow {
    pub(super) fn show(&self) {
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            if !IsWindowVisible(self.hwnd).as_bool() {
                // 起動スクリプトのSW_HIDE指定でも、明示的な設定表示は実行する。
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            if GetForegroundWindow() != self.hwnd {
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
    }
    pub(super) fn dialog_message(&self, msg: &MSG) -> bool {
        unsafe {
            if msg.message == WM_KEYDOWN
                && msg.wParam.0 == VK_TAB.0 as usize
                && GetKeyState(VK_CONTROL.0 as i32) < 0
                && (msg.hwnd == self.hwnd || IsChild(self.hwnd, msg.hwnd).as_bool())
            {
                if !self.applying.get() {
                    let next = 1 - SendMessageW(self.tab, TCM_GETCURSEL, None, None)
                        .0
                        .clamp(0, 1);
                    queue(if next == 0 {
                        Command::BasicPage
                    } else {
                        Command::KeyPage
                    });
                    let _ = SetFocus(Some(self.tab));
                }
                return true;
            }
            (WM_KEYFIRST..=WM_KEYLAST).contains(&msg.message)
                && (msg.hwnd == self.hwnd || IsChild(self.hwnd, msg.hwnd).as_bool())
                && IsDialogMessageW(self.hwnd, msg).as_bool()
        }
    }
    pub(super) fn set_page(&self, page: usize) {
        set_token_mask(self.hwnd, true);
        unsafe {
            SendMessageW(self.tab, TCM_SETCURSEL, Some(WPARAM(page)), None);
        }
        self.refresh_message();
        for (index, controls) in self.pages.borrow().iter().enumerate() {
            for hwnd in controls {
                unsafe {
                    let _ = ShowWindow(*hwnd, if index == page { SW_SHOW } else { SW_HIDE });
                }
            }
        }
        self.output_backend_changed();
    }
    pub(super) fn set_applying(&self, applying: bool) {
        if applying {
            set_token_mask(self.hwnd, true);
        }
        self.applying.set(applying);
        unsafe {
            let mut child = GetWindow(self.hwnd, GW_CHILD);
            while let Ok(hwnd) = child {
                if hwnd != self.message {
                    let _ =
                        windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(hwnd, !applying);
                }
                child = GetWindow(hwnd, GW_HWNDNEXT);
            }
        }
        self.input_selection_changed();
    }
    pub(super) fn hwnd(&self) -> HWND {
        self.hwnd
    }
    #[cfg(test)]
    pub(super) fn edit_for_test(&self, stream: &str, overlay: bool) {
        set_text(self.stream, stream);
        unsafe {
            SendMessageW(
                self.overlay,
                CB_SETCURSEL,
                Some(WPARAM(if overlay { 2 } else { 0 })),
                None,
            );
        }
    }
    #[cfg(test)]
    pub(super) fn caption(&self) -> String {
        text(self.hwnd)
    }
    #[cfg(test)]
    pub(super) fn set_hotkey_for_test(&self, index: usize, binding: &Hotkey) {
        self.set_hotkey(index, binding);
        self.key_selection_changed();
    }
    fn set_hotkey(&self, index: usize, binding: &Hotkey) {
        let row = &self.keys[index];
        check(row[0], binding.enabled);
        for (handle, (enabled, side)) in row[1..5].iter().zip([
            (binding.shift, binding.shift_side),
            (binding.ctrl, binding.ctrl_side),
            (binding.win, binding.win_side),
            (binding.alt, binding.alt_side),
        ]) {
            unsafe {
                SendMessageW(
                    *handle,
                    CB_SETCURSEL,
                    Some(WPARAM(modifier_index(enabled, side))),
                    None,
                );
            }
        }
        let key = if binding.key == "None" {
            "なし"
        } else {
            &binding.key
        };
        let index = key_choices().iter().position(|value| value == key).unwrap();
        unsafe {
            SendMessageW(row[5], CB_SETCURSEL, Some(WPARAM(index)), None);
            SendMessageW(
                row[6],
                CB_SETCURSEL,
                Some(WPARAM(usize::from(binding.mode == KeyMode::Override))),
                None,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        checked, OutputBackend, SettingsWindow, HOTKEY_BASE, SETTINGS_HEIGHT, SETTINGS_WIDTH,
    };
    use crate::{
        config::Settings,
        key_binding::{key_choices, Hotkey, HOTKEY_COUNT},
        ui::commands::{clear, drain, Command},
    };
    use windows::Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::*,
    };

    #[test]
    #[ignore = "実Win32設定窓で経路表示とトークン欄を検証"]
    fn route_preview_and_mask_use_real_controls() {
        use super::*;
        let mut saved = Settings::default();
        saved.browser_token = "fixture-only-v1015".into();
        saved.outputs[0].endpoint_id = "default://communications".into();
        let mut window = SettingsWindow::new(&saved, HICON::default(), "").unwrap();
        window.show();
        let resolve = |_: &str| Ok("same-real-endpoint".into());
        window.route_preview.borrow_mut().take();
        window.preview_routes_with(resolve);
        assert!(text(window.route_labels[0]).ends_with('△'));
        assert!(text(window.message).contains("同時に使用できません"));
        window.base.mode = Mode::Device;
        check(window.outputs[0], true);
        window.preview_routes_with(resolve);
        assert!(text(window.route_labels[0]).ends_with('!'));
        assert!(text(window.message).contains("別のデバイス"));
        check(window.inputs[0], false);
        window.preview_routes_with(resolve);
        assert_eq!(text(window.route_labels[0]), "出力1");
        assert!(!text(window.message).contains("別のデバイス"));
        let masked =
            || unsafe { SendMessageW(window.token, EM_GETPASSWORDCHAR, None, None).0 != 0 };
        let click = |id| unsafe {
            let button = GetDlgItem(Some(window.hwnd), id).unwrap();
            SendMessageW(button, BM_CLICK, None, None);
        };
        assert!(masked());
        click(TOKEN_SHOW);
        assert!(!masked());
        click(TOKEN_SHOW);
        assert!(masked());
        click(TOKEN_SHOW);
        window.set_page(1);
        assert!(masked());
        window.set_page(0);
        click(TOKEN_SHOW);
        unsafe {
            SendMessageW(
                window.hwnd,
                WM_ACTIVATE,
                Some(WPARAM(WA_INACTIVE as usize)),
                None,
            );
        }
        assert!(masked());
        assert!(copy_token(window.hwnd, |_, value| {
            assert!(
                value == wide("fixture-only-v1015"),
                "コピーするテスト用トークンが一致しません"
            );
            true
        }));
        assert!(masked());
        // 実クリップボードが空のときだけ書き込み、所有する試験値だけを片付ける。
        unsafe {
            use windows::Win32::{
                Foundation::HGLOBAL,
                System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT},
            };
            if copy_token(window.hwnd, |owner, value| {
                clipboard_write_impl(owner, value, true)
            }) {
                OpenClipboard(Some(window.hwnd)).unwrap();
                let owned = GetClipboardOwner().is_ok_and(|owner| owner == window.hwnd);
                let mut matches = false;
                if owned {
                    let data = GetClipboardData(u32::from(CF_UNICODETEXT.0)).unwrap();
                    let memory = HGLOBAL(data.0);
                    let ptr = GlobalLock(memory).cast::<u16>();
                    let expected = wide("fixture-only-v1015");
                    matches = !ptr.is_null()
                        && GlobalSize(memory) >= std::mem::size_of_val(expected.as_slice())
                        && std::slice::from_raw_parts(ptr, expected.len()) == expected.as_slice();
                    let _ = GlobalUnlock(memory);
                    let _ = EmptyClipboard();
                }
                let _ = CloseClipboard();
                assert!(owned && matches, "試験用のクリップボード内容が一致しません");
                println!("Win32のクリップボード書き込み・読み戻し成功");
            } else {
                println!("既存クリップボードの保護を優先し、コピー経路は注入した受け手で検証");
            }
        }
        assert!(
            text(window.token) == saved.browser_token,
            "マスク・コピー後の値が一致しません"
        );
    }

    #[test]
    #[ignore = "実Win32設定窓の出力方式を隔離して切り替える試験"]
    fn output_backend_controls_keep_independent_drafts() {
        use super::*;
        let mut saved = Settings::defaults_with_token("fixture-only".into());
        saved.outputs[0].endpoint_id = "default://communications".into();
        saved.outputs[0].name = "通信".into();
        saved.output_labels = ["左側".into(), "右側".into()];
        saved.outputs[1].selection.backend = OutputBackend::WdmKs;
        saved.outputs[1].selection.device = "未接続の試験用WDM".into();
        let mut window = SettingsWindow::new(&saved, HICON::default(), "").unwrap();
        window.show();
        let choose =
            |combo, index| unsafe { SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(index)), None) };
        assert_eq!(window.selected_backend(0), OutputBackend::Wasapi);
        assert_eq!(window.selected_backend(1), OutputBackend::WdmKs);
        assert_eq!(tab_caption(&window, 0), "基本設定");
        assert_eq!(
            window.read().unwrap().outputs[1].selection,
            saved.outputs[1].selection
        );

        combo_items(window.asio_devices[0], ["試験用ASIO".into()], 0);
        window.asio_values[0] = vec!["試験用ASIO".into()];
        for (index, backend) in OutputBackend::ALL.into_iter().enumerate() {
            choose(window.output_backends[0], index);
            window.output_backend_changed();
            let visible = |hwnd| unsafe { IsWindowVisible(hwnd).as_bool() };
            assert_eq!(visible(window.devices[1]), backend.windows_endpoint());
            assert_eq!(
                visible(window.wdm_devices[0]),
                backend == OutputBackend::WdmKs
            );
            assert_eq!(
                visible(window.asio_devices[0]),
                backend == OutputBackend::Asio
            );
            assert_eq!(
                visible(window.asio_channels[0][0]),
                backend == OutputBackend::Asio
            );
            assert!(visible(window.wdm_devices[1]));
            assert_visible_layout(&window);
            window.set_page(0);
        }
        set_text(window.asio_channels[0][0], "3");
        set_text(window.asio_channels[0][1], "4");
        window.preview_routes();
        assert_eq!(text(window.outputs[0]), "有効＊");
        assert_eq!(text(window.outputs[1]), "有効");
        check(window.outputs[0], true);
        let draft = window.read().unwrap();
        assert!(draft.outputs[0].enabled);
        assert_eq!(draft.outputs[0].endpoint_id, saved.outputs[0].endpoint_id);
        assert_eq!(draft.outputs[0].selection.backend, OutputBackend::Asio);
        assert_eq!(draft.outputs[0].selection.channels, [3, 4]);
        assert_eq!(draft.outputs[1], saved.outputs[1]);
        assert_eq!(draft.output_labels, saved.output_labels);
        window.applied(&draft);
        assert_eq!(tab_caption(&window, 0), "基本設定");
        set_text(window.asio_channels[0][1], "");
        window.preview_routes();
        assert!(window.read().is_err());
        assert_eq!(tab_caption(&window, 0), "基本設定＊");
    }

    fn select_key(window: &SettingsWindow, row: usize, key: &str) {
        let index = key_choices().iter().position(|value| value == key).unwrap();
        clear();
        unsafe {
            SendMessageW(window.keys[row][5], CB_SETCURSEL, Some(WPARAM(index)), None);
            SendMessageW(
                window.hwnd,
                WM_COMMAND,
                Some(WPARAM(
                    (CBN_SELCHANGE as usize) << 16 | (HOTKEY_BASE + row * 10 + 5),
                )),
                Some(LPARAM(window.keys[row][5].0 as isize)),
            );
        }
        assert_eq!(drain(), [(Command::KeyChanged, false)]);
        window.key_selection_changed();
    }

    fn tab_caption(window: &SettingsWindow, page: usize) -> String {
        use windows::Win32::UI::Controls::*;
        let mut buffer = [0u16; 32];
        let mut item = TCITEMW {
            mask: TCIF_TEXT,
            pszText: windows::core::PWSTR(buffer.as_mut_ptr()),
            cchTextMax: buffer.len() as i32,
            ..Default::default()
        };
        unsafe {
            assert_ne!(
                SendMessageW(
                    window.tab,
                    TCM_GETITEMW,
                    Some(WPARAM(page)),
                    Some(LPARAM(&mut item as *mut _ as isize))
                )
                .0,
                0
            );
        }
        String::from_utf16_lossy(&buffer[..buffer.iter().position(|&v| v == 0).unwrap()])
    }

    #[test]
    #[ignore = "隔離したWin32設定窓で編集中の印と保存結果を確認"]
    fn pending_marks_follow_edits_errors_and_success_without_changing_the_draft() {
        use super::*;
        let mut saved = Settings::defaults_with_token("fixture-only".into());
        saved.hotkeys[0].ctrl_side = ModifierSide::Left;
        let mut window = SettingsWindow::new(&saved, HICON::default(), "").unwrap();
        // 実際のフォントで印が収まることを測る。チェックボックスの左端は記号用。
        unsafe {
            let dc = GetDC(Some(window.hwnd));
            let previous = SelectObject(dc, window.font.into());
            for label in window
                .basic_labels
                .into_iter()
                .chain(window.key_labels)
                .chain(window.inputs)
                .chain(window.outputs)
            {
                let caption = format!("{}＊", text(label));
                let mut extent = windows::Win32::Foundation::SIZE::default();
                assert!(GetTextExtentPoint32W(
                    dc,
                    &caption.encode_utf16().collect::<Vec<_>>(),
                    &mut extent
                )
                .as_bool());
                let rect = client_rect(window.hwnd, label);
                let reserve = if window.inputs.contains(&label) || window.outputs.contains(&label) {
                    18
                } else {
                    0
                };
                assert!(
                    extent.cx + reserve <= rect.right - rect.left,
                    "{caption} の印が表示幅を超過"
                );
            }
            SelectObject(dc, previous);
            ReleaseDC(Some(window.hwnd), dc);
        }
        assert_eq!(tab_caption(&window, 0), "基本設定");
        assert_eq!(tab_caption(&window, 1), "キー設定");
        set_text(window.labels[1], "配信");
        window.preview_routes();
        assert_eq!(text(window.outputs[1]), "有効＊");
        assert_eq!(text(window.outputs[0]), "有効");
        assert_eq!(tab_caption(&window, 0), "基本設定＊");
        set_text(window.labels[1], &saved.output_labels[1]);
        window.preview_routes();
        assert_eq!(tab_caption(&window, 0), "基本設定");
        set_text(window.port, "0");
        window.preview_routes();
        assert!(window.read().is_err());
        window.message("適用失敗");
        assert_eq!(text(window.basic_labels[2]), "ポート＊");
        window.set_page(1);
        select_key(&window, 0, "F12");
        window.preview_routes();
        assert_eq!(tab_caption(&window, 1), "キー設定＊");
        assert!(text(window.key_labels[0]).ends_with('＊'));
        assert_eq!(tab_caption(&window, 0), "基本設定＊");
        window.reset_page();
        assert_eq!(tab_caption(&window, 1), "キー設定");
        assert_eq!(text(window.port), "0");
        window.set_page(0);
        set_text(window.port, &saved.browser_port.to_string());
        set_text(window.token, "fixture-edited");
        window.preview_routes();
        assert_eq!(text(window.basic_labels[4]), "認証トークン＊");
        let mut runtime = saved.clone();
        runtime.overlay_mode = OverlayMode::Brief;
        window.sync_runtime(&runtime);
        assert!(!text(window.basic_labels[0]).ends_with('＊'));
        let next = window.read().unwrap();
        assert_eq!(next.overlay_mode, OverlayMode::Brief);
        assert!(next.browser_token == "fixture-edited");
        window.set_applying(true);
        window.set_applying(false);
        assert_eq!(tab_caption(&window, 0), "基本設定＊");
        window.applied(&next);
        assert_eq!(tab_caption(&window, 0), "基本設定");
        assert_eq!(text(window.basic_labels[4]), "認証トークン");
        assert!(window.read().unwrap() == next);
    }

    fn client_rect(window: HWND, child: HWND) -> RECT {
        unsafe {
            let mut origin = POINT::default();
            assert!(ClientToScreen(window, &mut origin).as_bool());
            let mut rect = RECT::default();
            GetWindowRect(child, &mut rect).unwrap();
            rect.left -= origin.x;
            rect.right -= origin.x;
            rect.top -= origin.y;
            rect.bottom -= origin.y;
            rect
        }
    }

    fn assert_visible_layout(window: &SettingsWindow) {
        unsafe {
            let mut bounds = RECT::default();
            GetClientRect(window.hwnd, &mut bounds).unwrap();
            assert_eq!(
                (bounds.right, bounds.bottom),
                (SETTINGS_WIDTH, SETTINGS_HEIGHT)
            );
            for page in 0..2 {
                window.set_page(page);
                let mut rectangles = Vec::new();
                let mut child = GetWindow(window.hwnd, GW_CHILD);
                while let Ok(hwnd) = child {
                    if IsWindowVisible(hwnd).as_bool() && hwnd != window.tab {
                        let rect = client_rect(window.hwnd, hwnd);
                        assert!(
                            rect.left >= 0
                                && rect.top >= 0
                                && rect.right <= bounds.right
                                && rect.bottom <= bounds.bottom
                                && rect.right > rect.left
                                && rect.bottom > rect.top,
                            "画面外: {rect:?}"
                        );
                        rectangles.push(rect);
                    }
                    child = GetWindow(hwnd, GW_HWNDNEXT);
                }
                for (i, a) in rectangles.iter().enumerate() {
                    for b in &rectangles[i + 1..] {
                        assert!(
                            a.right <= b.left
                                || b.right <= a.left
                                || a.bottom <= b.top
                                || b.bottom <= a.top,
                            "重なり: {a:?}, {b:?}"
                        );
                    }
                }
                for (index, controls) in window.pages.borrow().iter().enumerate() {
                    for hwnd in controls {
                        let output = (0..2).find_map(|slot| {
                            let backend = window.selected_backend(slot);
                            if *hwnd == window.devices[slot + 1] {
                                Some(backend.windows_endpoint())
                            } else if *hwnd == window.wdm_devices[slot] {
                                Some(backend == OutputBackend::WdmKs)
                            } else if *hwnd == window.asio_devices[slot]
                                || window.asio_channels[slot].contains(hwnd)
                                || window.asio_channel_labels[slot].contains(hwnd)
                            {
                                Some(backend == OutputBackend::Asio)
                            } else {
                                None
                            }
                        });
                        assert_eq!(
                            IsWindowVisible(*hwnd).as_bool(),
                            index == page && output.unwrap_or(true)
                        );
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "Windows の設定窓でキー編集と実コントロールの配置を確認する実機 GUI 試験"]
    fn hotkey_rows_roundtrip_preserve_drafts_and_fit_client_area() {
        let settings = Settings::default();
        let mut window = SettingsWindow::new(&settings, HICON::default(), "").unwrap();
        unsafe {
            use windows::Win32::UI::Controls::TCM_GETITEMCOUNT;
            assert_eq!(SendMessageW(window.tab, TCM_GETITEMCOUNT, None, None).0, 2);
            for combo in
                window
                    .devices
                    .into_iter()
                    .chain([window.app, window.overlay, window.startup])
            {
                let rect = client_rect(window.hwnd, combo);
                assert_eq!(
                    SendMessageW(combo, CB_GETDROPPEDWIDTH, None, None).0,
                    (rect.right - rect.left) as isize,
                    "展開幅は閉じた欄と同じ幅"
                );
            }
        }
        let basic_order = [
            window.overlay,
            window.startup,
            window.devices[0],
            window.app,
            window.port,
            window.outputs[0],
            window.outputs[1],
        ];
        for controls in basic_order.windows(2) {
            assert!(
                client_rect(window.hwnd, controls[0]).bottom
                    <= client_rect(window.hwnd, controls[1]).top
            );
        }
        assert_eq!(window.read().unwrap().hotkeys, settings.hotkeys);
        let ordered: Vec<_> = [5, 4, 0, 1, 2, 3]
            .into_iter()
            .map(|i| client_rect(window.hwnd, window.keys[i][0]))
            .collect();
        for pair in ordered.windows(2) {
            assert!(pair[0].bottom < pair[1].top);
        }
        for row in &window.keys {
            for pair in [row[0], row[2], row[1], row[4], row[3], row[5], row[6]].windows(2) {
                assert!(
                    client_rect(window.hwnd, pair[0]).right
                        <= client_rect(window.hwnd, pair[1]).left
                );
            }
        }
        unsafe {
            for (id, expected) in [
                (super::BROWSER_HELP, Command::BrowserInstallHelp),
                (super::BROWSER_SETUP_HELP, Command::BrowserSetupHelp),
                (super::REPOSITORY_LINK, Command::OpenRepository),
            ] {
                clear();
                let link = GetDlgItem(Some(window.hwnd), id as i32).unwrap();
                SendMessageW(link, BM_CLICK, None, None);
                assert_eq!(drain(), [(expected, false)]);
            }
        }
        unsafe {
            use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
            super::check(window.inputs[0], false);
            window.input_selection_changed();
            assert!(!IsWindowEnabled(window.devices[0]).as_bool());
            assert!(!IsWindowEnabled(window.keys[0][0]).as_bool());
            assert!(!window.read().unwrap().input_enabled[0]);
            assert_eq!(window.read().unwrap().hotkeys, settings.hotkeys);
            window.set_applying(true);
            window.set_applying(false);
            assert!(!IsWindowEnabled(window.devices[0]).as_bool());
            super::check(window.inputs[0], true);
            window.input_selection_changed();
            assert!(IsWindowEnabled(window.devices[0]).as_bool());
            assert!(IsWindowEnabled(window.keys[0][0]).as_bool());
        }
        let mut draft: [Hotkey; HOTKEY_COUNT] = std::array::from_fn(|index| Hotkey {
            enabled: index != 1,
            shift: index == 0,
            shift_side: if index == 0 {
                super::ModifierSide::Left
            } else {
                super::ModifierSide::Either
            },
            ctrl: index == 1,
            ctrl_side: if index == 1 {
                super::ModifierSide::Right
            } else {
                super::ModifierSide::Either
            },
            win: index == 2,
            win_side: if index == 2 {
                super::ModifierSide::Both
            } else {
                super::ModifierSide::Either
            },
            alt: index == 3,
            alt_side: if index == 3 {
                super::ModifierSide::Either
            } else {
                super::ModifierSide::Either
            },
            key: ["A", "F24", "Z", "F5", "F6", "F7"][index].into(),
            mode: if index % 2 == 0 {
                crate::key_binding::KeyMode::Override
            } else {
                crate::key_binding::KeyMode::Coexist
            },
        });
        for (index, binding) in draft.iter().enumerate() {
            window.set_hotkey_for_test(index, binding);
        }
        assert_eq!(window.read().unwrap().hotkeys, draft);
        unsafe {
            use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
            assert!(IsWindowEnabled(window.keys[1][0]).as_bool());
            for hwnd in &window.keys[1][1..] {
                assert!(!IsWindowEnabled(*hwnd).as_bool());
            }
            window.set_applying(true);
            assert!(!IsWindowEnabled(window.keys[0][0]).as_bool());
            window.set_applying(false);
            assert!(IsWindowEnabled(window.keys[0][5]).as_bool());
            assert!(!IsWindowEnabled(window.keys[1][5]).as_bool());
            // 未割当の行も「有効」を先にチェックすればキーを選べる。
            super::check(window.keys[4][0], false);
            window.key_selection_changed();
            assert!(!IsWindowEnabled(window.keys[4][5]).as_bool());
            super::check(window.keys[4][0], true);
            window.key_selection_changed();
            assert!(IsWindowEnabled(window.keys[4][5]).as_bool());
        }
        window.message("検証中");
        window.refresh().unwrap();
        assert_eq!(window.read().unwrap().hotkeys, draft);

        select_key(&window, 0, "なし");
        assert!(!checked(window.keys[0][0]));
        draft[0].enabled = false;
        draft[0].key = "None".into();
        assert_eq!(window.read().unwrap().hotkeys, draft);
        select_key(&window, 0, "B");
        assert!(
            !checked(window.keys[0][0]),
            "別のキーを選んでも有効化しない"
        );
        draft[0].key = "B".into();
        assert_eq!(window.read().unwrap().hotkeys, draft);

        draft[0].enabled = true;
        window.set_hotkey_for_test(0, &draft[0]);
        window.set_hotkey_for_test(1, &draft[0]);
        assert!(window.read().unwrap_err().contains("同じキー"));
        draft[1] = draft[0].clone();
        draft[1].enabled = false;
        window.set_hotkey_for_test(1, &draft[1]);
        assert_eq!(window.read().unwrap().hotkeys, draft);
        window.refresh().unwrap();
        assert_eq!(window.read().unwrap().hotkeys, draft);

        window.set_page(0);
        window.show();
        unsafe {
            use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETSEL};
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
            // SetFocusは以前のフォーカスがない場合、成功してもNULLを返す。
            let _ = SetFocus(Some(window.labels[0]));
            assert_eq!(GetFocus(), window.labels[0]);
            SendMessageW(
                window.labels[0],
                EM_SETSEL,
                Some(WPARAM(1)),
                Some(LPARAM(3)),
            );
            let focus = GetFocus();
            let selection = SendMessageW(window.labels[0], EM_GETSEL, None, None);
            for _ in 0..5 {
                window.show();
            }
            assert_eq!(GetFocus(), focus);
            assert_eq!(
                SendMessageW(window.labels[0], EM_GETSEL, None, None),
                selection
            );
            assert!(!window.dialog_message(&MSG {
                hwnd: window.hwnd,
                message: WM_TIMER,
                ..Default::default()
            }));
            assert!(!window.dialog_message(&MSG {
                message: WM_KEYDOWN,
                ..Default::default()
            }));
        }
        assert_visible_layout(&window);
        let saved = window.read().unwrap();
        drop(window);
        let reopened = SettingsWindow::new(&saved, HICON::default(), "").unwrap();
        assert_eq!(reopened.read().unwrap().hotkeys, draft);
    }
}
