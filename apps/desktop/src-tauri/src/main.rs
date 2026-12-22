#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use talkin_core::{
    BoxVideoFrame, Control, Language, Microphone, Monitor, Session, Settings, Snapshot, Status,
    VideoPreferences,
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager as _, State, WebviewWindow,
};
use tauri_plugin_autostart::ManagerExt;
static EXITING: AtomicBool = AtomicBool::new(false);
use tokio::sync::Mutex as AsyncMutex;

type Reply<T = ()> = Result<T, String>;
type Manager<'a> = State<'a, AsyncMutex<Session>>;
fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
fn monitors() -> Vec<Monitor> {
    talkin_platform::displays()
        .into_iter()
        .enumerate()
        .map(|(i, id)| Monitor {
            id: id.to_string(),
            name: format!("{}", i + 1),
        })
        .collect()
}

#[tauri::command]
async fn snapshot(manager: Manager<'_>) -> Reply<Snapshot> {
    Ok(manager.lock().await.snapshot())
}

#[tauri::command]
async fn save_report(manager: Manager<'_>, app: tauri::AppHandle) -> Reply<String> {
    let trial = manager.lock().await.trial();
    let folder = app.path().download_dir().map_err(message)?;
    tokio::task::spawn_blocking(move || {
        use std::time::SystemTime;
        let data = trial.json().map_err(message)?;
        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(message)?
            .as_millis();
        let name = format!("talkin-{}-{timestamp}.json", std::env::consts::OS);
        write_new_report(&folder.join(&name), &data).map_err(message)?;
        Ok(name)
    })
    .await
    .map_err(message)?
}

fn write_new_report(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::{fs, io::Write};
    let mut file = fs::File::create_new(path)?;
    if let Err(error) = file.write_all(data).and_then(|_| file.sync_data()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

#[test]
fn report_cannot_replace_an_existing_file() -> std::io::Result<()> {
    let path = std::env::temp_dir().join(format!("talkin-test-{}.json", std::process::id()));
    write_new_report(&path, b"{}")?;
    let result = write_new_report(&path, b"[]");
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(&path)?, b"{}");
    std::fs::remove_file(path)
}

// At most one draw is queued. Retain the newest decoded frame until the
// webview has measured the video area, including on a static desktop.
#[derive(Default)]
struct Surface {
    generation: u64,
    visible: bool,
    queued: bool,
    previous_fullscreen: Option<bool>,
    latest: Option<BoxVideoFrame>,
}
type Video = Arc<Mutex<Surface>>;

fn draw(video: &Video) {
    let frame = {
        let mut state = video.lock().unwrap();
        state.queued = false;
        if !state.visible {
            return;
        }
        state.latest.take()
    };
    if let Some(frame) = frame {
        // SAFETY: draw runs on the Tauri window thread.
        unsafe { talkin_platform::render(frame) }
    }
}

fn renderer(window: WebviewWindow, video: Video) -> impl Fn(BoxVideoFrame) + Send + Sync + 'static {
    let generation = {
        let mut s = video.lock().unwrap();
        s.generation += 1;
        s.latest = None;
        s.generation
    };
    move |frame| {
        let mut state = video.lock().unwrap();
        if state.generation != generation {
            return;
        }
        state.latest = Some(frame);
        if state.queued || !state.visible {
            return;
        }
        state.queued = true;
        drop(state);
        let target = video.clone();
        let _ = window.run_on_main_thread(move || draw(&target));
    }
}

#[tauri::command]
async fn approve(manager: Manager<'_>, token: String) -> Reply {
    manager
        .lock()
        .await
        .approve(&token)
        .await
        .map_err(|_| "network".into())
}
#[tauri::command]
async fn forget(manager: Manager<'_>, token: String) -> Reply {
    let mut session = manager.lock().await;
    if !session.matches(&token) {
        return Err("network".into());
    }
    session.forget().await.map_err(|_| "storage".into())
}
#[tauri::command]
async fn retry(manager: Manager<'_>) -> Reply {
    manager
        .lock()
        .await
        .control(Control::Retry)
        .map_err(message)
}
#[tauri::command]
async fn preferences(app: AppHandle, manager: Manager<'_>, settings: Settings) -> Reply {
    let mut session = manager.lock().await;
    let previous = session.snapshot().settings.autostart;
    let set = |on: bool| {
        if on {
            app.autolaunch().enable()
        } else {
            app.autolaunch().disable()
        }
    };
    let changed = previous != settings.autostart;
    if changed {
        set(settings.autostart).map_err(|_| "autostart")?;
    }
    if session.settings(settings).is_err() {
        if changed {
            let _ = set(previous);
        }
        return Err("storage".into());
    }
    Ok(())
}

#[tauri::command]
async fn fullscreen(window: WebviewWindow, manager: Manager<'_>, enabled: bool) -> Reply {
    if enabled && !manager.lock().await.snapshot().receiving {
        return Err("unavailable".into());
    }
    presentation(&window, window.state::<Video>().inner(), enabled)
}

