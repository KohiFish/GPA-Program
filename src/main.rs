#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod hac;
mod models;

use app::{GradeMenuApp, SystemEvent};
use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager};
use muda::{Menu, MenuEvent, MenuItem};
use single_instance::SingleInstance;
use std::sync::mpsc;
use tray_icon::TrayIconBuilder;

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

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Grade Menu")
            .with_inner_size([400.0, 550.0])
            .with_decorations(false)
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
            let ctx_hk = cc.egui_ctx.clone();
            let tx_hk = sys_tx.clone();
            std::thread::spawn(move || {
                let rx = GlobalHotKeyEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if ev.id == hotkey_id && ev.state == global_hotkey::HotKeyState::Pressed {
                        let _ = tx_hk.send(SystemEvent::ToggleVisible);
                        ctx_hk.request_repaint();
                    }
                }
            });

            let ctx_menu = cc.egui_ctx.clone();
            let tx_menu = sys_tx.clone();
            std::thread::spawn(move || {
                let rx = MenuEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if ev.id == show_id {
                        let _ = tx_menu.send(SystemEvent::ToggleVisible);
                        ctx_menu.request_repaint();
                    } else if ev.id == quit_id {
                        let _ = tx_menu.send(SystemEvent::Quit);
                        ctx_menu.request_repaint();
                    }
                }
            });

            Ok(Box::new(GradeMenuApp::new(cc, rt_handle, sys_rx)))
        }),
    )
}
