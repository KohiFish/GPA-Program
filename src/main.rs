#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod calendar;
mod hac;
mod models;
mod theme;

use app::GradeMenuApp;
use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager};
use muda::{Menu, MenuEvent, MenuId, MenuItem};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use single_instance::SingleInstance;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

const ICON_PNG: &[u8] = include_bytes!("../icon.png");

fn build_tray_rgba(img: &image::DynamicImage, target_px: Option<u32>) -> (Vec<u8>, u32, u32) {
    let rgba_img = match target_px {
        Some(sz) => img
            .resize_exact(sz, sz, image::imageops::FilterType::Lanczos3)
            .into_rgba8(),
        None => img.to_rgba8(),
    };
    let (width, height) = rgba_img.dimensions();
    (rgba_img.into_raw(), width, height)
}

fn load_icons() -> (tray_icon::Icon, egui::IconData) {
    let img = image::load_from_memory(ICON_PNG).expect("invalid icon.png");

    #[cfg(target_os = "macos")]
    let tray_target_px = Some(36);
    #[cfg(not(target_os = "macos"))]
    let tray_target_px = Some(32);

    let (tray_rgba, tray_w, tray_h) = build_tray_rgba(&img, tray_target_px);
    let tray_icon =
        tray_icon::Icon::from_rgba(tray_rgba, tray_w, tray_h).expect("failed to build tray icon");

    let win_img = img
        .resize_exact(64, 64, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let (width, height) = win_img.dimensions();
    let window_icon = egui::IconData {
        rgba: win_img.into_raw(),
        width,
        height,
    };
    (tray_icon, window_icon)
}

fn resolve_autostart_path(exe: &Path, prefer_macos_bundle: bool) -> PathBuf {
    if prefer_macos_bundle {
        for ancestor in exe.ancestors() {
            if ancestor.extension().and_then(|e| e.to_str()) == Some("app") {
                return ancestor.to_path_buf();
            }
        }
    }
    exe.to_path_buf()
}

fn configure_autostart() {
    if cfg!(debug_assertions) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let target = resolve_autostart_path(&exe, cfg!(target_os = "macos"));
        if let Some(exe_str) = target.to_str() {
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

fn compute_menubar_window_pos(
    icon_pos: (f64, f64),
    icon_size: (u32, u32),
    scale_factor: f32,
    window_size: [f32; 2],
    monitor_size: Option<[f32; 2]>,
) -> Option<egui::Pos2> {
    if icon_size.0 == 0 && icon_size.1 == 0 {
        return None;
    }
    let scale = (scale_factor.max(1.0)) as f64;
    let center_x = (icon_pos.0 + icon_size.0 as f64 * 0.5) / scale;
    let bottom_y = (icon_pos.1 + icon_size.1 as f64) / scale;

    let mut x = (center_x as f32 - window_size[0] * 0.5).max(8.0);
    if let Some([mon_w, _]) = monitor_size {
        if mon_w > window_size[0] + 16.0 {
            x = x.min(mon_w - window_size[0] - 8.0);
        }
    }
    let y = (bottom_y as f32 + 6.0).max(28.0);
    Some(egui::pos2(x, y))
}

fn build_tray_menu() -> (Menu, MenuId, MenuId) {
    let tray_menu = Menu::new();
    let show_item = MenuItem::new("Show / Hide", true, None);
    let quit_item = MenuItem::new("Quit", true, None);
    let show_id = show_item.id().clone();
    let quit_id = quit_item.id().clone();
    let _ = tray_menu.append(&show_item);
    let _ = tray_menu.append(&quit_item);
    (tray_menu, show_id, quit_id)
}

fn toggle_viewport_window(
    ctx: &egui::Context,
    visible: &AtomicBool,
    window_size: &Mutex<[f32; 2]>,
    anchor: Option<tray_icon::Rect>,
) {
    let was_visible = visible.fetch_xor(true, Ordering::SeqCst);
    let now_visible = !was_visible;

    if now_visible {
        if let Some(rect) = anchor {
            let size = window_size
                .lock()
                .map(|g| *g)
                .unwrap_or(app::DEFAULT_WINDOW_SIZE);
            let monitor = ctx.input(|i| i.viewport().monitor_size.map(|v| [v.x, v.y]));
            if let Some(pos) = compute_menubar_window_pos(
                (rect.position.x, rect.position.y),
                (rect.size.width, rect.size.height),
                ctx.pixels_per_point(),
                size,
                monitor,
            ) {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    } else {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }
    ctx.request_repaint();
}

fn close_viewport_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    ctx.request_repaint();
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
use std::sync::atomic::AtomicIsize;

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
            trim_working_set();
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
pub(crate) fn trim_working_set() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};

    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(not(windows))]
pub(crate) fn trim_working_set() {}

#[cfg(windows)]
pub(crate) fn hide_window_now(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_HIDE};

    ALLOW_SHOW.store(false, Ordering::SeqCst);
    unsafe {
        ShowWindowAsync(hwnd as HWND, SW_HIDE);
    }
    trim_working_set();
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

    let (rt_tx, rt_rx) = std::sync::mpsc::channel();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("net".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to start tokio runtime");
            let _ = rt_tx.send(rt.handle().clone());
            rt.block_on(async {
                let _ = shutdown_rx.await;
            });
        })
        .expect("failed to spawn tokio runtime thread");
    let rt_handle = rt_rx.recv().expect("failed to initialize tokio runtime");

    let (tray_icon_img, window_icon) = load_icons();

    #[cfg(windows)]
    let (startup_tray, menu_ids, start_visible) = {
        let (tray_menu, show_id, quit_id) = build_tray_menu();
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(tray_menu))
            .with_tooltip("Grade Menu (Ctrl+Alt+1)")
            .with_icon(tray_icon_img)
            .build()
            .expect("failed to build system tray icon");
        (Some(tray), Some((show_id, quit_id)), false)
    };

    #[cfg(target_os = "linux")]
    let (startup_tray, menu_ids, start_visible) = {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Option<(MenuId, MenuId)>>();
        std::thread::spawn(move || {
            if gtk::init().is_err() {
                eprintln!("Failed to initialize GTK for Linux system tray");
                let _ = ready_tx.send(None);
                return;
            }
            let (tray_menu, show_id, quit_id) = build_tray_menu();
            match TrayIconBuilder::new()
                .with_menu(Box::new(tray_menu))
                .with_tooltip("Grade Menu (Ctrl+Alt+1)")
                .with_icon(tray_icon_img)
                .build()
            {
                Ok(_tray) => {
                    let _ = ready_tx.send(Some((show_id, quit_id)));
                    gtk::main();
                }
                Err(err) => {
                    eprintln!("Failed to build Linux system tray icon: {err}");
                    let _ = ready_tx.send(None);
                }
            }
        });
        let ids = ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .ok()
            .flatten();
        let start_visible = ids.is_none();
        (None::<tray_icon::TrayIcon>, ids, start_visible)
    };

    #[cfg(target_os = "macos")]
    let mut macos_tray_icon = Some(tray_icon_img);
    #[cfg(target_os = "macos")]
    let start_visible = true;

    let (_hotkey_manager, hotkey_id) = match GlobalHotKeyManager::new() {
        Ok(manager) => {
            #[cfg(target_os = "macos")]
            let modifiers = Modifiers::SUPER | Modifiers::ALT;
            #[cfg(not(target_os = "macos"))]
            let modifiers = Modifiers::CONTROL | Modifiers::ALT;
            let hotkey = HotKey::new(Some(modifiers), Code::Digit1);
            if let Err(err) = manager.register(hotkey) {
                eprintln!("Registration failed for global shortcut: {err}");
                (Some(manager), None)
            } else {
                let id = hotkey.id();
                (Some(manager), Some(id))
            }
        }
        Err(err) => {
            eprintln!("Failed to create global hotkey manager: {err}");
            (None, None)
        }
    };

    let saved_size = app::load_saved_window_size();
    let initial_size = saved_size.unwrap_or(app::DEFAULT_WINDOW_SIZE);
    let window_visible = Arc::new(AtomicBool::new(start_visible));
    let shared_window_size = Arc::new(Mutex::new(initial_size));

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        persist_window: false,
        depth_buffer: 0,
        stencil_buffer: 0,
        multisampling: 0,
        viewport: egui::ViewportBuilder::default()
            .with_title("Grade Menu")
            .with_inner_size(initial_size)
            .with_min_inner_size(app::MIN_WINDOW_SIZE)
            .with_resizable(true)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_visible(start_visible)
            .with_icon(window_icon),
        ..Default::default()
    };

    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        options.event_loop_builder = Some(Box::new(|builder| {
            builder.with_activation_policy(ActivationPolicy::Accessory);
        }));
    }

    let res = eframe::run_native(
        "Grade Menu",
        options,
        Box::new(move |cc| {
            let hwnd = extract_hwnd(cc);
            if let Some(h) = hwnd {
                install_window_hook(h);
                hide_window_now(h);
            }

            #[cfg(target_os = "macos")]
            let (tray, menu_ids) = {
                let (tray_menu, show_id, quit_id) = build_tray_menu();
                let icon = macos_tray_icon
                    .take()
                    .expect("macOS tray icon already consumed");
                match TrayIconBuilder::new()
                    .with_menu(Box::new(tray_menu))
                    .with_menu_on_left_click(false)
                    .with_tooltip("Grade Menu (⌘⌥1)")
                    .with_icon(icon)
                    .build()
                {
                    Ok(t) => (Some(t), Some((show_id, quit_id))),
                    Err(err) => {
                        eprintln!("Failed to build macOS menu bar icon: {err}");
                        window_visible.store(true, Ordering::SeqCst);
                        cc.egui_ctx
                            .send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        (None, None)
                    }
                }
            };

            #[cfg(not(target_os = "macos"))]
            let tray = startup_tray;

            if let Some(hotkey_id) = hotkey_id {
                let ctx_hk = cc.egui_ctx.clone();
                let vis_hk = window_visible.clone();
                let size_hk = shared_window_size.clone();
                let _ = std::thread::Builder::new()
                    .name("hotkey".into())
                    .stack_size(128 * 1024)
                    .spawn(move || {
                        let rx = GlobalHotKeyEvent::receiver();
                        while let Ok(ev) = rx.recv() {
                            if ev.id == hotkey_id && ev.state == global_hotkey::HotKeyState::Pressed {
                                if let Some(h) = hwnd {
                                    toggle_window(h, &ctx_hk);
                                } else {
                                    toggle_viewport_window(&ctx_hk, &vis_hk, &size_hk, None);
                                }
                            }
                        }
                    });
            }

            if let Some((show_id, quit_id)) = menu_ids {
                let ctx_menu = cc.egui_ctx.clone();
                let vis_menu = window_visible.clone();
                let size_menu = shared_window_size.clone();
                let _ = std::thread::Builder::new()
                    .name("menu-events".into())
                    .stack_size(128 * 1024)
                    .spawn(move || {
                        let rx = MenuEvent::receiver();
                        while let Ok(ev) = rx.recv() {
                            if ev.id == show_id {
                                if let Some(h) = hwnd {
                                    toggle_window(h, &ctx_menu);
                                } else {
                                    toggle_viewport_window(&ctx_menu, &vis_menu, &size_menu, None);
                                }
                            } else if ev.id == quit_id {
                                if let Some(h) = hwnd {
                                    close_window(h);
                                } else {
                                    close_viewport_window(&ctx_menu);
                                }
                            }
                        }
                    });

                let ctx_tray = cc.egui_ctx.clone();
                let vis_tray = window_visible.clone();
                let size_tray = shared_window_size.clone();
                let _ = std::thread::Builder::new()
                    .name("tray-events".into())
                    .stack_size(128 * 1024)
                    .spawn(move || {
                        let rx = TrayIconEvent::receiver();
                        while let Ok(ev) = rx.recv() {
                            if let TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                rect,
                                ..
                            } = ev
                            {
                                if let Some(h) = hwnd {
                                    toggle_window(h, &ctx_tray);
                                } else {
                                    #[cfg(target_os = "macos")]
                                    let anchor = Some(rect);
                                    #[cfg(not(target_os = "macos"))]
                                    let anchor = {
                                        let _ = rect;
                                        None
                                    };
                                    toggle_viewport_window(&ctx_tray, &vis_tray, &size_tray, anchor);
                                }
                            }
                        }
                    });
            }

            Ok(Box::new(GradeMenuApp::new(
                cc,
                rt_handle,
                window_visible,
                shared_window_size,
                hwnd,
                initial_size,
                saved_size.is_some(),
                tray,
            )))
        }),
    );
    drop(shutdown_tx);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_tray_rgba_resizes_for_macos_menubar() {
        let img = image::load_from_memory(ICON_PNG).expect("invalid icon.png");
        let (rgba, w, h) = build_tray_rgba(&img, Some(36));
        assert_eq!((w, h), (36, 36));
        assert_eq!(rgba.len(), 36 * 36 * 4);
    }

    #[test]
    fn resolve_autostart_path_prefers_app_bundle_on_macos() {
        let p = Path::new("/Applications/Grade Menu.app/Contents/MacOS/grade-menu");
        assert_eq!(
            resolve_autostart_path(p, true),
            PathBuf::from("/Applications/Grade Menu.app")
        );
        assert_eq!(resolve_autostart_path(p, false), p.to_path_buf());
    }

    #[test]
    fn compute_menubar_window_pos_anchors_below_icon_and_clamps() {
        let pos = compute_menubar_window_pos(
            (2800.0, 0.0),
            (44, 44),
            2.0,
            [400.0, 550.0],
            Some([1512.0, 982.0]),
        )
        .expect("expected position");
        // Right edge clamped inside 1512 - 400 - 8 = 1104
        assert_eq!(pos.x, 1104.0);
        assert_eq!(pos.y, 28.0);
        assert!(compute_menubar_window_pos((0.0, 0.0), (0, 0), 2.0, [400.0, 550.0], None).is_none());
    }
}
