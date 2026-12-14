#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use chrono::{DateTime, Duration, Local, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration as StdDuration, Instant, SystemTime};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewWindow, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutoExt};

#[cfg(target_os = "macos")]
use tauri_nspanel::{tauri_panel, CollectionBehavior, ManagerExt, PanelLevel, StyleMask, WebviewWindowExt};

// On macOS the popover is an NSPanel so it can appear over fullscreen apps.
#[cfg(target_os = "macos")]
tauri_panel! {
    panel!(GlancePanel {
        config: {
            can_become_key_window: true,
            is_floating_panel: true
        }
    })
    panel!(PillPanel {
        config: {
            can_become_key_window: false,
            is_floating_panel: true
        }
    })
    panel_event!(GlanceEvents {
        window_did_resign_key(notification: &NSNotification) -> ()
    })
}

fn show_popover(app: &AppHandle, w: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    if let Ok(p) = app.get_webview_panel("main") {
        p.show_and_make_key();
        return;
    }
    let _ = app;
    let _ = w.show();
    let _ = w.set_focus();
}

/// True while the macOS lock screen / login window is up (other platforms: never).
fn screen_locked() -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    Command::new("ioreg")
        .args(["-n", "Root", "-d1"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).replace(' ', "").contains("\"CGSSessionScreenIsLocked\"=Yes"))
        .unwrap_or(false)
}

// ---------- notch-style greeting pill ----------
static LAST_PILL: Mutex<Option<SystemTime>> = Mutex::new(None);

fn show_pill(app: &AppHandle) {
    *LAST_PILL.lock().unwrap() = Some(SystemTime::now());
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(w) = a.get_webview_window("pill") else { return };
        if let (Ok(Some(m)), Ok(sz)) = (w.primary_monitor(), w.outer_size()) {
            let x = m.position().x as f64 + (m.size().width as f64 - sz.width as f64) / 2.0;
            let _ = w.set_position(PhysicalPosition::new(x, m.position().y as f64));
        }
        #[cfg(target_os = "macos")]
        if let Ok(p) = a.get_webview_panel("pill") {
            p.show();
        } else {
            let _ = w.show();
        }
        #[cfg(not(target_os = "macos"))]
        let _ = w.show();
        let _ = w.eval("window.showPill && window.showPill()");
    });
    let a = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(StdDuration::from_millis(6500));
        let b = a.clone();
        let _ = a.run_on_main_thread(move || {
            if let Some(w) = b.get_webview_window("pill") {
                let _ = w.eval("window.hidePill && window.hidePill()");
            }
        });
        std::thread::sleep(StdDuration::from_millis(600));
        let c = a.clone();
        let _ = a.run_on_main_thread(move || {
            #[cfg(target_os = "macos")]
            if let Ok(p) = c.get_webview_panel("pill") {
                p.hide();
                return;
            }
            if let Some(w) = c.get_webview_window("pill") {
                let _ = w.hide();
            }
        });
    });
}

fn hide_popover(app: &AppHandle, w: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    if let Ok(p) = app.get_webview_panel("main") {
        p.hide();
        return;
    }
    let _ = app;
    let _ = w.hide();
}

// ---------- pricing (USD per 1M tokens): (input, output, cache_read) ----------
// Cache write = 1.25x input (5m TTL) or 2x input (1h TTL).
// Ordered longest-prefix first. Unknown models are reported as "price unknown", never guessed.
const PRICES: &[(&str, f64, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 40.0, 0.20),
    ("claude-mythos-5-2", 8.0, 40.0, 0.20),
    ("claude-fable-5", 10.0, 50.0, 1.0),
    ("claude-mythos-5", 10.0, 50.0, 1.0),
    ("claude-opus-5-5", 4.0, 20.0, 0.20),
    ("claude-opus-5", 5.0, 25.0, 0.50),
    ("claude-opus-4-8", 5.0, 25.0, 0.50),
    ("claude-opus-4-7", 5.0, 25.0, 0.50),
    ("claude-opus-4-6", 5.0, 25.0, 0.50),
    ("claude-opus-4-5", 5.0, 25.0, 0.50),
    ("claude-opus-4", 15.0, 75.0, 1.50),
    ("claude-sonnet-5-5", 2.0, 10.0, 0.10),
    ("claude-sonnet-5", 2.0, 10.0, 0.20),
    ("claude-sonnet-4", 3.0, 15.0, 0.30),
    ("claude-haiku-5-5", 0.10, 0.50, 0.01),
    ("claude-haiku-4-5", 1.0, 5.0, 0.10),
];

