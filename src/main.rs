#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod annotate;
mod autostart;
mod capture;
mod ocr;
mod overlay;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

static CTX: OnceLock<egui::Context> = OnceLock::new();

#[derive(Clone, Copy)]
struct OverlayLockRect { x: i32, y: i32, w: i32, h: i32 }
static OVERLAY_LOCK: std::sync::Mutex<Option<OverlayLockRect>> = std::sync::Mutex::new(None);
static OLD_WNDPROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static WNDPROC_HOOKED: AtomicBool = AtomicBool::new(false);

fn log_dir() -> std::path::PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    std::path::PathBuf::from(base).join("rustshot")
}

fn log(msg: impl AsRef<str>) {
    use std::io::Write;
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("rustshot.log"))
    {
        let _ = writeln!(
            f,
            "[{}] {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            msg.as_ref()
        );
    }
}

fn wake() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Мост от крейта `log` (eframe/egui/winit) в наш файл лога.
struct FileLogger;

static FILE_LOGGER: FileLogger = FileLogger;

impl log::Log for FileLogger {
    fn enabled(&self, meta: &log::Metadata) -> bool {
        // подробности — только для eframe; остальное по порогу max_level
        meta.target().starts_with("eframe") || meta.level() <= log::Level::Info
    }

    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        log(format!("[{} {}] {}", r.level(), r.target(), r.args()));
    }

    fn flush(&self) {}
}

fn copy_image(img: &image::RgbaImage) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| format!("буфер: {e}"))?;
    cb.set_image(arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: std::borrow::Cow::Borrowed(img.as_raw()),
    })
    .map_err(|e| format!("буфер: {e}"))
}

fn copy_text(text: &str) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| format!("буфер: {e}"))?;
    cb.set_text(text.to_string())
        .map_err(|e| format!("буфер: {e}"))
}

/// Принудительно отдаёт фокус окну оверлея (Windows любит не отдавать его).


unsafe extern "system" fn overlay_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::{LRESULT, WPARAM, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, SWP_NOMOVE, SWP_NOSIZE, WINDOWPOS, WM_WINDOWPOSCHANGING,
        WM_SYSCOMMAND, WNDPROC,
    };
    const SC_MOVE: usize = 0xF010;

    if msg == WM_SYSCOMMAND && (wparam.0 & 0xFFF0) == SC_MOVE {
        if OVERLAY_LOCK.lock().ok().and_then(|g| *g).is_some() {
            return LRESULT(0);
        }
    }
    if msg == WM_WINDOWPOSCHANGING {
        if let Some(lock) = OVERLAY_LOCK.lock().ok().and_then(|g| *g) {
            let wp = &mut *(lparam.0 as *mut WINDOWPOS);
            wp.x = lock.x;
            wp.y = lock.y;
            wp.cx = lock.w;
            wp.cy = lock.h;
            wp.flags |= SWP_NOMOVE | SWP_NOSIZE;
        }
    }

    let old = OLD_WNDPROC.load(Ordering::Relaxed);
    if old != 0 {
        let old: WNDPROC = std::mem::transmute(old);
        CallWindowProcW(old, hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

fn set_overlay_lock(rect: Option<crate::OverlayLockRect>) {
    if let Ok(mut g) = OVERLAY_LOCK.lock() {
        *g = rect;
    }
}

fn install_overlay_wndproc() {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowLongPtrW, SetWindowLongPtrW, GWLP_WNDPROC};
    use windows::core::{PCWSTR, w};
    if WNDPROC_HOOKED.load(Ordering::Relaxed) {
        return;
    }
    unsafe {
        let Ok(hwnd) = FindWindowW(PCWSTR::null(), w!("rustshot")) else { return; };
        let old = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
        if old == 0 {
            return;
        }
        OLD_WNDPROC.store(old, Ordering::Relaxed);
        let new_proc = overlay_wndproc as *const () as isize;
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, new_proc);
        WNDPROC_HOOKED.store(true, Ordering::Relaxed);
        log("wndproc hook установлен (блокировка move для оверлея)");
    }
}
fn focus_our_window() {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, FindWindowW, GetForegroundWindow, GetWindowThreadProcessId,
        SetForegroundWindow,
    };
    use windows::core::{PCWSTR, w};

    unsafe {
        let Ok(hwnd) = FindWindowW(PCWSTR::null(), w!("rustshot")) else {
            log("фокус: окно не найдено");
            return;
        };
        let me = GetCurrentThreadId();
        let fg = GetForegroundWindow();
        let fg_thread = if fg.0.is_null() {
            me
        } else {
            GetWindowThreadProcessId(fg, None)
        };
        let attached = fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
    }
}

