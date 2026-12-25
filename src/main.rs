#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Deserialize;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use tiktok_master::core::pipeline::{is_video_file, EmitFn, JobManager};
use wry::{DragDropEvent, WebViewBuilder};

const HTML_TEMPLATE: &str = include_str!("../ui/index.html");
const CSS_INLINE: &str = include_str!("../ui/styles.css");
const JS_INLINE: &str = include_str!("../ui/app.js");

enum UserEvent {
    JsEvent(serde_json::Value),
}

#[derive(Deserialize)]
struct IpcMessage {
    cmd: String,
    #[serde(default)]
    payload: serde_json::Value,
}

fn build_html() -> String {
    HTML_TEMPLATE
        .replace("/*__INLINE_CSS__*/", CSS_INLINE)
        .replace("/*__INLINE_JS__*/", JS_INLINE)
}

#[cfg(windows)]
fn apply_light_caption(window: &tao::window::Window) {
    use tao::platform::windows::WindowExtWindows;
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};

    let hwnd = window.hwnd() as _;
    unsafe {
        // Light mode window frame (matches #FBFBFA canvas)
        let dark: i32 = 0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        // COLORREF BGR for #FBFBFA -> R=FB, G=FB, B=FA -> 0x00FAFBFB
        let color: u32 = 0x00FA_FBFB;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            &color as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

fn reveal_in_explorer(path: &str) {
    #[cfg(windows)]
    {
        let p = std::path::Path::new(path);
        if p.is_file() {
            let _ = Command::new("explorer")
                .args(["/select,", &p.to_string_lossy()])
                .spawn();
        } else if p.is_dir() {
            let _ = Command::new("explorer").arg(p).spawn();
        }
    }
}

fn main() -> wry::Result<()> {
    let initial_files: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| is_video_file(std::path::Path::new(a)))
        .collect();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window_icon = tao::window::Icon::from_rgba(
        include_bytes!("../assets/icon_32.rgba").to_vec(),
        32,
        32,
    )
    .ok();

    let window = WindowBuilder::new()
        .with_title("TikTokMaster")
        .with_window_icon(window_icon)
        .with_inner_size(LogicalSize::new(980.0, 740.0))
        .with_min_inner_size(LogicalSize::new(720.0, 560.0))
        .build(&event_loop)
        .expect("Не удалось создать окно");

    #[cfg(windows)]
    apply_light_caption(&window);

    let emit_proxy = proxy.clone();
    let emit: EmitFn = Arc::new(move |val| {
        let _ = emit_proxy.send_event(UserEvent::JsEvent(val));
    });
    let manager = JobManager::new(emit.clone());

    if !initial_files.is_empty() {
        manager.add_paths_async(initial_files);
    }

    let ipc_mgr = manager.clone();
    let ipc_emit = emit.clone();
    let dnd_mgr = manager.clone();
    let dnd_proxy = proxy.clone();

    let html = build_html();

    let webview = WebViewBuilder::new()
        .with_html(html)
        .with_ipc_handler(move |req| {
            let Ok(msg) = serde_json::from_str::<IpcMessage>(req.body()) else {
                return;
            };
            match msg.cmd.as_str() {
                "ready" => {
                    let mgr = ipc_mgr.clone();
                    let em = ipc_emit.clone();
                    thread::spawn(move || {
                        let init = mgr.init_payload();
                        let mut val = serde_json::to_value(init).unwrap_or_default();
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("type".into(), serde_json::json!("init"));
                        }
                        em(val);
                    });
                }
                "update_settings" => {
                    ipc_mgr.update_settings(msg.payload);
                }
                "pick_files" => {
                    let mgr = ipc_mgr.clone();
                    thread::spawn(move || {
                        if let Some(files) = rfd::FileDialog::new()
                            .set_title("Выберите видео для мастеринга")
                            .add_filter("Видео", &["mp4", "mov", "m4v", "mkv", "webm", "avi", "wmv", "ts"])
                            .pick_files()
                        {
                            let paths = files
                                .into_iter()
                                .map(|p| p.to_string_lossy().into_owned())
                                .collect();
                            mgr.add_paths_async(paths);
                        }
                    });
                }
                "pick_folder" => {
                    let mgr = ipc_mgr.clone();
                    thread::spawn(move || {
                        if let Some(folder) = rfd::FileDialog::new()
                            .set_title("Папка для сохранения")
                            .pick_folder()
                        {
                            let s = folder.to_string_lossy().into_owned();
                            mgr.update_settings(serde_json::json!({ "output_dir": s }));
                        }
                    });
                }
                "start" => ipc_mgr.start_queue(),
                "clear" => ipc_mgr.clear_finished(),
                "cancel" => {
                    if let Some(id) = msg.payload.get("id").and_then(|v| v.as_str()) {
                        ipc_mgr.cancel_job(id);
                    }
                }
                "remove" => {
                    if let Some(id) = msg.payload.get("id").and_then(|v| v.as_str()) {
                        ipc_mgr.remove_job(id);
                    }
                }
                "reveal" => {
                    if let Some(path) = msg.payload.get("path").and_then(|v| v.as_str()) {
                        reveal_in_explorer(path);
                    }
                }
                _ => {}
            }
        })
        .with_drag_drop_handler(move |event| {
            match event {
                DragDropEvent::Enter { .. } => {
                    let _ = dnd_proxy.send_event(UserEvent::JsEvent(serde_json::json!({
                        "type": "drag",
                        "active": true
                    })));
                }
                DragDropEvent::Leave => {
                    let _ = dnd_proxy.send_event(UserEvent::JsEvent(serde_json::json!({
                        "type": "drag",
                        "active": false
                    })));
                }
                DragDropEvent::Drop { paths, .. } => {
                    let _ = dnd_proxy.send_event(UserEvent::JsEvent(serde_json::json!({
                        "type": "drag",
                        "active": false
                    })));
                    let str_paths: Vec<String> = paths
                        .into_iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                    dnd_mgr.add_paths_async(str_paths);
                }
                _ => {}
            }
            true
        })
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::UserEvent(UserEvent::JsEvent(val)) => {
                if let Ok(json) = serde_json::to_string(&val) {
                    let script = format!("window.__tmEvent && window.__tmEvent({json});");
                    let _ = webview.evaluate_script(&script);
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
