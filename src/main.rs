#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod calendar;
mod hac;
mod models;
mod theme;

use app::{GradeMenuApp, SystemEvent};
use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager};
use muda::{Menu, MenuEvent, MenuItem};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use single_instance::SingleInstance;
use std::sync::mpsc;
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

const ICON_PNG: &[u8] = include_bytes!("../icon.png");

fn load_icons() -> (tray_icon::Icon, egui::IconData) {
    let img = image::load_from_memory(ICON_PNG)
        .expect("invalid icon.png")
        .into_rgba8();
    let (width, height) = img.dimensions();
    let rgba = img.into_raw();

    let tray_icon =
        tray_icon::Icon::from_rgba(rgba.clone(), width, height).expect("failed to build tray icon");
    let window_icon = egui::IconData {
        rgba,
        width,
        height,
    };
    (tray_icon, window_icon)
}

fn configure_autostart() {
    if cfg!(debug_assertions) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_str) = exe.to_str() {
            if let Ok(auto) = auto_launch::AutoLaunchBuilder::new()
                .set_app_name("Grade Menu")
                .set_app_path(exe_str)
                .build()
            {
                let _ = auto.enable();
            }
        }
    }
}

#[cfg(windows)]
fn extract_hwnd(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
fn extract_hwnd(_cc: &eframe::CreationContext<'_>) -> Option<isize> {
    None
}

#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

#[cfg(windows)]
static ALLOW_SHOW: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);

#[cfg(windows)]
unsafe extern "system" fn window_proc_hook(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, SWP_SHOWWINDOW, WINDOWPOS, WM_WINDOWPOSCHANGING, WNDPROC,
    };

    if msg == WM_WINDOWPOSCHANGING && !ALLOW_SHOW.load(Ordering::SeqCst) {
        let wp = lparam as *mut WINDOWPOS;
        if !wp.is_null() {
            unsafe {
                (*wp).flags &= !SWP_SHOWWINDOW;
            }
        }
    }

    let orig = ORIG_WNDPROC.load(Ordering::SeqCst);
    if orig != 0 {
        let proc_fn: WNDPROC = unsafe { std::mem::transmute(orig) };
        unsafe { CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam) }
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

#[cfg(windows)]
fn install_window_hook(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_WNDPROC};

    unsafe {
        let prev = SetWindowLongPtrW(
            hwnd as HWND,
            GWLP_WNDPROC,
            window_proc_hook as *const () as usize as isize,
        );
        ORIG_WNDPROC.store(prev, Ordering::SeqCst);
    }
}

#[cfg(not(windows))]
fn install_window_hook(_hwnd: isize) {}

#[cfg(windows)]
fn toggle_window(hwnd: isize, ctx: &egui::Context) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsWindowVisible, SetForegroundWindow, SetWindowPos, ShowWindowAsync, HWND_TOPMOST,
        SWP_ASYNCWINDOWPOS, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW,
    };

    let h = hwnd as HWND;
    unsafe {
        if IsWindowVisible(h) != 0 {
            ALLOW_SHOW.store(false, Ordering::SeqCst);
            ShowWindowAsync(h, SW_HIDE);
        } else {
            ALLOW_SHOW.store(true, Ordering::SeqCst);
            ShowWindowAsync(h, SW_SHOW);
            SetWindowPos(
                h,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
            );
            SetForegroundWindow(h);
            ctx.request_repaint();
        }
    }
}

#[cfg(not(windows))]
fn toggle_window(_hwnd: isize, ctx: &egui::Context) {
    ctx.request_repaint();
}

#[cfg(windows)]
fn close_window(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

    unsafe {
        PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
    }
}

#[cfg(not(windows))]
fn close_window(_hwnd: isize) {}

#[cfg(windows)]
pub(crate) fn hide_window_now(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_HIDE};

    ALLOW_SHOW.store(false, Ordering::SeqCst);
    unsafe {
        ShowWindowAsync(hwnd as HWND, SW_HIDE);
    }
}

