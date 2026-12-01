//! Live session state for Claude: `~/.kerf/live/` holds `state.json` (model
//! including unsaved edits, cameras, annotations and what they refer to) and
//! PNG screenshots of the window and each view. The CLI reads it (`kerf
//! live`) and can ask for fresh screenshots (`kerf look`).

use eframe::egui::{self, Color32, Rect};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join(".kerf").join("live")
}

/// Kerf's UI settings that outlive a run (where the input box sits...).
pub fn ui_settings() -> Value {
    let path = dir().parent().map(|p| p.join("ui.json")).unwrap_or_default();
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

pub fn save_ui_setting(key: &str, value: Value) {
    let Some(path) = dir().parent().map(|p| p.join("ui.json")) else { return };
    let mut all = ui_settings();
    if !all.is_object() {
        all = serde_json::json!({});
    }
    all[key] = value;
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let _ = std::fs::write(path, serde_json::to_string_pretty(&all).unwrap_or_default());
}

/// The last session if it ended in a crash: its `state.json`, when that
/// process is gone and never marked itself closed. None while it's still
/// running (another copy of Kerf) or after a normal quit.
pub fn crashed_session() -> Option<Value> {
    let read = |name: &str| std::fs::read_to_string(dir().join(name)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let state = read("state.json")?;
    let pid = state["pid"].as_u64()? as u32;
    if pid == std::process::id() || process_alive(pid) {
        return None;
    }
    if read("closed.json").and_then(|c| c["pid"].as_u64()) == Some(pid as u64) {
        return None;
    }
    Some(state)
}

fn process_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A normal quit: the next launch won't treat this session as a crash.
pub fn mark_closed() {
    let _ = write_json("closed.json", &serde_json::json!({ "pid": std::process::id(), "at_ms": now_ms() as u64 }));
}

/// Read a file kept in the live folder.
pub fn read_json(name: &str) -> Option<Value> {
    std::fs::read_to_string(dir().join(name)).ok().and_then(|t| serde_json::from_str(&t).ok())
}

pub fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

pub fn write_json(name: &str, v: &Value) -> std::io::Result<()> {
    let d = dir();
    std::fs::create_dir_all(&d)?;
    let tmp = d.join(format!("{name}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(tmp, d.join(name))
}

/// Commands sent by `kerf send`: (request id, command lines). Consumed on read.
pub fn take_commands() -> Option<(String, Vec<String>)> {
    let path = dir().join("commands.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let v: Value = serde_json::from_str(&text).ok()?;
    let id = v["id"].as_str()?.to_string();
    let cmds = v["commands"].as_array()?.iter().filter_map(|c| c.as_str().map(String::from)).collect();
    Some((id, cmds))
}

/// Claude's "I'm working" note (`kerf live`/`look`/`send` refresh it, `kerf
/// send "busy ..."` sets what it says). Some(label) while under 30 s old.
pub fn claude_busy() -> Option<String> {
    let text = std::fs::read_to_string(dir().join("claude-busy.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let at = v["at_ms"].as_f64()? as u128;
    // On until `busy off`; if that never comes, it lapses 20 s after Claude's
    // last command.
    (now_ms().saturating_sub(at) < 20_000).then(|| v["label"].as_str().unwrap_or("").to_string())
}

/// A render request from `kerf look --fit/--view` or `kerf try`: consumed on read.
pub fn take_render_request() -> Option<Value> {
    let path = dir().join("render-request.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    serde_json::from_str(&text).ok()
}

/// True once per `kerf look` request (the request file is consumed).
pub fn take_look_request() -> bool {
    std::fs::remove_file(dir().join("look-request")).is_ok()
}

pub fn write_png(path: &Path, w: usize, h: usize, pixels: &[Color32]) -> anyhow::Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(bytemuck::cast_slice(pixels))?;
    Ok(())
}

/// Capture the window on the next frame and save it plus one crop per view.
/// `views` are (file stem, pane rect in logical points).
pub fn capture(ctx: &egui::Context, views: Vec<(String, Rect)>) {
    let ppp = ctx.pixels_per_point();
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
        let d = dir();
        let _ = std::fs::create_dir_all(&d);
        let (w, h) = (img.size[0], img.size[1]);
        let mut files = vec!["window.png".to_string()];
        let _ = write_png(&d.join("window.png"), w, h, &img.pixels);
        for (stem, r) in views {
            let x0 = ((r.min.x * ppp).round().max(0.0) as usize).min(w);
            let y0 = ((r.min.y * ppp).round().max(0.0) as usize).min(h);
            let x1 = ((r.max.x * ppp).round().max(0.0) as usize).min(w);
            let y1 = ((r.max.y * ppp).round().max(0.0) as usize).min(h);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let mut crop = Vec::with_capacity((x1 - x0) * (y1 - y0));
            for y in y0..y1 {
                crop.extend_from_slice(&img.pixels[y * w + x0..y * w + x1]);
            }
            let name = format!("view-{stem}.png");
            if write_png(&d.join(&name), x1 - x0, y1 - y0, &crop).is_ok() {
                files.push(name);
            }
        }
        let _ = write_json("shots.json", &serde_json::json!({ "at_ms": now_ms() as u64, "files": files }));
    })));
}
