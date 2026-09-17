use tauri::{State, Window, Manager, Emitter};
use std::sync::Mutex;

use tauri_plugin_clipboard_manager::ClipboardExt;


pub struct PinState {
    pub mode: Mutex<String>,
    pub is_playing: Mutex<bool>,
}

pub struct StartupState {
    pub file_path: Mutex<Option<String>>,
}

fn apply_pin_logic(window: &Window, mode: &str, is_playing: bool) -> Result<bool, String> {
    let should_pin = match mode {
        "always" => true,
        "off" => false,
        "playing" => is_playing,
        "paused" => !is_playing,
        _ => false,
    };
    window.set_always_on_top(should_pin).map_err(|e| e.to_string())?;
    Ok(should_pin)
}

#[tauri::command]
fn perform_window_action(window: Window, action: String) {
    match action.as_str() {
        "minimize" => { let _ = window.minimize(); }
        "maximize" => {
            if let Ok(is_max) = window.is_maximized() {
                if is_max { let _ = window.unmaximize(); } else { let _ = window.maximize(); }
            }
        }
        "close" => { let _ = window.close(); }
        _ => {}
    }
}

#[tauri::command]
fn shadow_pin_control(window: Window, mode: String, state: State<'_, PinState>) -> Result<String, String> {
    let mut current_mode = state.mode.lock().unwrap();
    let current_playing = state.is_playing.lock().unwrap();
    *current_mode = mode.clone();
    let pinned = apply_pin_logic(&window, &current_mode, *current_playing)?;
    let status_text = if pinned { "فعال" } else { "غیرفعال" };
    Ok(format!("وضعیت پونز به {} تغییر یافت (پونز: {})", *current_mode, status_text))
}

#[tauri::command]
fn report_video_status(window: Window, is_playing: bool, state: State<'_, PinState>) -> Result<(), String> {
    let current_mode = state.mode.lock().unwrap();
    let mut current_playing = state.is_playing.lock().unwrap();
    *current_playing = is_playing;
    apply_pin_logic(&window, &current_mode, *current_playing)?;
    Ok(())
}

#[tauri::command]
fn get_startup_file(state: State<'_, StartupState>) -> Option<String> {
    let mut path_lock = state.file_path.lock().unwrap();
    path_lock.take()
}

// تابع کمکی برای پیدا کردن اولین مسیر فایل معتبر در میان آرگومان‌ها
fn find_valid_file_path(args: &[String]) -> Option<String> {
    args.iter().skip(1).find_map(|arg| {
        let p = std::path::Path::new(arg);
        if p.is_file() {
            Some(arg.clone())
        } else {
            None
        }
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        // 👈 پلاگین مدیریت ارسال فایل هنگام باز بودن برنامه
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if let Some(file_path) = find_valid_file_path(&args) {
                // ارسال مسیر فایل به فرانت‌اند
                let _ = app.emit("open-file-from-system", file_path);
            }
            // فوکوس روی پنجره موجود
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .manage(PinState {
            mode: Mutex::new("off".to_string()),
            is_playing: Mutex::new(false),
        })
        .manage(StartupState {
            file_path: Mutex::new(None),
        })
        // 👈 خواندن فایل وقتی برنامه بسته بوده و تازه اجرا شده
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            let args: Vec<String> = std::env::args().collect();
            if let Some(file_path) = find_valid_file_path(&args) {
                let state = app.state::<StartupState>();
                let mut path_lock = state.file_path.lock().unwrap();
                *path_lock = Some(file_path);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            shadow_pin_control,
            report_video_status,
            perform_window_action,
            get_startup_file,
            copy_image_to_clipboard,
            copy_text_to_clipboard,
            scan_internal_subtitles,
            extract_internal_subtitle
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}


#[tauri::command]
fn copy_image_to_clipboard(app: tauri::AppHandle, png_bytes: Vec<u8>) -> Result<(), String> {
    // ۱. رمزگشایی بایت‌های PNG به داده‌های خام RGBA
    let decoded = image::load_from_memory(&png_bytes)
        .map_err(|e| format!("خطا در رمزگشایی تصویر: {}", e))?
        .to_rgba8();

    let (width, height) = decoded.dimensions();
    let rgba_raw = decoded.into_raw();

    // ۲. ساخت تصویر تائوری با استفاده از متد new_owned
    let img = tauri::image::Image::new_owned(rgba_raw, width, height);
    
    // ۳. کپی مستقیم در کلیپ‌بورد سیستم‌عامل
    app.clipboard().write_image(&img)
        .map_err(|e| format!("خطا در کلیپ‌بورد ویندوز: {}", e))?;
    
    Ok(())
}


#[tauri::command]
fn copy_text_to_clipboard(app: tauri::AppHandle, text: String) -> Result<(), String> {
    app.clipboard().write_text(text).map_err(|e| format!("خطا در کلیپ‌بورد: {}", e))?;
    Ok(())
}


use tauri_plugin_shell::ShellExt;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub index: usize,
    pub language: String,
    pub title: String,
    pub codec: String,
}

#[tauri::command]
async fn scan_internal_subtitles(app: tauri::AppHandle, video_path: String) -> Result<Vec<SubtitleTrack>, String> {
    // اسکن ویدیو توسط ffprobe جاسازی شده در برنامه
    let output = app.shell().sidecar("ffprobe")
        .map_err(|e| e.to_string())?
        .args(["-v", "quiet", "-print_format", "json", "-show_streams", "-select_streams", "s", &video_path])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Err("خطا در اسکن ویدیو".to_string());
    }

    let json_str = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
    
    let mut tracks = Vec::new();
    if let Some(streams) = parsed.get("streams").and_then(|s| s.as_array()) {
        for stream in streams {
            let index = stream.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
            let codec = stream.get("codec_name").and_then(|c| c.as_str()).unwrap_or("unknown").to_string();
            
            let tags = stream.get("tags");
            let language = tags.and_then(|t| t.get("language")).and_then(|l| l.as_str()).unwrap_or("und").to_string();
            let title = tags.and_then(|t| t.get("title")).and_then(|t| t.as_str()).unwrap_or("").to_string();
            
            // فرمت‌های تصویری مثل pgs قابل تبدیل به متن ساده نیستند، پس فیلتر می‌شوند
            if codec != "hdmv_pgs_subtitle" && codec != "dvd_subtitle" {
                tracks.push(SubtitleTrack { index, language, title, codec });
            }
        }
    }
    
    Ok(tracks)
}

#[tauri::command]
async fn extract_internal_subtitle(app: tauri::AppHandle, video_path: String, stream_index: usize) -> Result<String, String> {
    // استخراج زیرنویس در قالب WebVTT به صورت مستقیم در حافظه (بدون ساخت فایل در هارد)
    let map_arg = format!("0:{}", stream_index);
    let output = app.shell().sidecar("ffmpeg")
        .map_err(|e| e.to_string())?
        .args([
            "-y", 
            "-i", &video_path, 
            "-map", &map_arg, 
            "-f", "webvtt", 
            "-" // این علامت باعث می‌شود خروجی به جای فایل، در خروجی استاندارد چاپ شود
        ])
        .output()
        .await
        .map_err(|e| e.to_string())?;

    let vtt_content = String::from_utf8_lossy(&output.stdout).to_string();
    Ok(vtt_content)
}