fn presentation(window: &WebviewWindow, video: &Video, enabled: bool) -> Reply {
    if enabled {
        let was_full = window.is_fullscreen().map_err(message)?;
        window.set_fullscreen(true).map_err(message)?;
        video
            .lock()
            .unwrap()
            .previous_fullscreen
            .get_or_insert(was_full);
    } else {
        let previous = video.lock().unwrap().previous_fullscreen.take();
        if let Some(full) = previous {
            window.set_fullscreen(full).map_err(message)?;
        }
    }
    Ok(())
}

#[tauri::command]
fn is_fullscreen(window: WebviewWindow) -> Reply<bool> {
    window.is_fullscreen().map_err(message)
}

#[tauri::command]
async fn mute(manager: Manager<'_>, muted: bool) -> Reply {
    manager
        .lock()
        .await
        .control(Control::Mute(muted))
        .map_err(message)
}

#[tauri::command]
async fn decide_video(manager: Manager<'_>, token: String, allow: bool) -> Reply {
    manager
        .lock()
        .await
        .control(Control::Decide(token, allow))
        .map_err(message)
}

#[tauri::command]
async fn set_video_preferences(
    manager: Manager<'_>,
    stream: String,
    preferences: VideoPreferences,
) -> Reply {
    manager
        .lock()
        .await
        .control(Control::Video(
            stream.parse().map_err(message)?,
            preferences,
        ))
        .map_err(message)
}
#[tauri::command]
async fn share(manager: Manager<'_>, id: Option<String>, token: String) -> Reply {
    let display = id.map(|id| id.parse()).transpose().map_err(message)?;
    let mut session = manager.lock().await;
    if display.is_some() && !session.matches(&token) {
        return Err("network".into());
    }
    session.control(Control::Share(display)).map_err(message)
}

#[tauri::command]
async fn leave(manager: Manager<'_>, app: AppHandle) -> Reply {
    EXITING.store(true, Ordering::Release);
    manager.lock().await.leave().await;
    app.exit(0);
    Ok(())
}

fn has_video(snapshot: &Snapshot) -> bool {
    snapshot.receiving || snapshot.sharing
}

#[tauri::command]
async fn viewport(
    manager: Manager<'_>,
    window: WebviewWindow,
    video: State<'_, Video>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Reply {
    if width > 0. && height > 0. && !has_video(&manager.lock().await.snapshot()) {
        return Ok(());
    }
    position(window, video.inner().clone(), [x, y, width, height])
}
fn position(window: WebviewWindow, video: Video, rect: [f64; 4]) -> Reply {
    let [_, _, width, height] = rect;
    if !rect.iter().all(|v| v.is_finite() && v.abs() <= 32768.) {
        return Err("Invalid video area".into());
    }
    let host = window.clone();
    window
        .run_on_main_thread(move || {
            #[cfg(target_os = "macos")]
            let Ok(ptr) = host.ns_window() else {
                return;
            };
            #[cfg(windows)]
            let Ok(ptr) = host.hwnd().map(|hwnd| hwnd.0) else {
                return;
            };
            // SAFETY: native handle borrowed from a live window on its UI thread.
            unsafe { talkin_platform::viewport(ptr, rect) };
            let mut state = video.lock().unwrap();
            state.visible = width > 0. && height > 0.;
            if !state.visible {
                state.latest = None;
            }
            drop(state);
            draw(&video);
        })
        .map_err(message)
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn labels(lang: Language) -> [&'static str; 5] {
    match lang {
        Language::Pl => [
            "Pokaż talkin",
            "Wycisz",
            "Włącz mikrofon",
            "Zatrzymaj udostępnianie",
            "Wyjdź",
        ],
        Language::Ja => [
            "talkin を表示",
            "ミュート",
            "ミュート解除",
            "画面共有を停止",
            "終了",
        ],
        Language::System => labels(match talkin_platform::language() {
            1 => Language::Pl,
            2 => Language::Ja,
            _ => Language::En,
        }),
        Language::En => ["Show talkin", "Mute", "Unmute", "Stop sharing", "Quit"],
    }
}

fn icon(app: &AppHandle, state: &Snapshot) -> tauri::image::Image<'static> {
    let base = app.default_window_icon().unwrap();
    let (w, h) = (base.width(), base.height());
    let mut rgba = base.rgba().to_vec();
    let color = if state.muted || state.microphone == Microphone::Unavailable {
        [255, 92, 102, 255]
    } else if state.microphone == Microphone::Live {
        [69, 255, 177, 255]
    } else {
        [172, 181, 198, 255]
    };
    for y in 0..h {
        for x in 0..w {
            let offset = ((y * w + x) * 4) as usize;
            let dot =
                |cx: u32| x.abs_diff(cx).pow(2) + y.abs_diff(h * 4 / 5).pow(2) < (w / 6).pow(2);
            if dot(w * 4 / 5) {
                rgba[offset..offset + 4].copy_from_slice(&color);
            }
            if state.sharing && dot(w / 5) {
                rgba[offset..offset + 4].copy_from_slice(&[255, 195, 65, 255]);
            }
        }
    }
    tauri::image::Image::new_owned(rgba, w, h)
}