fn pictures_dir() -> std::path::PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    let pics = std::path::PathBuf::from(&home).join("Pictures");
    if pics.is_dir() {
        pics
    } else {
        std::path::PathBuf::from(home)
    }
}

fn config_path() -> std::path::PathBuf {
    log_dir().join("config.txt")
}

#[derive(Clone, Debug)]
struct AppConfig {
    hotkey: Option<String>,
    pipette_format: overlay::PipetteFormat,
    toolbar_offset: egui::Vec2,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: None,
            pipette_format: overlay::PipetteFormat::HexUpper,
            toolbar_offset: egui::vec2(0.0, -24.0),
        }
    }
}

fn load_config() -> AppConfig {
    let mut cfg = AppConfig::default();
    let Ok(text) = std::fs::read_to_string(config_path()) else { return cfg; };
    for line in text.lines() {
        let line = line.trim();
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "hotkey" if !v.is_empty() => cfg.hotkey = Some(v.to_string()),
                "pipette_format" => cfg.pipette_format = overlay::PipetteFormat::from_str(v),
                "toolbar_offset" => {
                    if let Some((x, y)) = v.split_once(',') {
                        if let (Ok(x), Ok(y)) = (x.trim().parse::<f32>(), y.trim().parse::<f32>()) {
                            if x.is_finite() && y.is_finite() {
                                cfg.toolbar_offset = egui::vec2(x, y);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    cfg
}

fn save_config(
    hotkey: Option<HotKey>,
    pipette_format: overlay::PipetteFormat,
    toolbar_offset: egui::Vec2,
) {
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut out = String::new();
    if let Some(hk) = hotkey {
        out.push_str(&format!("hotkey={}\n", hk.into_string()));
    }
    out.push_str(&format!("pipette_format={}\n", pipette_format.as_str()));
    out.push_str(&format!("toolbar_offset={:.1},{:.1}\n", toolbar_offset.x, toolbar_offset.y));
    let _ = std::fs::write(config_path(), out);
}

fn code_label(code: Code) -> String {
    let name = code.to_string();
    if let Some(rest) = name.strip_prefix("Key") {
        return rest.to_string();
    }
    if let Some(rest) = name.strip_prefix("Digit") {
        return rest.to_string();
    }
    match name.as_str() {
        "PrintScreen" => "PrtScr".into(),
        "Escape" => "Esc".into(),
        "ArrowUp" => "↑".into(),
        "ArrowDown" => "↓".into(),
        "ArrowLeft" => "←".into(),
        "ArrowRight" => "→".into(),
        "PageUp" => "PgUp".into(),
        "PageDown" => "PgDn".into(),
        _ => name,
    }
}

fn format_hotkey(hk: HotKey) -> String {
    let mut parts: Vec<String> = Vec::new();
    if hk.mods.contains(Modifiers::CONTROL) {
        parts.push("Ctrl".into());
    }
    if hk.mods.contains(Modifiers::ALT) {
        parts.push("Alt".into());
    }
    if hk.mods.contains(Modifiers::SHIFT) {
        parts.push("Shift".into());
    }
    if hk.mods.contains(Modifiers::META) {
        parts.push("Win".into());
    }
    parts.push(code_label(hk.key));
    parts.join("+")
}

fn is_function_key(code: Code) -> bool {
    use Code::*;
    matches!(
        code,
        F1 | F2
            | F3
            | F4
            | F5
            | F6
            | F7
            | F8
            | F9
            | F10
            | F11
            | F12
            | F13
            | F14
            | F15
            | F16
            | F17
            | F18
            | F19
            | F20
            | F21
            | F22
            | F23
            | F24
    )
}

fn egui_modifiers(m: egui::Modifiers) -> Modifiers {
    let mut out = Modifiers::empty();
    if m.ctrl {
        out |= Modifiers::CONTROL;
    }
    if m.alt {
        out |= Modifiers::ALT;
    }
    if m.shift {
        out |= Modifiers::SHIFT;
    }
    out
}

fn egui_to_code(key: egui::Key) -> Option<Code> {
    use egui::Key as K;
    Some(match key {
        K::A => Code::KeyA,
        K::B => Code::KeyB,
        K::C => Code::KeyC,
        K::D => Code::KeyD,
        K::E => Code::KeyE,
        K::F => Code::KeyF,
        K::G => Code::KeyG,
        K::H => Code::KeyH,
        K::I => Code::KeyI,
        K::J => Code::KeyJ,
        K::K => Code::KeyK,
        K::L => Code::KeyL,
        K::M => Code::KeyM,
        K::N => Code::KeyN,
        K::O => Code::KeyO,
        K::P => Code::KeyP,
        K::Q => Code::KeyQ,
        K::R => Code::KeyR,
        K::S => Code::KeyS,
        K::T => Code::KeyT,
        K::U => Code::KeyU,
        K::V => Code::KeyV,
        K::W => Code::KeyW,
        K::X => Code::KeyX,
        K::Y => Code::KeyY,
        K::Z => Code::KeyZ,
        K::Num0 => Code::Digit0,
        K::Num1 => Code::Digit1,
        K::Num2 => Code::Digit2,
        K::Num3 => Code::Digit3,
        K::Num4 => Code::Digit4,
        K::Num5 => Code::Digit5,
        K::Num6 => Code::Digit6,
        K::Num7 => Code::Digit7,
        K::Num8 => Code::Digit8,
        K::Num9 => Code::Digit9,
        K::F1 => Code::F1,
        K::F2 => Code::F2,
        K::F3 => Code::F3,
        K::F4 => Code::F4,
        K::F5 => Code::F5,
        K::F6 => Code::F6,
        K::F7 => Code::F7,
        K::F8 => Code::F8,
        K::F9 => Code::F9,
        K::F10 => Code::F10,
        K::F11 => Code::F11,
        K::F12 => Code::F12,
        K::F13 => Code::F13,
        K::F14 => Code::F14,
        K::F15 => Code::F15,
        K::F16 => Code::F16,
        K::F17 => Code::F17,
        K::F18 => Code::F18,
        K::F19 => Code::F19,
        K::F20 => Code::F20,
        K::F21 => Code::F21,
        K::F22 => Code::F22,
        K::F23 => Code::F23,
        K::F24 => Code::F24,
        K::PrintScreen => Code::PrintScreen,
        K::Insert => Code::Insert,
        K::Delete => Code::Delete,
        K::Home => Code::Home,
        K::End => Code::End,
        K::PageUp => Code::PageUp,
        K::PageDown => Code::PageDown,
        K::Space => Code::Space,
        K::Tab => Code::Tab,
        K::Escape => Code::Escape,
        K::Enter => Code::Enter,
        K::Backspace => Code::Backspace,
        K::ArrowUp => Code::ArrowUp,
        K::ArrowDown => Code::ArrowDown,
        K::ArrowLeft => Code::ArrowLeft,
        K::ArrowRight => Code::ArrowRight,
        K::Backtick => Code::Backquote,
        K::Minus => Code::Minus,
        K::Plus | K::Equals => Code::Equal,
        K::OpenBracket => Code::BracketLeft,
        K::CloseBracket => Code::BracketRight,
        K::Semicolon => Code::Semicolon,
        K::Comma => Code::Comma,
        K::Period => Code::Period,
        K::Slash => Code::Slash,
        _ => return None,
    })
}

struct App {
    overlay: Option<overlay::Overlay>,
    sizing: Option<(capture::ScreenShot, u32)>,
    capture_req: Arc<AtomicBool>,
    quit_req: Arc<AtomicBool>,
    settings_req: Arc<AtomicBool>,
    hotkey_mgr: Option<GlobalHotKeyManager>,
    tray: Option<tray_icon::TrayIcon>,
    autostart_item: Option<muda::CheckMenuItem>,
    menu_cap: Option<muda::MenuItem>,
    autostart_req: Arc<AtomicBool>,
    hidden: bool,
    hotkey: Option<HotKey>,
    hotkey_label: String,
    settings_open: bool,
    capturing: bool,
    autostart_on: bool,
    hotkey_err: Option<String>,
    pipette_format: overlay::PipetteFormat,
    toolbar_offset: egui::Vec2,
    focus_tries: u8,
    save_pending: bool,
    first_frame_done: bool,
    startup_hide_pending: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let _ = CTX.set(cc.egui_ctx.clone());
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        log("старт");

        let capture_req = Arc::new(AtomicBool::new(false));
        let quit_req = Arc::new(AtomicBool::new(false));
        let autostart_req = Arc::new(AtomicBool::new(false));

        let settings_req = Arc::new(AtomicBool::new(false));

        // глобальный хоткей: сначала из config.txt, иначе Ctrl+Shift+S → Ctrl+Alt+S → Ctrl+Shift+PrtScr
        let cfg = load_config();
        let pipette_format = cfg.pipette_format;
        let toolbar_offset = cfg.toolbar_offset;

        // Hotkey: config first, then fallbacks.
        let mut hotkey_mgr = None;
        let mut hotkey = None;
        let mut hotkey_label = String::from("not registered");
        match GlobalHotKeyManager::new() {
            Ok(mgr) => {
                let defaults = [
                    HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyS),
                    HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyS),
                    HotKey::new(
                        Some(Modifiers::CONTROL | Modifiers::SHIFT),
                        Code::PrintScreen,
                    ),
                ];
                let mut candidates: Vec<HotKey> = Vec::new();
                if let Some(saved) = cfg.hotkey.as_deref() {
                    match saved.parse::<HotKey>() {
                        Ok(hk) => candidates.push(hk),
                        Err(e) => log(format!("config: bad hotkey {saved:?}: {e}")),
                    }
                }
                candidates.extend(defaults);
                for hk in candidates {
                    match mgr.register(hk) {
                        Ok(()) => {
                            hotkey_label = format_hotkey(hk);
                            hotkey = Some(hk);
                            log(format!("hotkey {} registered", hk.into_string()));
                            break;
                        }
                        Err(e) => {
                            log(format!("hotkey {} busy: {e}", hk.into_string()));
                        }
                    }
                }
                if hotkey.is_none() {
                    log("no hotkey registered");
                }
                let flag = capture_req.clone();
                std::thread::spawn(move || {
                    let rx = GlobalHotKeyEvent::receiver();
                    while let Ok(_ev) = rx.recv() {
                        flag.store(true, Ordering::SeqCst);
                        wake();
                    }
                });
                hotkey_mgr = Some(mgr);
            }
            Err(e) => {
                let msg = format!("GlobalHotKeyManager failed: {e}");
                log(&msg);
            }
        }

        let mut tray = None;
        let autostart_item;
        let menu_cap;
        {
            let menu = muda::Menu::new();
            let cap = muda::MenuItem::new(format!("Скриншот  ({hotkey_label})"), true, None);
            let settings = muda::MenuItem::new("Настройки…", true, None);
            let auto = muda::CheckMenuItem::new(
                "Автозапуск с Windows",
                true,
                autostart::is_enabled(),
                None,
            );
            let quit = muda::MenuItem::new("Выход", true, None);
            let sep = muda::PredefinedMenuItem::separator();
            let _ = menu.append_items(&[&cap, &settings, &sep, &auto, &quit]);
            let cap_id = cap.id().clone();
            let settings_id = settings.id().clone();
            let quit_id = quit.id().clone();
            let auto_id = auto.id().clone();

            let mut builder = tray_icon::TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(format!("rustshot — {hotkey_label}"));
            if let Ok(icon) = tray_icon::Icon::from_rgba(make_icon(), 32, 32) {
                builder = builder.with_icon(icon);
            }
            match builder.build() {
                Ok(t) => {
                    log("трей создан");
                    tray = Some(t);
                }
                Err(e) => log(format!("трей не создан: {e}")),
            }

            let flag = capture_req.clone();
            let qflag = quit_req.clone();
            let aflag = autostart_req.clone();
            let sflag = settings_req.clone();
            std::thread::spawn(move || {
                let rx = muda::MenuEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if ev.id == cap_id {
                        flag.store(true, Ordering::SeqCst);
                        wake();
                    } else if ev.id == settings_id {
                        sflag.store(true, Ordering::SeqCst);
                        wake();
                    } else if ev.id == quit_id {
                        qflag.store(true, Ordering::SeqCst);
                        wake();
                    } else if ev.id == auto_id {
                        aflag.store(true, Ordering::SeqCst);
                        wake();
                    }
                }
            });

            let flag = capture_req.clone();
            std::thread::spawn(move || {
                let rx = tray_icon::TrayIconEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if let tray_icon::TrayIconEvent::Click {
                        button: tray_icon::MouseButton::Left,
                        button_state: tray_icon::MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        flag.store(true, Ordering::SeqCst);
                        wake();
                    }
                }
            });

            autostart_item = Some(auto);
            menu_cap = Some(cap);
        }

        Self {
            overlay: None,
            sizing: None,
            capture_req,
            quit_req,
            settings_req,
            hotkey_mgr,
            tray,
            autostart_item,
            menu_cap,
            autostart_req,
            hidden: false,
            hotkey,
            hotkey_label,
            settings_open: false,
            capturing: false,
            autostart_on: autostart::is_enabled(),
            hotkey_err: None,
            pipette_format,
            toolbar_offset,
            focus_tries: 0,
            save_pending: false,
            first_frame_done: false,
            startup_hide_pending: false,
        }
    }

    fn open_settings(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        self.settings_open = true;
        self.capturing = false;
        self.hotkey_err = None;
        self.autostart_on = autostart::is_enabled();
        self.hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Title("rustshot — настройки".into()));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::Normal,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(520.0, 330.0)));
        if let Some(cmd) = egui::ViewportCommand::center_on_screen(ctx) {
            ctx.send_viewport_cmd(cmd);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn close_settings(&mut self, ctx: &egui::Context) {
        self.settings_open = false;
        self.capturing = false;
        self.hide_window(ctx);
    }

    fn apply_hotkey(&mut self, hk: HotKey) -> Result<(), String> {
        if self.hotkey == Some(hk) {
            return Ok(());
        }
        let attempt = {
            let Some(mgr) = self.hotkey_mgr.as_ref() else {
                return Err("менеджер глобальных хоткеев недоступен".into());
            };
            if let Some(old) = self.hotkey {
                let _ = mgr.unregister(old);
            }
            let result = mgr.register(hk);
            if result.is_err() {
                if let Some(old) = self.hotkey {
                    let _ = mgr.register(old);
                }
            }
            result
        };
        match attempt {
            Ok(()) => {
                self.hotkey = Some(hk);
                self.hotkey_label = format_hotkey(hk);
                save_config(Some(hk), self.pipette_format, self.toolbar_offset);
                if let Some(item) = &self.menu_cap {
                    item.set_text(format!("Скриншот  ({})", self.hotkey_label));
                }
                if let Some(tray) = &self.tray {
                    let _ = tray.set_tooltip(Some(format!("rustshot — {}", self.hotkey_label)));
                }
                log(format!("хоткей {} применён", hk.into_string()));
                Ok(())
            }
            Err(e) => Err(format!("Комбинация занята: {e}")),
        }
    }

    fn poll_hotkey_capture(&mut self, ctx: &egui::Context) {
        let pressed = ctx.input(|i| {
            for event in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } = event
                {
                    return Some((*key, *modifiers));
                }
            }
            None
        });
        let Some((key, mods)) = pressed else {
            return;
        };
        let mods = egui_modifiers(mods);
        let Some(code) = egui_to_code(key) else {
            return;
        };
        if mods.is_empty() && code == Code::Escape {
            self.capturing = false;
            self.hotkey_err = None;
            return;
        }
        if mods.is_empty() && !is_function_key(code) && code != Code::PrintScreen {
            self.hotkey_err = Some("Нужен хотя бы один модификатор: Ctrl, Alt или Shift".into());
            return;
        }
        let hk = HotKey::new(Some(mods), code);
        match self.apply_hotkey(hk) {
            Ok(()) => {
                self.capturing = false;
                self.hotkey_err = None;
            }
            Err(e) => self.hotkey_err = Some(e),
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.capturing {
            self.poll_hotkey_capture(&ctx);
        }

        let mut close = false;
        let mut toggle_auto = false;

        egui::Frame::default()
            .inner_margin(egui::Margin::same(18))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("rustshot").size(22.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Готово").clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(16.0);
                ui.label(egui::RichText::new("Глобальный хоткей").strong());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let text = if self.capturing {
                        "Нажмите комбинацию…".to_string()
                    } else {
                        self.hotkey_label.clone()
                    };
                    let button = egui::Button::new(egui::RichText::new(text).size(16.0).strong());
                    if ui.add_sized([250.0, 36.0], button).clicked() && !self.capturing {
                        self.capturing = true;
                        self.hotkey_err = None;
                    }
                    if self.capturing {
                        if ui.button("Отмена").clicked() {
                            self.capturing = false;
                            self.hotkey_err = None;
                        }
                    } else {
                        ui.label(
                            egui::RichText::new("нажми, чтобы поменять")
                                .size(12.0)
                                .weak(),
                        );
                    }
                });
                if let Some(err) = &self.hotkey_err {
                    ui.add_space(4.0);
                    ui.colored_label(egui::Color32::from_rgb(235, 110, 110), err);
                }
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(if self.capturing {
                        "Ctrl / Alt / Shift + клавиша. Esc — отмена."
                    } else {
                        "Нужен хотя бы один модификатор. F1–F24 и PrtScr можно без."
                    })
                    .size(12.0)
                    .weak(),
                );
                ui.add_space(14.0);
                ui.separator();
                ui.add_space(8.0);

                ui.label(egui::RichText::new("?????? ???????").strong());
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let mut changed = false;
                    for fmt in overlay::PipetteFormat::ALL {
                        changed |= ui.radio_value(&mut self.pipette_format, fmt, fmt.label()).changed();
                    }
                    if changed {
                        save_config(self.hotkey, self.pipette_format, self.toolbar_offset);
                        if let Some(ov) = self.overlay.as_mut() {
                            ov.set_pipette_format(self.pipette_format);
                        }
                    }
                });
                ui.label(
                    egui::RichText::new("???? ?????????? ? ????? ??? ????? ???????? (I).")
                        .size(12.0)
                        .weak(),
                );
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
                if ui
                    .checkbox(&mut self.autostart_on, "Автозапуск с Windows")
                    .changed()
                {
                    toggle_auto = true;
                }
                ui.label(
                    egui::RichText::new("Хоткей работает глобально, в любой программе.")
                        .size(12.0)
                        .weak(),
                );
            });

        if toggle_auto {
            match autostart::set(self.autostart_on) {
                Ok(()) => log(format!(
                    "автозапуск {}",
                    if self.autostart_on {
                        "включён"
                    } else {
                        "выключен"
                    }
                )),
                Err(e) => log(format!("автозапуск: {e}")),
            }
            if let Some(item) = &self.autostart_item {
                item.set_checked(autostart::is_enabled());
            }
            self.autostart_on = autostart::is_enabled();
        }
        if close {
            self.close_settings(&ctx);
        }
    }

    fn begin_capture(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || self.sizing.is_some() {
            return;
        }
        match capture::capture_virtual_desktop() {
            Ok(shot) => {
                log(format!(
                    "Снимок {}x{} scale={} rect=({},{} {}x{})",
                    shot.image.width(),
                    shot.image.height(),
                    shot.scale,
                    shot.rect.x,
                    shot.rect.y,
                    shot.rect.w,
                    shot.rect.h
                ));
                self.sizing = Some((shot, 0));
                ctx.request_repaint();
            }
            Err(e) => log(format!("Ошибка снимка: {e}")),
        }
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        set_overlay_lock(None);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        self.hidden = true;
    }

    /// Ставит окно ровно на монитор снимка. Возвращает true, когда размер/позиция совпали.
    fn position_for_shot(&mut self, ctx: &egui::Context) -> bool {
        let Some((shot, tries)) = &mut self.sizing else {
            return false;
        };
        let ppp = ctx.pixels_per_point();
        let target_pos = egui::vec2(shot.rect.x as f32, shot.rect.y as f32);
        let target_size = egui::vec2(shot.rect.w as f32, shot.rect.h as f32);

        let view = ctx.input(|i| i.viewport().clone());
        let actual_pos = view.outer_rect.map(|r| egui::vec2(r.min.x, r.min.y) * ppp);
        let actual_size = view.inner_rect.map(|r| r.size() * ppp);

        let pos_ok = actual_pos
            .map(|p| (p.x - target_pos.x).abs() <= 2.0 && (p.y - target_pos.y).abs() <= 2.0)
            .unwrap_or(false);
        let size_ok = actual_size
            .map(|s| (s.x - target_size.x).abs() <= 2.0 && (s.y - target_size.y).abs() <= 2.0)
            .unwrap_or(false);

        if pos_ok && size_ok {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::AlwaysOnTop,
            ));
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.hidden = false;
            let shot = self.sizing.take().unwrap().0;
            let ppp = ctx.pixels_per_point();
            set_overlay_lock(Some(OverlayLockRect { x: shot.rect.x, y: shot.rect.y, w: shot.rect.w, h: shot.rect.h }));
            install_overlay_wndproc();
            let mut ov = overlay::Overlay::new(
                shot.image,
                shot.rect,
                shot.cursor_mon,
                ppp,
            );
            ov.set_pipette_format(self.pipette_format);
            ov.toolbar_offset = self.toolbar_offset;
            self.overlay = Some(ov);
            self.focus_tries = 6;
            return true;
        }

        // страховка: если размер/позиция почему-то не подтверждаются (окно скрыто
        // и winit не отдаёт реальные габариты) — просто показываем как есть
        if *tries > 30 {
            log(format!(
                "позиция не подтвердилась за {} попыток, показываю как есть",
                *tries
            ));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::AlwaysOnTop,
            ));
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.hidden = false;
            let shot = self.sizing.take().unwrap().0;
            let ppp = ctx.pixels_per_point();
            set_overlay_lock(Some(OverlayLockRect { x: shot.rect.x, y: shot.rect.y, w: shot.rect.w, h: shot.rect.h }));
            install_overlay_wndproc();
            let mut ov = overlay::Overlay::new(
                shot.image,
                shot.rect,
                shot.cursor_mon,
                ppp,
            );
            ov.set_pipette_format(self.pipette_format);
            ov.toolbar_offset = self.toolbar_offset;
            self.overlay = Some(ov);
            self.focus_tries = 6;
            return true;
        }

        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
            target_pos.x / ppp,
            target_pos.y / ppp,
        )));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
            target_size.x / ppp,
            target_size.y / ppp,
        )));
        *tries += 1;
        ctx.request_repaint();
        false
    }

    /// Запоминает смещение тулбара перед закрытием оверлея.
    fn remember_toolbar_offset(&mut self) {
        if let Some(ov) = self.overlay.as_ref() {
            self.toolbar_offset = ov.toolbar_offset;
            save_config(self.hotkey, self.pipette_format, self.toolbar_offset);
        }
    }

    fn finish(&mut self, ctx: &egui::Context, action: overlay::Action) {
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        match action {
            overlay::Action::Copy => {
                if let Some(img) = ov.output_image() {
                    match copy_image(&img) {
                        Ok(()) => log(format!("скопировано {}x{}", img.width(), img.height())),
                        Err(e) => {
                            log(&e);
                            ov.set_toast(ctx, e);
                            return;
                        }
                    }
                }
            }
            overlay::Action::Save => {
                if !ov.has_selection() {
                    return;
                }
                // Диалог откроется в следующем проходе (logic), когда окно
                // уже перестанет быть always-on-top — иначе он прячется под оверлеем.
                self.save_pending = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                    egui::WindowLevel::Normal,
                ));
                ctx.request_repaint();
                return;
            }
            overlay::Action::Ocr => {
                if let Some(img) = ov.output_image() {
                    match ocr::ocr_rgba(&img) {
                        Ok(text) if !text.trim().is_empty() => {
                            let msg = match copy_text(&text) {
                                Ok(()) => format!(
                                    "Текст распознан и скопирован ({} симв.)",
                                    text.chars().count()
                                ),
                                Err(e) => e,
                            };
                            log(format!("ocr: {} символов", text.chars().count()));
                            ov.set_toast(ctx, msg);
                            return;
                        }
                        Ok(_) => {
                            ov.set_toast(ctx, "Текст не найден");
                            return;
                        }
                        Err(e) => {
                            log(format!("ocr error: {e}"));
                            ov.set_toast(ctx, format!("OCR: {e}"));
                            return;
                        }
                    }
                }
            }
            overlay::Action::Cancel => log("отмена"),
            overlay::Action::None => return,
        }

        self.remember_toolbar_offset();
        self.overlay = None;
        self.hide_window(ctx);
    }

    /// Возвращает окно оверлея «на место» после диалога сохранения.
    fn restore_overlay_window(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.focus_tries = 3;
        ctx.request_repaint();
    }

    /// Вызывается из `logic` — окно уже не always-on-top, диалог виден.
    fn do_save(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(ov) = self.overlay.as_ref() else {
            return;
        };
        let Some(img) = ov.output_image() else {
            self.restore_overlay_window(ctx);
            return;
        };
        let name = format!(
            "Screenshot_{}.png",
            chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
        );
        log("сохранение: открываю диалог");
        let picked = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Сохранить скриншот")
            .set_directory(pictures_dir())
            .set_file_name(&name)
            .add_filter("PNG", &["png"])
            .add_filter("JPEG", &["jpg", "jpeg"])
            .save_file();
        log(format!("сохранение: диалог закрыт, выбор={picked:?}"));

        let Some(mut path) = picked else {
            self.restore_overlay_window(ctx);
            if let Some(ov) = self.overlay.as_mut() {
                ov.set_toast(ctx, "Сохранение отменено");
            }
            return;
        };
        if path.extension().is_none() {
            path.set_extension("png");
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let res = if ext == "jpg" || ext == "jpeg" {
            img.save_with_format(&path, image::ImageFormat::Jpeg)
        } else {
            img.save(&path)
        };
        match res {
            Ok(()) => {
                log(format!("сохранено {}", path.display()));
                let _ = copy_image(&img);
                self.remember_toolbar_offset();
                self.overlay = None;
                self.hide_window(ctx);
            }
            Err(e) => {
                let msg = format!("не сохранилось: {e}");
                log(&msg);
                self.restore_overlay_window(ctx);
                if let Some(ov) = self.overlay.as_mut() {
                    ov.set_toast(ctx, msg);
                }
            }
        }
    }
}