fn price(model: &str) -> Option<(f64, f64, f64)> {
    PRICES.iter().find(|p| model.starts_with(p.0)).map(|p| (p.1, p.2, p.3))
}

fn pretty_model(m: &str) -> String {
    let s = m.trim_start_matches("claude-");
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() >= 2 {
        let name = parts[0];
        let ver = parts[1..].join(".");
        let mut c = name.chars();
        let cap = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
        format!("{} {}", cap, ver)
    } else {
        m.to_string()
    }
}

#[derive(Serialize, Default, Clone)]
struct ModelStat {
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    messages: u64,
    cost: Option<f64>,
}

#[derive(Serialize, Default)]
struct Period {
    models: Vec<ModelStat>,
    total_tokens: u64,
    total_cost: f64,
    messages: u64,
    has_unpriced: bool,
}

#[derive(Serialize, Default)]
struct Usage {
    today: Period,
    week: Period,
    month: Period,
}

struct Rec {
    ts: DateTime<Utc>,
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    w5m: u64,
    w1h: u64,
}

fn collect_jsonl(dir: &Path, out: &mut Vec<PathBuf>, cutoff: SystemTime) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_jsonl(&p, out, cutoff);
        } else if p.extension().map_or(false, |x| x == "jsonl") {
            if e.metadata().and_then(|m| m.modified()).map_or(false, |m| m >= cutoff) {
                out.push(p);
            }
        }
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

