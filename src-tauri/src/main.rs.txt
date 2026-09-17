// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use tauri_plugin_shell::ShellExt;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
pub struct SubtitleTrack {
    pub index: usize,
    pub language: String,
    pub title: String,
    pub codec: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct ExtractedSubtitle {
    pub text: String,
    pub format: String, // فرمت فایل خام: ass, srt یا vtt
}


use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{Emitter, Manager, State, Window};
use tauri_plugin_clipboard_manager::ClipboardExt;

// ساختار داده برای وضعیت پونز (Always on Top)
pub struct PinState {
    pub mode: Mutex<String>,
    pub is_playing: Mutex<bool>,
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

// ۱. مدیریت دکمه‌های ویندوز (Minimize, Maximize, Close)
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

// ۲. مدیریت پونز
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

// ۳. کپی متن و تصویر در کلیپ‌بورد
#[tauri::command]
fn copy_text_to_clipboard(app: tauri::AppHandle, text: String) -> Result<(), String> {
    app.clipboard().write_text(text).map_err(|e| format!("خطا در کلیپ‌بورد: {}", e))?;
    Ok(())
}

#[tauri::command]
fn copy_image_to_clipboard(app: tauri::AppHandle, png_bytes: Vec<u8>) -> Result<(), String> {
    let decoded = image::load_from_memory(&png_bytes)
        .map_err(|e| format!("خطا در رمزگشایی تصویر: {}", e))?
        .to_rgba8();

    let (width, height) = decoded.dimensions();
    let rgba_raw = decoded.into_raw();
    let img = tauri::image::Image::new_owned(rgba_raw, width, height);
    
    app.clipboard().write_image(&img)
        .map_err(|e| format!("خطا در کلیپ‌بورد ویندوز: {}", e))?;
    
    Ok(())
}

// ۴. مدیریت آرگومان‌های استارت (فقط یک‌بار خوانده می‌شود تا در F5 تکرار نشود)
static ARGS_CONSUMED: AtomicBool = AtomicBool::new(false);

#[tauri::command]
fn get_cli_args() -> Vec<String> {
    if !ARGS_CONSUMED.swap(true, Ordering::SeqCst) {
        std::env::args().collect()
    } else {
        Vec::new()
    }
}

// تابع کمکی تشخیص پسوند ویدیو
fn is_video_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    let media_exts = [
        // ویدیوها
        ".mp4", ".mkv", ".avi", ".mov", ".webm", ".ts", ".flv", ".wmv", ".m4v",
        // موزیک‌ها و فایل‌های صوتی 🎵
        ".mp3", ".wav", ".flac", ".aac", ".ogg", ".m4a", ".wma", ".opus", ".alac"
    ];
    media_exts.iter().any(|ext| lower.ends_with(ext))
}


#[tauri::command]
async fn scan_internal_subtitles(app: tauri::AppHandle, video_path: String) -> Result<Vec<SubtitleTrack>, String> {
    let output = app.shell().sidecar("ffprobe")
        .map_err(|e| format!("خطای اجرای ffprobe: {}", e))?
        .args(["-v", "quiet", "-print_format", "json", "-show_streams", "-select_streams", "s", &video_path])
        .output()
        .await
        .map_err(|e| format!("خطا در خواندن متادیتای ویدیو: {}", e))?;

    if !output.status.success() {
        return Err("خطا در بررسی استریم‌های ویدیو".to_string());
    }

    let json_str = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
    
    let mut tracks = Vec::new();
    if let Some(streams) = parsed.get("streams").and_then(|s| s.as_array()) {
        for stream in streams {
            let index = stream.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
            let codec = stream.get("codec_name").and_then(|c| c.as_str()).unwrap_or("").to_lowercase();
            
            let tags = stream.get("tags");
            let language = tags.and_then(|t| t.get("language")).and_then(|l| l.as_str()).unwrap_or("").to_string();
            
            // 👈 استخراج دقیق عنوان ثبت‌شده در متادیتای فیلم (بدون هیچ تغییری)
            let title = tags.and_then(|t| {
                t.get("title")
                    .or_else(|| t.get("TITLE"))
                    .or_else(|| t.get("Title"))
                    .or_else(|| t.get("handler_name"))
                    .or_else(|| t.get("description"))
            }).and_then(|t| t.as_str()).unwrap_or("").to_string();

            // فقط استریم‌های متنی (فیلتر کردن زیرنویس‌های تصویری مثل DVD/PGS)
            if codec != "hdmv_pgs_subtitle" && codec != "dvd_subtitle" {
                tracks.push(SubtitleTrack { index, language, title, codec });
            }
        }
    }
    
    Ok(tracks)
}

#[tauri::command]
async fn extract_internal_subtitle(app: tauri::AppHandle, video_path: String, stream_index: usize, codec: String) -> Result<ExtractedSubtitle, String> {
    // تعیین فرمت خروجی دقیقاً مطابق فرمت اصلی داخل فیلم بدون تغییر
    let format = match codec.as_str() {
        "ass" | "ssa" => "ass",
        "webvtt" => "vtt",
        _ => "srt", // subrip و سایر فرمت‌های متنی
    };

    let temp_dir = std::env::temp_dir();
    let temp_file = temp_dir.join(format!("zenith_raw_{}_{}.{}", std::process::id(), stream_index, format));
    let temp_file_str = temp_file.to_string_lossy().to_string();

    let map_arg = format!("0:{}", stream_index);
    
    // 👈 استفاده از -c:s copy برای استخراج خام و دست‌نخورده (بدون پردازش و تبدیل توسط ffmpeg)
    let output = app.shell().sidecar("ffmpeg")
        .map_err(|e| format!("خطای اجرای ffmpeg: {}", e))?
        .args([
            "-y", 
            "-i", &video_path, 
            "-map", &map_arg, 
            "-c:s", "copy",
            &temp_file_str
        ])
        .output()
        .await
        .map_err(|e| format!("خطا در فرآیند استخراج خام: {}", e))?;

    if !temp_file.exists() {
        let err_msg = String::from_utf8_lossy(&output.stderr);
        return Err(format!("فایل زیرنویس خام ایجاد نشد: {}", err_msg));
    }

    let bytes = std::fs::read(&temp_file).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&temp_file);

    // حذف خودکار هدر BOM در صورت وجود و خواندن رشته
    let content = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&bytes[3..]).to_string()
    } else {
        String::from_utf8_lossy(&bytes).to_string()
    };

    Ok(ExtractedSubtitle {
        text: content,
        format: format.to_string(),
    })
}


fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        // دریافت فایل جدید زمانی که برنامه از قبل باز است
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            for arg in argv.iter().skip(1) {
                if is_video_path(arg) {
                    let _ = app.emit("open-video-file", arg.clone());
                    break;
                }
            }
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
        .invoke_handler(tauri::generate_handler![
            perform_window_action,
            shadow_pin_control,
            report_video_status,
            copy_text_to_clipboard,
            copy_image_to_clipboard,
            get_cli_args,
            scan_internal_subtitles,
            extract_internal_subtitle,
            read_text_file
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}


#[tauri::command]
fn read_text_file(file_path: String) -> Result<String, String> {
    let bytes = std::fs::read(&file_path).map_err(|e| e.to_string())?;
    // حذف هدر BOM در صورت وجود و تبدیل ایمن به متن
    let content = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&bytes[3..]).to_string()
    } else {
        String::from_utf8_lossy(&bytes).to_string()
    };
    Ok(content)
}