#[cfg(not(windows))]
pub(crate) fn hide_window_now(_hwnd: isize) {}

fn main() -> eframe::Result<()> {
    let instance = SingleInstance::new("com.kohifish.gpaprogram")
        .expect("failed to create single-instance lock");
    if !instance.is_single() {
        return Ok(());
    }

    configure_autostart();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to start tokio runtime");

    let (tray_icon_img, window_icon) = load_icons();

    let tray_menu = Menu::new();
    let show_item = MenuItem::new("Show / Hide", true, None);
    let quit_item = MenuItem::new("Quit", true, None);
    let show_id = show_item.id().clone();
    let quit_id = quit_item.id().clone();
    let _ = tray_menu.append(&show_item);
    let _ = tray_menu.append(&quit_item);

    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("Grade Menu (Ctrl+Alt+1)")
        .with_icon(tray_icon_img)
        .build()
        .expect("failed to build system tray icon");

    let hotkey_manager = GlobalHotKeyManager::new().expect("failed to create hotkey manager");
    let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Digit1);
    if let Err(err) = hotkey_manager.register(hotkey) {
        eprintln!("Registration failed for global shortcut: {err}");
    }
    let hotkey_id = hotkey.id();

    let (sys_tx, sys_rx) = mpsc::channel::<SystemEvent>();

    let saved_size = app::load_saved_window_size();
    let initial_size = saved_size.unwrap_or(app::DEFAULT_WINDOW_SIZE);

    let options = eframe::NativeOptions {
        persist_window: false,
        viewport: egui::ViewportBuilder::default()
            .with_title("Grade Menu")
            .with_inner_size(initial_size)
            .with_min_inner_size(app::MIN_WINDOW_SIZE)
            .with_resizable(true)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_visible(false)
            .with_icon(window_icon),
        ..Default::default()
    };

    let rt_handle = rt.handle().clone();

    eframe::run_native(
        "Grade Menu",
        options,
        Box::new(move |cc| {
            let hwnd = extract_hwnd(cc);
            if let Some(h) = hwnd {
                install_window_hook(h);
                hide_window_now(h);
            }

            let ctx_hk = cc.egui_ctx.clone();
            let tx_hk = sys_tx.clone();
            std::thread::spawn(move || {
                let rx = GlobalHotKeyEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if ev.id == hotkey_id && ev.state == global_hotkey::HotKeyState::Pressed {
                        if let Some(h) = hwnd {
                            toggle_window(h, &ctx_hk);
                        } else {
                            let _ = tx_hk.send(SystemEvent::ToggleVisible);
                            ctx_hk.request_repaint();
                        }
                    }
                }
            });

            let ctx_menu = cc.egui_ctx.clone();
            let tx_menu = sys_tx.clone();
            std::thread::spawn(move || {
                let rx = MenuEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if ev.id == show_id {
                        if let Some(h) = hwnd {
                            toggle_window(h, &ctx_menu);
                        } else {
                            let _ = tx_menu.send(SystemEvent::ToggleVisible);
                            ctx_menu.request_repaint();
                        }
                    } else if ev.id == quit_id {
                        if let Some(h) = hwnd {
                            close_window(h);
                        } else {
                            let _ = tx_menu.send(SystemEvent::Quit);
                            ctx_menu.request_repaint();
                        }
                    }
                }
            });

            let ctx_tray = cc.egui_ctx.clone();
            let tx_tray = sys_tx.clone();
            std::thread::spawn(move || {
                let rx = TrayIconEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        if let Some(h) = hwnd {
                            toggle_window(h, &ctx_tray);
                        } else {
                            let _ = tx_tray.send(SystemEvent::ToggleVisible);
                            ctx_tray.request_repaint();
                        }
                    }
                }
            });

            Ok(Box::new(GradeMenuApp::new(
                cc,
                rt_handle,
                sys_rx,
                hwnd,
                initial_size,
                saved_size.is_some(),
            )))
        }),
    )
}