fn desktop(app: &tauri::App) -> tauri::Result<()> {
    let window = app.get_webview_window("main").unwrap();
    #[cfg(target_os = "macos")]
    let ptr = window.ns_window()?;
    #[cfg(windows)]
    let ptr = window.hwnd()?.0;
    // SAFETY: setup runs once on the main thread with the live window.
    if !unsafe { talkin_platform::watch(ptr) } {
        return Err(std::io::Error::other("Cannot monitor session locks").into());
    }
    let session = Session::load(app.path().app_local_data_dir()?.join("room.json"));
    let initial = session.snapshot();
    app.manage(AsyncMutex::new(session));
    let mut items = Vec::new();
    for (id, text) in ["show", "mute", "unmute", "stop", "quit"]
        .into_iter()
        .zip(labels(initial.settings.language))
    {
        items.push(MenuItem::with_id(app, id, text, true, None::<&str>)?);
    }
    let menu = Menu::new(app)?;
    for item in &items {
        menu.append(item)?;
    }
    let tray = TrayIconBuilder::new()
        .icon(icon(app.handle(), &initial))
        .tooltip("talkin")
        .menu(&menu)
        .on_menu_event(|app, event| {
            let action = match event.id().as_ref() {
                "show" => return show(app),
                "mute" => Control::Mute(true),
                "unmute" => Control::Mute(false),
                "stop" => Control::Share(None),
                "quit" => {
                    app.exit(0);
                    return;
                }
                _ => return,
            };
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = app
                    .state::<AsyncMutex<Session>>()
                    .lock()
                    .await
                    .control(action);
            });
        })
        .build(app)?;
    let app = app.handle().clone();
    let background = std::env::args().any(|a| a == "--background");
    if !background {
        show(&app)
    }
    let video = app.state::<Video>().inner().clone();
    tauri::async_runtime::spawn(async move {
        let mut previous = initial;
        let mut last_icon = None;
        loop {
            let snapshot = {
                let manager = app.state::<AsyncMutex<Session>>();
                let mut session = manager.lock().await;
                if EXITING.load(Ordering::Acquire) {
                    break;
                }
                session
                    .refresh(talkin_platform::suspended(), || {
                        renderer(window.clone(), video.clone())
                    })
                    .await;
                session.snapshot()
            };
            if snapshot.status == Status::AwaitingTrust && previous.status != Status::AwaitingTrust
            {
                show(&app);
            }
            if !has_video(&snapshot) && (has_video(&previous) || video.lock().unwrap().visible) {
                let _ = position(window.clone(), video.clone(), [0.; 4]);
                let _ = presentation(&window, &video, false);
            }
            if snapshot.settings.sounds && snapshot.status == Status::InRoom {
                let members = |s: &Snapshot| {
                    s.participants
                        .iter()
                        .skip(1)
                        .filter(|p| p.connected)
                        .map(|p| p.id.clone())
                        .collect::<std::collections::BTreeSet<_>>()
                };
                let before = members(&previous);
                let after = members(&snapshot);
                if !after.is_subset(&before) {
                    talkin_platform::chime(true)
                } else if !before.is_subset(&after) {
                    talkin_platform::chime(false)
                }
            }
            let key = (
                snapshot.status,
                snapshot.microphone,
                snapshot.muted,
                snapshot.sharing,
                snapshot.preparing,
                snapshot.settings.language,
            );
            if last_icon != Some(key) {
                last_icon = Some(key);
                let _ = tray.set_icon(Some(icon(&app, &snapshot)));
                for (item, text) in items.iter().zip(labels(snapshot.settings.language)) {
                    let _ = item.set_text(text);
                }
                let active = snapshot.status == Status::InRoom;
                let _ = items[1].set_enabled(active && !snapshot.muted);
                let _ = items[2].set_enabled(active && snapshot.muted);
                let _ = items[3].set_enabled(snapshot.sharing || snapshot.preparing);
            }
            previous = snapshot;
            tokio::select! {
                _ = talkin_platform::changed() => {},
                _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {},
            }
        }
    });
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg("--background")
                .build(),
        )
        .manage(Video::default())
        .setup(|app| {
            desktop(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            monitors,
            snapshot,
            save_report,
            approve,
            forget,
            retry,
            preferences,
            fullscreen,
            is_fullscreen,
            mute,
            share,
            set_video_preferences,
            decide_video,
            leave,
            viewport
        ])
        .build(tauri::generate_context!())
        .expect("Unable to start talkin")
        .run(|app, event| match event {
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => show(app),
            tauri::RunEvent::Exit => {
                EXITING.store(true, Ordering::Release);
                tauri::async_runtime::block_on(async {
                    app.state::<AsyncMutex<Session>>()
                        .lock()
                        .await
                        .leave()
                        .await;
                });
                // SAFETY: final event on the same thread that installed the observer.
                unsafe { talkin_platform::unwatch() }
            }
            _ => {}
        });
}