fn make_icon() -> Vec<u8> {
    // 32x32: скруглённый квадрат с белой рамкой и точкой
    let mut data = vec![0u8; 32 * 32 * 4];
    for y in 0..32i32 {
        for x in 0..32i32 {
            let i = ((y * 32 + x) * 4) as usize;
            let cx = (x - 15) as f32;
            let cy = (y - 15) as f32;
            let d = (cx * cx + cy * cy).sqrt();
            if d < 13.5 {
                if (d - 11.0).abs() < 1.2 || d < 3.0 {
                    data[i] = 255;
                    data[i + 1] = 255;
                    data[i + 2] = 255;
                    data[i + 3] = 255;
                } else {
                    data[i] = 232;
                    data[i + 1] = 58;
                    data[i + 2] = 155;
                    data[i + 3] = 255;
                }
            }
        }
    }
    data
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.quit_req.swap(false, Ordering::SeqCst) {
            log("выход");
            self.tray = None;
            self.hotkey_mgr = None;
            // ВАЖНО: ViewportCommand::Close снова приходит как close_requested,
            // а его мы перехватываем и «прячемся в трей» — процесс оставался жить.
            // Поэтому выходим напрямую.
            std::process::exit(0);
        }

        if self.settings_req.swap(false, Ordering::SeqCst) {
            self.open_settings(ctx);
        }

        if self.autostart_req.swap(false, Ordering::SeqCst) {
            let want = !autostart::is_enabled();
            match autostart::set(want) {
                Ok(()) => log(format!(
                    "автозапуск {}",
                    if want {
                        "включён"
                    } else {
                        "выключен"
                    }
                )),
                Err(e) => log(format!("автозапуск: {e}")),
            }
            if let Some(item) = &self.autostart_item {
                item.set_checked(autostart::is_enabled());
            }
        }

        if self.save_pending {
            self.save_pending = false;
            self.do_save(ctx, frame);
        }

        // eframe показывает окно после первого отрисованного кадра
        // (set_visible(true) в post_rendering), поэтому прячем следующим проходом.
        if self.startup_hide_pending {
            self.startup_hide_pending = false;
            self.hide_window(ctx);
            ctx.request_repaint();
        }

        // крестик / Alt+F4 при отсутствии оверлея — просто прячемся в трей
        if self.overlay.is_none() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.settings_open = false;
            self.capturing = false;
            self.hide_window(ctx);
            return;
        }

        if self.capture_req.swap(false, Ordering::SeqCst) && self.overlay.is_none() {
            if self.settings_open {
                self.settings_open = false;
                self.capturing = false;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Title("rustshot".into()));
            self.begin_capture(ctx);
        }

        if self.sizing.is_some() {
            self.position_for_shot(ctx);
        }

        // оверлей только что показался — настойчиво забираем фокус, чтобы работали клик и Esc/Enter
        if self.overlay.is_some() && self.focus_tries > 0 {
            self.focus_tries -= 1;
            focus_our_window();
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // первый кадр отрисован — eframe сейчас покажет окно,
        // поэтому просим спрятать его следующим проходом
        if !self.first_frame_done {
            self.first_frame_done = true;
            self.startup_hide_pending = true;
            ctx.request_repaint();
        }

        if self.overlay.is_none() && self.settings_open {
            self.settings_ui(ui);
            return;
        }

                if self.overlay.is_some() {
            let action = {
                let ov = self.overlay.as_mut().unwrap();
                ov.ui(ui)
            };
            if let Some(text) = self.overlay.as_mut().and_then(|ov| ov.take_pending_copy_text()) {
                match copy_text(&text) {
                    Ok(()) => log(format!("pipette copied: {text}")),
                    Err(e) => {
                        log(format!("pipette copy error: {e}"));
                        if let Some(ov) = self.overlay.as_mut() {
                            ov.set_toast(&ctx, e);
                        }
                    }
                }
            }
            match action {
                overlay::Action::None => {}
                overlay::Action::Cancel => {
                    self.remember_toolbar_offset();
                    self.overlay = None;
                    self.hide_window(&ctx);
                }
                a => self.finish(&ctx, a),
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let _ = log::set_logger(&FILE_LOGGER);
    let level = match std::env::var("RUSTSHOT_LOG").as_deref() {
        Ok("trace") => log::LevelFilter::Trace,
        Ok("debug") => log::LevelFilter::Debug,
        Ok("info") => log::LevelFilter::Info,
        _ => log::LevelFilter::Warn,
    };
    log::set_max_level(level);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([400.0, 140.0])
            .with_position([250.0, 160.0])
            .with_visible(false)
            .with_decorations(false)
            .with_resizable(false)
            .with_drag_and_drop(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_app_id("rustshot"),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "rustshot",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