fn build_period(recs: &[&Rec]) -> Period {
    let mut by: HashMap<String, ModelStat> = HashMap::new();
    for r in recs {
        let s = by.entry(r.model.clone()).or_insert_with(|| ModelStat { model: r.model.clone(), ..Default::default() });
        s.input += r.input;
        s.output += r.output;
        s.cache_read += r.cache_read;
        s.cache_write += r.w5m + r.w1h;
        s.messages += 1;
        if let Some((pi, po, pr)) = price(&r.model) {
            let c = (r.input as f64 * pi
                + r.output as f64 * po
                + r.cache_read as f64 * pr
                + r.w5m as f64 * pi * 1.25
                + r.w1h as f64 * pi * 2.0)
                / 1e6;
            s.cost = Some(s.cost.unwrap_or(0.0) + c);
        }
    }
    let mut models: Vec<ModelStat> = by.into_values().collect();
    models.sort_by(|a, b| {
        b.cost.unwrap_or(0.0).partial_cmp(&a.cost.unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut p = Period::default();
    for m in &mut models {
        p.total_tokens += m.input + m.output + m.cache_read + m.cache_write;
        p.messages += m.messages;
        match m.cost {
            Some(c) => p.total_cost += c,
            None => p.has_unpriced = true,
        }
        m.model = pretty_model(&m.model);
    }
    p.models = models;
    p
}

#[tauri::command]
fn get_usage() -> Usage {
    let Some(home) = home() else { return Usage::default() };
    let root = home.join(".claude").join("projects");
    let cutoff = SystemTime::now() - StdDuration::from_secs(32 * 24 * 3600);
    let mut files = vec![];
    collect_jsonl(&root, &mut files, cutoff);

    let now = Utc::now();
    let week_ago = now - Duration::days(7);
    let month_ago = now - Duration::days(30);
    let today_start = Local::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|d| d.and_local_timezone(Local).single())
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or(now - Duration::hours(24));

    // Claude Code logs the same API response several times while streaming;
    // keep the final (largest output) copy per message id + request id.
    let mut best: HashMap<String, Rec> = HashMap::new();
    let mut anon = 0u64;
    for f in files {
        let Ok(text) = fs::read_to_string(&f) else { continue };
        for line in text.lines() {
            if !line.contains("\"usage\"") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            let Some(ts) = v["timestamp"].as_str().and_then(|s| s.parse::<DateTime<Utc>>().ok()) else { continue };
            if ts < month_ago {
                continue;
            }
            let m = &v["message"];
            let u = &m["usage"];
            let model = m["model"].as_str().unwrap_or("");
            if !u.is_object() || model.is_empty() || model.starts_with('<') {
                continue;
            }
            let n = |x: &Value| x.as_u64().unwrap_or(0);
            let cc = &u["cache_creation"];
            let (w5m, w1h) = if cc.is_object() {
                (n(&cc["ephemeral_5m_input_tokens"]), n(&cc["ephemeral_1h_input_tokens"]))
            } else {
                (n(&u["cache_creation_input_tokens"]), 0)
            };
            let rec = Rec {
                ts,
                model: model.to_string(),
                input: n(&u["input_tokens"]),
                output: n(&u["output_tokens"]),
                cache_read: n(&u["cache_read_input_tokens"]),
                w5m,
                w1h,
            };
            let id = m["id"].as_str().unwrap_or("");
            let key = if id.is_empty() {
                anon += 1;
                format!("anon{}", anon)
            } else {
                format!("{}:{}", id, v["requestId"].as_str().unwrap_or(""))
            };
            match best.get(&key) {
                Some(old) if old.output >= rec.output => {}
                _ => {
                    best.insert(key, rec);
                }
            }
        }
    }
    let all: Vec<&Rec> = best.values().collect();
    let today: Vec<&Rec> = all.iter().copied().filter(|r| r.ts >= today_start).collect();
    let week: Vec<&Rec> = all.iter().copied().filter(|r| r.ts >= week_ago).collect();
    Usage { today: build_period(&today), week: build_period(&week), month: build_period(&all) }
}

// ---------- real limits: only when a Claude Code CLI login exists ----------

/// Claude Code CLI credentials: (access token, expiry in unix ms).
fn read_cli_creds() -> Option<(String, Option<i64>)> {
    let raw: String = if cfg!(target_os = "macos") {
        let o = Command::new("security")
            .args(["find-generic-password", "-s", "Claude Code-credentials", "-w"])
            .output()
            .ok()?;
        if !o.status.success() {
            return None;
        }
        String::from_utf8_lossy(&o.stdout).to_string()
    } else {
        fs::read_to_string(home()?.join(".claude").join(".credentials.json")).ok()?
    };
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let o = &v["claudeAiOauth"];
    Some((o["accessToken"].as_str()?.to_string(), o["expiresAt"].as_i64()))
}

fn read_cli_token() -> Option<String> {
    read_cli_creds().map(|c| c.0)
}

fn fetch_json(token: &str, url: &str) -> Option<(u16, Value)> {
    // token goes to curl via stdin config so it never appears in the process list
    let mut child = Command::new("curl")
        .args(["-s", "-m", "10", "-w", "\n%{http_code}", "--config", "-", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let cfg = format!(
        "header = \"Authorization: Bearer {}\"\nheader = \"anthropic-beta: oauth-2025-04-20\"\nheader = \"User-Agent: claude-glance\"\n",
        token
    );
    child.stdin.take()?.write_all(cfg.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (body, code) = text.rsplit_once('\n')?;
    let code: u16 = code.trim().parse().ok()?;
    Some((code, serde_json::from_str(body).unwrap_or(Value::Null)))
}

#[tauri::command]
fn fit_height(app: AppHandle, height: f64) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_size(tauri::LogicalSize::new(340.0, height.clamp(120.0, 640.0)));
    }
}

static NAME_CACHE: Mutex<Option<String>> = Mutex::new(None);

/// Greeting name comes from the Claude account itself (None if the account has no name set).
/// Cached once found, so we don't keep hitting the API.
#[tauri::command]
fn get_name() -> Option<String> {
    if let Some(n) = NAME_CACHE.lock().unwrap().clone() {
        return Some(n);
    }
    let token = read_cli_token()?;
    let (code, d) = fetch_json(&token, "https://api.anthropic.com/api/oauth/profile")?;
    if code != 200 {
        return None;
    }
    let a = &d["account"];
    let full = a["display_name"].as_str().filter(|s| !s.trim().is_empty())
        .or_else(|| a["full_name"].as_str().filter(|s| !s.trim().is_empty()))?;
    let first = full.split_whitespace().next().map(String::from)?;
    *NAME_CACHE.lock().unwrap() = Some(first.clone());
    Some(first)
}

enum LimitsFail {
    NoLogin,
    Expired,
    RateLimited,
    Error,
}

fn compute_limits() -> Result<Value, LimitsFail> {
    let (token, expires_at) = read_cli_creds().ok_or(LimitsFail::NoLogin)?;
    // Claude Code tokens last ~8h and are only refreshed when the CLI runs. We never refresh
    // them ourselves (that could invalidate the CLI's own login), so just say so.
    if let Some(exp) = expires_at {
        if Utc::now().timestamp_millis() >= exp {
            return Err(LimitsFail::Expired);
        }
    }
    let (code, d) = fetch_json(&token, "https://api.anthropic.com/api/oauth/usage").ok_or(LimitsFail::Error)?;
    match code {
        200 => {}
        429 => return Err(LimitsFail::RateLimited),
        401 | 403 => return Err(LimitsFail::Expired),
        _ => return Err(LimitsFail::Error),
    }
    let pick = |k: &str| -> Option<Value> {
        let x = d.get(k)?;
        let pct = x.get("utilization_precise").and_then(|v| v.as_f64()).or_else(|| x.get("utilization")?.as_f64())?;
        Some(json!({ "pct": pct, "resets_at": x.get("resets_at").cloned().unwrap_or(Value::Null) }))
    };
    let (session, week) = (pick("five_hour"), pick("seven_day"));
    if session.is_none() && week.is_none() {
        return Err(LimitsFail::Error);
    }
    Ok(json!({ "available": true, "session": session, "week": week }))
}

// ---------- keeping the Claude Code login fresh ----------
// Claude Code's access token lasts ~8h and is only renewed when the CLI makes a request. When we
// see it has expired, we ask the CLI itself to make one tiny request (it renews and stores the
// token safely). We never touch the token ourselves. Opt out from the menu; at most one try / 30 min.
static REFRESH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static LAST_REFRESH_TRY: Mutex<Option<Instant>> = Mutex::new(None);

fn glance_dir() -> PathBuf {
    home().unwrap_or_default().join(".glance")
}

fn auto_refresh_enabled() -> bool {
    !glance_dir().join("auto-refresh-off").exists()
}

fn set_auto_refresh(on: bool) {
    let marker = glance_dir().join("auto-refresh-off");
    if on {
        let _ = fs::remove_file(marker);
    } else {
        let _ = fs::create_dir_all(glance_dir());
        let _ = fs::write(marker, "");
    }
}

fn find_claude() -> Option<PathBuf> {
    let h = home()?;
    let mut candidates = vec![
        h.join(".local/bin/claude"),
        h.join(".claude/local/claude"),
        h.join(".npm-global/bin/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
    ];
    if cfg!(target_os = "windows") {
        candidates.push(h.join(".local/bin/claude.exe"));
        candidates.push(h.join("AppData/Roaming/npm/claude.cmd"));
    }
    if let Some(c) = candidates.into_iter().find(|c| c.exists()) {
        return Some(c);
    }
    // menu-bar apps get a minimal PATH; ask a login shell where the CLI lives
    if cfg!(target_os = "macos") {
        let o = Command::new("/bin/zsh").args(["-lc", "command -v claude"]).output().ok()?;
        let p = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if o.status.success() && !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    None
}

/// Starts a background refresh if allowed. Returns true if one is running (or just started).
fn start_refresh() -> bool {
    if !auto_refresh_enabled() {
        return false;
    }
    if REFRESH_IN_FLIGHT.load(Ordering::SeqCst) {
        return true;
    }
    if let Some(t) = *LAST_REFRESH_TRY.lock().unwrap() {
        if t.elapsed() < StdDuration::from_secs(30 * 60) {
            return false;
        }
    }
    let Some(claude) = find_claude() else { return false };
    if REFRESH_IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return true;
    }
    *LAST_REFRESH_TRY.lock().unwrap() = Some(Instant::now());
    std::thread::spawn(move || {
        let path_env = format!(
            "{}:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:{}",
            home().map(|h| h.join(".local/bin").display().to_string()).unwrap_or_default(),
            std::env::var("PATH").unwrap_or_default()
        );
        let child = Command::new(&claude)
            .args(["-p", "ok", "--model", "haiku", "--no-session-persistence", "--tools", "", "--disable-slash-commands"])
            .env("PATH", path_env)
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            let start = Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if start.elapsed() > StdDuration::from_secs(90) => {
                        let _ = child.kill();
                        break;
                    }
                    Ok(None) => std::thread::sleep(StdDuration::from_millis(500)),
                    Err(_) => break,
                }
            }
        }
        // whatever happened, forget cached failures so the next look re-reads the login
        *LIMITS_CACHE.lock().unwrap() = None;
        *BACKOFF_UNTIL.lock().unwrap() = None;
        REFRESH_IN_FLIGHT.store(false, Ordering::SeqCst);
    });
    true
}

static LIMITS_CACHE: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
static LAST_GOOD: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
static BACKOFF_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

/// Last good numbers marked stale (so the UI can say how old they are), or a plain failure.
fn stale_or_fail(reason: &str) -> Value {
    match LAST_GOOD.lock().unwrap().as_ref() {
        Some((t, v)) => {
            let mut v = v.clone();
            v["stale"] = json!(true);
            v["age_secs"] = json!(t.elapsed().as_secs());
            v["reason"] = json!(reason);
            v
        }
        None => json!({ "available": false, "reason": reason }),
    }
}

#[tauri::command]
fn get_limits() -> Value {
    // The usage endpoint rate-limits aggressively. Ask rarely, back off on 429, and keep the
    // last good numbers around so a hiccup never blanks the display.
    if let Some(until) = *BACKOFF_UNTIL.lock().unwrap() {
        if Instant::now() < until {
            return stale_or_fail("rate_limited");
        }
    }
    if let Some((t, v)) = LIMITS_CACHE.lock().unwrap().as_ref() {
        let ok = v["available"].as_bool().unwrap_or(false) && !v["stale"].as_bool().unwrap_or(false);
        let ttl = if ok { 120 } else { 15 };
        if t.elapsed() < StdDuration::from_secs(ttl) {
            return v.clone();
        }
    }
    let result = match compute_limits() {
        Ok(v) => {
            *LAST_GOOD.lock().unwrap() = Some((Instant::now(), v.clone()));
            v
        }
        Err(LimitsFail::RateLimited) => {
            *BACKOFF_UNTIL.lock().unwrap() = Some(Instant::now() + StdDuration::from_secs(300));
            stale_or_fail("rate_limited")
        }
        Err(LimitsFail::Error) => stale_or_fail("error"),
        Err(LimitsFail::Expired) => {
            if start_refresh() {
                json!({ "available": false, "reason": "refreshing" })
            } else {
                json!({ "available": false, "reason": "expired" })
            }
        }
        Err(LimitsFail::NoLogin) => json!({ "available": false, "reason": "no_login" }),
    };
    *LIMITS_CACHE.lock().unwrap() = Some((Instant::now(), result.clone()));
    result
}

fn main() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_nspanel::init());
    builder
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .invoke_handler(tauri::generate_handler![get_usage, get_limits, get_name, fit_height])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            #[cfg(target_os = "macos")]
            {
                let window = app.get_webview_window("main").expect("main window");
                let panel = window.to_panel::<GlancePanel>().expect("panel");
                panel.set_level(PanelLevel::Floating.value());
                panel
                    .add_style_mask(StyleMask::empty().nonactivating_panel().into())
                    .expect("non-activating panel");
                panel.set_collection_behavior(
                    CollectionBehavior::new().full_screen_auxiliary().can_join_all_spaces().into(),
                );
                let handler = GlanceEvents::new();
                let handle = app.handle().clone();
                handler.window_did_resign_key(move |_| {
                    if let Ok(p) = handle.get_webview_panel("main") {
                        p.hide();
                    }
                });
                panel.set_event_handler(Some(handler.as_ref()));

                // greeting pill: floats above the menu bar, never takes focus or clicks
                let pill = app.get_webview_window("pill").expect("pill window");
                let pp = pill.to_panel::<PillPanel>().expect("pill panel");
                pp.set_level(25);
                pp.add_style_mask(StyleMask::empty().nonactivating_panel().into())
                    .expect("non-activating pill");
                pp.set_collection_behavior(
                    CollectionBehavior::new().full_screen_auxiliary().can_join_all_spaces().into(),
                );
                let _ = pill.set_ignore_cursor_events(true);
            }

            // Repair a broken "Launch at login" entry (e.g. its target app was moved or replaced).
            // Conservative on purpose: only when the registered target no longer exists, never from
            // a disk image / temporary location, and never in dev builds.
            #[cfg(target_os = "macos")]
            if !cfg!(debug_assertions) && app.autolaunch().is_enabled().unwrap_or(false) {
                let here_ok = std::env::current_exe()
                    .map(|e| {
                        let p = e.display().to_string();
                        !(p.starts_with("/Volumes/") || p.contains("/AppTranslocation/") || p.starts_with("/private/var/") || p.starts_with("/tmp/") || p.starts_with("/private/tmp/"))
                    })
                    .unwrap_or(false);
                let target_missing = home()
                    .map(|h| h.join("Library/LaunchAgents/Glance.plist"))
                    .and_then(|plist| {
                        Command::new("/usr/bin/plutil")
                            .args(["-extract", "ProgramArguments.0", "raw", &plist.display().to_string()])
                            .output()
                            .ok()
                    })
                    .map(|o| !o.status.success() || !Path::new(String::from_utf8_lossy(&o.stdout).trim()).exists())
                    .unwrap_or(false);
                if here_ok && target_missing {
                    let _ = app.autolaunch().enable();
                }
            }
            let auto_on = app.autolaunch().is_enabled().unwrap_or(false);
            let auto_item = CheckMenuItem::with_id(app, "autostart", "Launch at login", true, auto_on, None::<&str>)?;
            let greet_item = MenuItem::with_id(app, "greet", "Show greeting", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit Glance", true, None::<&str>)?;
            let refresh_item = CheckMenuItem::with_id(app, "autorefresh", "Auto-refresh Claude login", true, auto_refresh_enabled(), None::<&str>)?;
            let refresh_for_handler = refresh_item.clone();
            let restart_item = MenuItem::with_id(app, "restart", "Restart", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&greet_item, &auto_item, &refresh_item, &sep, &restart_item, &quit_item])?;
            let auto_for_handler = auto_item.clone();

            // macOS: monochrome template glyph that adapts to light/dark menu bars; elsewhere: the colour icon
            let builder = TrayIconBuilder::new();
            #[cfg(target_os = "macos")]
            let builder = builder.icon_templated(tauri::include_image!("icons/tray.png"));
            #[cfg(not(target_os = "macos"))]
            let builder = builder.icon(app.default_window_icon().cloned().expect("icon"));
            let _tray = builder
                .tooltip("Glance")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "quit" => app.exit(0),
                    "restart" => app.restart(),
                    "autorefresh" => {
                        set_auto_refresh(!auto_refresh_enabled());
                        let _ = refresh_for_handler.set_checked(auto_refresh_enabled());
                    }
                    "greet" => show_pill(app),
                    "autostart" => {
                        let m = app.autolaunch();
                        if m.is_enabled().unwrap_or(false) {
                            let _ = m.disable();
                        } else {
                            let _ = m.enable();
                        }
                        let _ = auto_for_handler.set_checked(m.is_enabled().unwrap_or(false));
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        rect,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(w) = app.get_webview_window("main") {
                            if w.is_visible().unwrap_or(false) {
                                hide_popover(app, &w);
                            } else {
                                let scale = w.scale_factor().unwrap_or(1.0);
                                let pos = rect.position.to_physical::<f64>(scale);
                                let size = rect.size.to_physical::<f64>(scale);
                                let win_w = w.outer_size().map(|s| s.width as f64).unwrap_or(340.0);
                                let x = pos.x + size.width / 2.0 - win_w / 2.0;
                                let y = pos.y + size.height + 6.0 * scale;
                                let _ = w.set_position(PhysicalPosition::new(x.max(0.0), y));
                                show_popover(app, &w);
                            }
                        }
                    }
                })
                .build(app)?;
            let _ = &_tray;

            // greet on launch, and again once you are back and unlocked after sleep/lock
            let h = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(StdDuration::from_millis(1500));
                show_pill(&h);
                let mut last = SystemTime::now();
                let mut was_locked = false;
                loop {
                    std::thread::sleep(StdDuration::from_millis(400));
                    let now = SystemTime::now();
                    let gap = now.duration_since(last).unwrap_or_default();
                    last = now;
                    let locked = screen_locked();
                    let woke = gap > StdDuration::from_secs(3); // a 0.4s timer that jumps means we were asleep
                    let unlocked_now = was_locked && !locked;
                    was_locked = locked;
                    if (unlocked_now || woke) && !locked {
                        let recent = LAST_PILL
                            .lock()
                            .unwrap()
                            .and_then(|t| t.elapsed().ok())
                            .map_or(false, |e| e < StdDuration::from_secs(8));
                        if !recent {
                            std::thread::sleep(StdDuration::from_millis(100));
                            show_pill(&h);
                        }
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Focused(false) = event {
                if window.label() == "main" {
                    let _ = window.hide();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running Glance");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Manual check (spends one tiny CLI request): `cargo test refresh_smoke -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn refresh_smoke() {
        let c = find_claude();
        println!("claude found at: {:?}", c);
        assert!(c.is_some());
        *LAST_REFRESH_TRY.lock().unwrap() = None; // skip the cooldown for the test
        assert!(start_refresh());
        let t = Instant::now();
        while REFRESH_IN_FLIGHT.load(Ordering::SeqCst) && t.elapsed() < StdDuration::from_secs(100) {
            std::thread::sleep(StdDuration::from_millis(300));
        }
        println!("refresh finished in {:?}", t.elapsed());
        assert!(!REFRESH_IN_FLIGHT.load(Ordering::SeqCst));
        let (_, exp) = read_cli_creds().expect("creds");
        let left_min = (exp.unwrap() - Utc::now().timestamp_millis()) / 60000;
        println!("access token minutes left: {}", left_min);
        assert!(left_min > 60);
    }
}
