#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};
use talkin_core::{BoxVideoFrame, Control, Interface, Monitor, Session, Snapshot};
use tauri::{Manager as _, State, WebviewWindow};
use tokio::sync::Mutex as AsyncMutex;

type Reply<T = ()> = Result<T, String>;
type Manager<'a> = State<'a, AsyncMutex<Session>>;
fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
async fn interfaces(manager: Manager<'_>) -> Reply<Vec<Interface>> {
    manager.lock().await.networks().map_err(message)
}

#[tauri::command]
fn monitors() -> Vec<Monitor> {
    talkin_platform::displays()
        .into_iter()
        .enumerate()
        .map(|(i, id)| Monitor {
            id: id.to_string(),
            name: format!("Display {} · {}", i + 1, id),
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
async fn connect(
    manager: Manager<'_>,
    window: WebviewWindow,
    video: State<'_, Video>,
    local: Ipv4Addr,
    remote: Option<Ipv4Addr>,
    ptime: u16,
    consent: bool,
) -> Reply {
    let mut session = manager.lock().await;
    session
        .connect(
            local,
            remote,
            ptime,
            consent,
            renderer(window, video.inner().clone()),
        )
        .map_err(message)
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
async fn share(manager: Manager<'_>, id: Option<String>) -> Reply {
    let display = id.map(|id| id.parse()).transpose().map_err(message)?;
    manager
        .lock()
        .await
        .control(Control::Share(display))
        .map_err(message)
}

#[tauri::command]
async fn leave(manager: Manager<'_>) -> Reply {
    manager.lock().await.leave().await;
    Ok(())
}

#[tauri::command]
fn viewport(
    window: WebviewWindow,
    video: State<'_, Video>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Reply {
    let rect = [x, y, width, height];
    if !rect.iter().all(|v| v.is_finite() && v.abs() <= 32768.) {
        return Err("Invalid video area".into());
    }
    let video = video.inner().clone();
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

fn main() {
    tauri::Builder::default()
        .manage(AsyncMutex::new(Session::default()))
        .manage(Video::default())
        .invoke_handler(tauri::generate_handler![
            interfaces,
            monitors,
            snapshot,
            save_report,
            connect,
            mute,
            share,
            leave,
            viewport
        ])
        .run(tauri::generate_context!())
        .expect("Unable to start talkin");
}
