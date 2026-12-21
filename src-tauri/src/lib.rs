use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::io::{BufRead, BufReader};
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Teto do analyze — a UI nunca pode ficar presa em "Analisando...".
pub const ANALYZE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

pub fn create_hidden_command<P: AsRef<std::ffi::OsStr>>(program: P) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Resultado de um processo externo rodado com teto de tempo.
pub struct CapturedRun {
    pub success: bool,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
}

pub fn log_file_path(app: &AppHandle) -> PathBuf {
    get_app_dir(app).join("logs").join("app.log")
}

/// Anexa uma linha ao log do app (cria `logs/`, recicla acima de 2 MB).
pub fn append_log(path: &Path, msg: &str) {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if fs::metadata(path).map(|m| m.len() > 2_000_000).unwrap_or(false) {
        let _ = fs::remove_file(path);
    }
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{}] {}", ts, msg);
    }
}

/// Roda um comando com teto de tempo, captura stdout/stderr e mata a árvore de
/// processos se estourar. Sem isso, um yt-dlp travado deixa a UI em
/// "Analisando..." para sempre (não existe timeout no `Command::output`).
pub fn run_command_capture(
    mut cmd: Command,
    timeout: std::time::Duration,
    label: &str,
    log: Option<&Path>,
) -> Result<CapturedRun, String> {
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let shown: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().to_string()).collect();
    let program = cmd.get_program().to_string_lossy().to_string();
    if let Some(p) = log {
        append_log(p, &format!("[{}] run: {} {}", label, program, shown.join(" ")));
    }

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        let msg = format!("Falha ao iniciar {}: {}", label, e);
        if let Some(p) = log {
            append_log(p, &format!("[{}] {}", label, msg));
        }
        msg
    })?;
    let pid = child.id();

    let out_handle = child.stdout.take().map(|mut p| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = p.read_to_string(&mut buf);
            buf
        })
    });
    let err_handle = child.stderr.take().map(|mut p| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = p.read_to_string(&mut buf);
            buf
        })
    });

    let finished = Arc::new(AtomicBool::new(false));
    let killed = Arc::new(AtomicBool::new(false));
    let (finished_w, killed_w) = (finished.clone(), killed.clone());
    // ponytail: pid reciclado entre fim do filho e o kill é janela de 100 ms;
    // trocar por Job Object se aparecer matando processo alheio.
    let watchdog = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if finished_w.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if !finished_w.load(Ordering::SeqCst) {
            killed_w.store(true, Ordering::SeqCst);
            let _ = create_hidden_command("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .output();
        }
    });

    let status = child.wait().map_err(|e| format!("Falha ao aguardar {}: {}", label, e))?;
    finished.store(true, Ordering::SeqCst);
    let _ = watchdog.join();

    let stdout = out_handle.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
    let stderr = err_handle.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
    let timed_out = killed.load(Ordering::SeqCst);

    if let Some(p) = log {
        let tail: Vec<&str> = stderr.lines().rev().take(6).collect();
        append_log(
            p,
            &format!(
                "[{}] fim: code={:?} timed_out={} stderr(6 ultimas): {}",
                label,
                status.code(),
                timed_out,
                tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
            ),
        );
    }

    Ok(CapturedRun { success: status.success() && !timed_out, timed_out, stdout, stderr })
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AnalysisResult {
    pub title: String,
    pub resolutions: Vec<String>,
    pub opts: serde_json::Value,
    pub strategy: String,
    pub thumbnail: Option<String>,
    pub duration: Option<String>,
    pub uploader: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PlaylistVideo {
    pub title: String,
    pub url: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PlaylistResult {
    pub title: String,
    pub videos: Vec<PlaylistVideo>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct DownloadProgressPayload {
    pub task_id: String,
    pub status: String,
    pub progress: f64,
    pub speed: String,
    pub eta: String,
    pub message: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Settings {
    pub paths: Vec<String>,
    #[serde(default)]
    pub proxies: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct HistoryItem {
    pub title: String,
    pub path: String,
    pub date: String,
    pub r#type: String,
    pub size: serde_json::Value,
}

pub fn get_app_dir(app: &AppHandle) -> PathBuf {
    use tauri::Manager;
    let path = app.path().app_local_data_dir().unwrap_or_else(|_| {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            PathBuf::from(local_app_data).join("com.siriux.youtubedownloader")
        } else if let Ok(user_profile) = std::env::var("USERPROFILE") {
            PathBuf::from(user_profile).join(".youtubedownloader")
        } else {
            PathBuf::from("data")
        }
    });
    if !path.exists() {
        let _ = fs::create_dir_all(&path);
    }
    path
}

fn get_bin_path(app: &AppHandle, binary_name: &str) -> PathBuf {
    use tauri::Manager;

    let mut candidates: Vec<PathBuf> = Vec::new();

    // 1. Tauri resource directory (bundled package)
    if let Ok(res_dir) = app.path().resource_dir() {
        candidates.push(res_dir.join("bin").join(binary_name));
        candidates.push(res_dir.join(binary_name));
        candidates.push(res_dir.join("resources").join("bin").join(binary_name));
        candidates.push(res_dir.join("resources").join(binary_name));
        candidates.push(res_dir.join("_up_").join("bin").join(binary_name));
    }

    // 2. Next to executable
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            candidates.push(exe_dir.join("bin").join(binary_name));
            candidates.push(exe_dir.join(binary_name));
            candidates.push(exe_dir.join("resources").join("bin").join(binary_name));
            candidates.push(exe_dir.join("resources").join(binary_name));
            candidates.push(exe_dir.join("_up_").join("bin").join(binary_name));
        }
    }

    // 3. Workspace / local dev directory
    candidates.push(PathBuf::from("bin").join(binary_name));
    candidates.push(PathBuf::from("../bin").join(binary_name));
    candidates.push(PathBuf::from("src-tauri/bin").join(binary_name));

    for p in candidates {
        if p.exists() {
            return p.canonicalize().unwrap_or(p);
        }
    }

    // 4. Fallback to binary name in PATH
    PathBuf::from(binary_name)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AnalyzeMode {
    LeanVideo,
    LeanPlaylist,
    FullVideo,       // fallback do vídeo: caminho completo sem --sleep-requests
    PlaylistRetry,   // retry da playlist: lean + jar anônimo + proxy (sem JS)
}

fn analyze_args(url: &str, mode: AnalyzeMode, qjs: Option<&Path>, cookie: Option<&Path>, proxy: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    let push = |a: &mut Vec<String>, xs: &[&str]| xs.iter().for_each(|x| a.push(x.to_string()));
    match mode {
        AnalyzeMode::LeanVideo => {
            push(&mut a, &["--dump-json", "--no-playlist", "--no-warnings", "--socket-timeout", "10", "--retries", "2"]);
            if let Some(p) = proxy {
                a.push("--proxy".to_string());
                a.push(p.to_string());
            }
        }
        AnalyzeMode::LeanPlaylist => {
            push(&mut a, &["--flat-playlist", "--dump-json", "--no-warnings", "--socket-timeout", "10", "--retries", "2"]);
            if let Some(p) = proxy {
                a.push("--proxy".to_string());
                a.push(p.to_string());
            }
        }
        AnalyzeMode::FullVideo => {
            push(&mut a, &["--dump-json", "--no-playlist", "--no-warnings", "--remote-components", "ejs:github"]);
            if let Some(q) = qjs {
                a.push("--js-runtimes".to_string());
                a.push(format!("quickjs:{}", q.to_string_lossy()));
            } else {
                a.push("--js-runtimes".to_string());
                a.push("node".to_string());
            }
            push(&mut a, &["--socket-timeout", "20", "--retries", "3"]);
            if let Some(j) = cookie {
                a.push("--cookies".to_string());
                a.push(j.to_string_lossy().to_string());
            }
            if let Some(p) = proxy {
                a.push("--proxy".to_string());
                a.push(p.to_string());
            }
        }
        AnalyzeMode::PlaylistRetry => {
            push(&mut a, &["--flat-playlist", "--dump-json", "--no-warnings", "--socket-timeout", "20", "--retries", "3"]);
            if let Some(j) = cookie {
                a.push("--cookies".to_string());
                a.push(j.to_string_lossy().to_string());
            }
            if let Some(p) = proxy {
                a.push("--proxy".to_string());
                a.push(p.to_string());
            }
        }
    }
    a.push(url.to_string());
    a
}

fn run_yt_dlp(bin: &Path, args: &[String], timeout: std::time::Duration, label: &str, log: Option<&Path>) -> Result<String, String> {
    let mut cmd = create_hidden_command(bin);
    cmd.args(args);
    let out = run_command_capture(cmd, timeout, label, log)?;
    if out.timed_out {
        return Err(format!("yt-dlp excedeu {}s (timeout)", timeout.as_secs()));
    }
    if out.success {
        return Ok(out.stdout);
    }
    let msg = out.stderr.trim().to_string();
    Err(if msg.is_empty() {
        "yt-dlp encerrou sem saída de erro".to_string()
    } else {
        msg
    })
}

fn parse_video_json(json_str: &str) -> Result<AnalysisResult, String> {
    let val: serde_json::Value = serde_json::from_str(json_str).map_err(|e| e.to_string())?;
    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("video").to_string();
    let thumbnail = val.get("thumbnail").and_then(|v| v.as_str()).map(|s| s.to_string());
    let uploader = val.get("uploader").or_else(|| val.get("channel")).and_then(|v| v.as_str()).map(|s| s.to_string());
    let duration = val.get("duration").and_then(|v| v.as_i64()).map(|d| format!("{:02}:{:02}", d / 60, d % 60));
    let mut resolutions = Vec::new();
    if let Some(formats) = val.get("formats").and_then(|v| v.as_array()) {
        for f in formats {
            let vcodec = f.get("vcodec").and_then(|v| v.as_str()).unwrap_or("none");
            let ext = f.get("ext").and_then(|v| v.as_str()).unwrap_or("");
            if vcodec == "none" || ext == "mhtml" {
                continue;
            }
            if let Some(height) = f.get("height").and_then(|v| v.as_i64()) {
                if height >= 144 {
                    let h_str = height.to_string();
                    if !resolutions.contains(&h_str) {
                        resolutions.push(h_str);
                    }
                }
            }
        }
    }
    resolutions.sort_by(|x, y| y.parse::<i32>().unwrap_or(0).cmp(&x.parse::<i32>().unwrap_or(0)));
    if resolutions.is_empty() {
        resolutions.push("Melhor".to_string());
    }
    Ok(AnalysisResult {
        title,
        resolutions,
        opts: serde_json::json!({}),
        strategy: "Direct".to_string(),
        thumbnail,
        duration,
        uploader,
    })
}

fn parse_playlist_stdout(stdout_str: &str) -> PlaylistResult {
    let mut videos = Vec::new();
    let mut playlist_title = "Playlist".to_string();
    for line in stdout_str.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(pt) = val.get("playlist_title").and_then(|v| v.as_str()) {
                playlist_title = pt.to_string();
            }
            let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("Vídeo").to_string();
            let video_url = val.get("url").or_else(|| val.get("webpage_url")).and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !video_url.is_empty() {
                videos.push(PlaylistVideo { title, url: video_url });
            }
        }
    }
    PlaylistResult { title: playlist_title, videos }
}

fn needs_fallback(r: &AnalysisResult) -> bool {
    // Metadado parcial não pode ser aceito calado: 1 altura só ou teto <720p
    // dispara o caminho completo 1x. Vídeo legitimamente 360p paga esse
    // fallback na 1ª análise; depois o resultado (mesmo baixo) entra no cache.
    let max_h = r.resolutions.iter().filter_map(|s| s.parse::<i32>().ok()).max().unwrap_or(0);
    r.resolutions.len() <= 1 || max_h < 720
}

fn unique_task_id(prefix: &str) -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{}-{}-{}", prefix, std::process::id(), nanos, seq)
}

fn analyze_video_blocking(app: &AppHandle, url: &str) -> Result<AnalysisResult, String> {
    use std::time::Duration;
    let yt_dlp = get_bin_path(app, "yt-dlp.exe");
    println!("[analyze_video] Using yt-dlp binary at: {:?}", yt_dlp);
    let log = log_file_path(app);
    let proxy = identity::next_proxy(app);
    let lean_args = analyze_args(url, AnalyzeMode::LeanVideo, None, None, proxy.as_deref());
    let lean_err: String;
    match run_yt_dlp(&yt_dlp, &lean_args, Duration::from_secs(60), "analyze_video", Some(&log)) {
        Ok(stdout) => match parse_video_json(&stdout) {
            Ok(r) if !needs_fallback(&r) => return Ok(r),
            Ok(_) => lean_err = "lean retornou metadado incompleto".to_string(),
            Err(e) => return Err(format!("Erro no yt-dlp: {}", e)),
        },
        Err(e) => {
            // Erro lean genérico (rede/timeout) NÃO cai no caminho JS lento:
            // só bloqueio anti-bot justifica o fallback completo.
            if !identity::is_block_error(&e) {
                return Err(format!("Erro no yt-dlp: {}", e));
            }
            lean_err = e;
        }
    }
    println!("[analyze_video] fallback completo (lean: {})", lean_err);
    let qjs = get_bin_path(app, "qjs.exe");
    let cookies = identity::prepare_cookie(app, &unique_task_id("analyze"));
    let full_args = analyze_args(
        url,
        AnalyzeMode::FullVideo,
        if qjs.exists() { Some(qjs.as_path()) } else { None },
        cookies.as_deref(),
        proxy.as_deref(),
    );
    let res = run_yt_dlp(&yt_dlp, &full_args, Duration::from_secs(180), "analyze_video_full", Some(&log))
        .and_then(|s| parse_video_json(&s))
        .map_err(|e| format!("Erro no yt-dlp: {} (lean: {})", e, lean_err));
    if let Some(j) = &cookies {
        let _ = fs::remove_file(j);
    }
    res
}

fn analyze_playlist_blocking(app: &AppHandle, url: &str) -> Result<PlaylistResult, String> {
    use std::time::Duration;
    let yt_dlp = get_bin_path(app, "yt-dlp.exe");
    println!("[analyze_playlist] Using yt-dlp binary at: {:?}", yt_dlp);
    let log = log_file_path(app);
    let proxy = identity::next_proxy(app);
    let lean_args = analyze_args(url, AnalyzeMode::LeanPlaylist, None, None, proxy.as_deref());
    let lean_err: String;
    match run_yt_dlp(&yt_dlp, &lean_args, Duration::from_secs(120), "analyze_playlist", Some(&log)) {
        Ok(stdout) => {
            let r = parse_playlist_stdout(&stdout);
            if !r.videos.is_empty() {
                return Ok(r);
            }
            lean_err = "lean retornou playlist vazia".to_string();
        }
        Err(e) => lean_err = e,
    }
    // Retry 1x com jar anônimo + proxy (sem JS: flat não decifra stream).
    // Cobre usuário com proxy configurado e sessão barrada.
    println!("[analyze_playlist] retry com cookie/proxy (lean: {})", lean_err);
    let cookies = identity::prepare_cookie(app, &unique_task_id("analyze-playlist"));
    let retry_args = analyze_args(url, AnalyzeMode::PlaylistRetry, None, cookies.as_deref(), proxy.as_deref());
    let res = run_yt_dlp(&yt_dlp, &retry_args, Duration::from_secs(180), "analyze_playlist_retry", Some(&log))
        .map(|s| parse_playlist_stdout(&s))
        .map_err(|e| format!("Erro ao analisar playlist: {} (lean: {})", e, lean_err));
    if let Some(j) = &cookies {
        let _ = fs::remove_file(j);
    }
    res
}

#[tauri::command]
async fn analyze_video(app: AppHandle, url: String) -> Result<AnalysisResult, String> {
    let key = analysis_cache::video_key(&url)
        .unwrap_or_else(|| analysis_cache::fallback_key(&url));
    let cache = analysis_cache::cache_for(&app);
    if let Some(hit) = cache.get_video(&key) {
        return Ok(hit);
    }
    let flight_key = format!("v:{}", key);
    let _flight = cache.flight(&flight_key).await;
    if let Some(hit) = cache.get_video(&key) {
        return Ok(hit);
    }
    let app2 = app.clone();
    let url2 = url.clone();
    let result = tauri::async_runtime::spawn_blocking(move || analyze_video_blocking(&app2, &url2))
        .await
        .map_err(|e| e.to_string())??;
    if result.resolutions != ["Melhor".to_string()] {
        cache.put_video(&key, result.clone());
    }
    cache.forget_flight(&flight_key);
    Ok(result)
}

#[tauri::command]
async fn analyze_playlist(app: AppHandle, url: String) -> Result<PlaylistResult, String> {
    let key = analysis_cache::playlist_key(&url)
        .unwrap_or_else(|| analysis_cache::fallback_key(&url));
    let cache = analysis_cache::cache_for(&app);
    if let Some(hit) = cache.get_playlist(&key) {
        return Ok(hit);
    }
    let flight_key = format!("p:{}", key);
    let _flight = cache.flight(&flight_key).await;
    if let Some(hit) = cache.get_playlist(&key) {
        return Ok(hit);
    }
    let app2 = app.clone();
    let url2 = url.clone();
    let result = tauri::async_runtime::spawn_blocking(move || analyze_playlist_blocking(&app2, &url2))
        .await
        .map_err(|e| e.to_string())??;
    if !result.videos.is_empty() {
        cache.put_playlist(&key, result.clone());
    }
    cache.forget_flight(&flight_key);
    Ok(result)
}


#[tauri::command]
async fn start_download(
    app: AppHandle,
    task_id: String,
    url: String,
    path: String,
    filename: String,
    download_type: String,
    quality: String,
    container: Option<String>,
) -> Result<String, String> {
    let yt_dlp = get_bin_path(&app, "yt-dlp.exe");
    let ffmpeg = get_bin_path(&app, "ffmpeg.exe");
    let ffmpeg_dir = ffmpeg.parent().unwrap_or(Path::new(".")).to_string_lossy().to_string();
    let qjs = get_bin_path(&app, "qjs.exe");

    let task_id_clone = task_id.clone();
    let app_handle = app.clone();

    // Determine target format container
    let target_format = container
        .unwrap_or_else(|| {
            if download_type == "audio" { "mp3".to_string() } else { "mp4".to_string() }
        })
        .to_lowercase();

    // Sanitize destination filename to avoid illegal characters on Windows
    let safe_filename = filename
        .replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_")
        .trim()
        .to_string();
    let safe_filename = if safe_filename.is_empty() { "video".to_string() } else { safe_filename };

    tokio::task::spawn_blocking(move || {
        let re_percent = regex::Regex::new(r"(\d+(?:\.\d+)?)%").unwrap();
        let re_speed = regex::Regex::new(r"at\s+([\d\w\.\/]+)").unwrap();
        let re_eta = regex::Regex::new(r"ETA\s+([\d:]+)").unwrap();

        let out_dir = if path.trim().is_empty() {
            match std::env::var("USERPROFILE") {
                Ok(up) => format!("{}\\Downloads", up),
                Err(_) => ".".to_string(),
            }
        } else {
            path.trim_end_matches(['/', '\\']).to_string()
        };
        let _ = fs::create_dir_all(&out_dir);

        let mut last_tmp: Option<PathBuf> = None;
        let mut final_err = String::new();
        let mut succeeded = false;

        for attempt in 0..2usize {
            last_tmp = identity::prepare_cookie(&app_handle, &task_id_clone);
            let proxy = identity::next_proxy(&app_handle);

            let mut cmd = create_hidden_command(&yt_dlp);
            cmd.arg("--newline");
            cmd.arg("--no-mtime");
            cmd.arg("--windows-filenames");
            cmd.arg("--remote-components").arg("ejs:github");
            if qjs.exists() {
                cmd.arg("--js-runtimes").arg(format!("quickjs:{}", qjs.to_string_lossy()));
            } else {
                cmd.arg("--js-runtimes").arg("node");
            }
            if ffmpeg.exists() {
                cmd.arg("--ffmpeg-location").arg(&ffmpeg_dir);
            }
            cmd.arg("--socket-timeout").arg("30");
            cmd.arg("--retries").arg("10");
            cmd.arg("--fragment-retries").arg("10");
            cmd.arg("--sleep-requests").arg("1");
            if let Some(jar) = &last_tmp {
                cmd.arg("--cookies").arg(jar);
            }
            if let Some(p) = &proxy {
                cmd.arg("--proxy").arg(p);
            }

            let out_tmpl = format!("{}/{}.%(ext)s", out_dir, safe_filename);
            cmd.arg("-o").arg(&out_tmpl);

            if download_type == "audio" {
                cmd.arg("-x");
                cmd.arg("--audio-format").arg(&target_format);
                cmd.arg("--audio-quality").arg("0");
            } else {
                let digits: String = quality.chars().filter(|c| c.is_ascii_digit()).collect();
                if !digits.is_empty() && quality != "Melhor" {
                    let fmt = format!("bestvideo[height<={0}]+bestaudio/best[height<={0}]/best", digits);
                    cmd.arg("-f").arg(&fmt);
                } else {
                    cmd.arg("-f").arg("bestvideo+bestaudio/best");
                }
                if target_format == "mkv" || target_format == "webm" || target_format == "mp4" {
                    cmd.arg("--merge-output-format").arg(&target_format);
                } else {
                    cmd.arg("--recode-video").arg(&target_format);
                }
            }
            cmd.arg(&url);
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

            let mut mask_next = false;
            let args_disp: Vec<String> = cmd.get_args().map(|a| {
                let s = a.to_string_lossy().to_string();
                if mask_next {
                    mask_next = false;
                    return "****".to_string();
                }
                if s == "--proxy" { mask_next = true; }
                s
            }).collect();
            println!("[yt-dlp command] {}", args_disp.join(" "));
            let dl_log = log_file_path(&app_handle);
            append_log(&dl_log, &format!("[download {}] run: {}", task_id_clone, args_disp.join(" ")));

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    final_err = format!("Falha ao iniciar yt-dlp: {}", e);
                    eprintln!("[yt-dlp error] {}", final_err);
                    append_log(&dl_log, &format!("[download {}] {}", task_id_clone, final_err));
                    break;
                }
            };

            let stdout = child.stdout.take();
            let stderr = child.stderr.take();

            let mut stderr_lines: Vec<String> = Vec::new();
            let log_for_stderr = dl_log.clone();
            let task_for_log = task_id_clone.clone();
            let stderr_handle = if let Some(err_pipe) = stderr {
                Some(std::thread::spawn(move || {
                    let reader = BufReader::new(err_pipe);
                    let mut captured = Vec::new();
                    for line in reader.lines() {
                        if let Ok(l) = line {
                            eprintln!("[yt-dlp stderr] {}", l);
                            append_log(&log_for_stderr, &format!("[download {}] {}", task_for_log, l));
                            captured.push(l);
                        }
                    }
                    captured
                }))
            } else {
                None
            };

            if let Some(out_pipe) = stdout {
                let reader = BufReader::new(out_pipe);
                for line in reader.lines() {
                    if let Ok(l) = line {
                        println!("[yt-dlp stdout] {}", l);
                        if l.contains("[download]") {
                            let mut progress = 0.0;
                            if let Some(cap) = re_percent.captures(&l) {
                                if let Ok(p) = cap[1].parse::<f64>() {
                                    progress = p;
                                }
                            }
                            let speed = re_speed.captures(&l).map(|c| c[1].to_string()).unwrap_or_default();
                            let eta = re_eta.captures(&l).map(|c| c[1].to_string()).unwrap_or_default();

                            let _ = app_handle.emit("download-progress", DownloadProgressPayload {
                                task_id: task_id_clone.clone(),
                                status: "downloading".to_string(),
                                progress,
                                speed,
                                eta,
                                message: format!("Baixando: {}%", progress as i32),
                            });
                        } else if l.contains("[ExtractAudio]") || l.contains("[Merger]") || l.contains("[Fixup]") {
                            let _ = app_handle.emit("download-progress", DownloadProgressPayload {
                                task_id: task_id_clone.clone(),
                                status: "processing".to_string(),
                                progress: 100.0,
                                speed: "".to_string(),
                                eta: "".to_string(),
                                message: "Convertendo / mesclando áudio e vídeo...".to_string(),
                            });
                        }
                    }
                }
            }

            if let Some(handle) = stderr_handle {
                if let Ok(errs) = handle.join() {
                    stderr_lines = errs;
                }
            }

            let status = child.wait();
            match status {
                Ok(s) if s.success() => {
                    succeeded = true;
                    break;
                }
                _ => {
                    final_err = if stderr_lines.is_empty() {
                        "Processo do yt-dlp encerrou com erro".to_string()
                    } else {
                        stderr_lines.join("\n")
                    };
                    eprintln!("[yt-dlp error] Process exited with failure: {}", final_err);
                    if identity::is_block_error(&final_err) && attempt == 0 {
                        let _ = app_handle.emit("download-progress", DownloadProgressPayload {
                            task_id: task_id_clone.clone(),
                            status: "downloading".to_string(),
                            progress: 0.0,
                            speed: "".to_string(),
                            eta: "".to_string(),
                            message: "Rotacionando identidade de acesso e tentando novamente...".to_string(),
                        });
                        continue; // 2º ciclo cai em slot novo de jar + próximo proxy
                    }
                    break;
                }
            }
        }

        if let Some(tmp) = &last_tmp {
            let _ = fs::remove_file(tmp);
        }

        if succeeded {
            let history_file = get_app_dir(&app_handle).join("history.json");
            let mut history: Vec<HistoryItem> = if history_file.exists() {
                fs::read_to_string(&history_file)
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let now = chrono::Local::now().format("%d/%m/%Y %H:%M").to_string();
            let display_type = format!("{} ({})",
                if download_type == "audio" { "Áudio" } else { "Vídeo" },
                target_format.to_uppercase()
            );
            history.insert(0, HistoryItem {
                title: safe_filename,
                path: out_dir,
                date: now,
                r#type: display_type,
                size: serde_json::json!("N/A"),
            });
            history.truncate(100);
            let _ = fs::write(&history_file, serde_json::to_string_pretty(&history).unwrap_or_default());

            let _ = app_handle.emit("download-progress", DownloadProgressPayload {
                task_id: task_id_clone,
                status: "finished".to_string(),
                progress: 100.0,
                speed: "0".to_string(),
                eta: "0".to_string(),
                message: "Download concluído com sucesso!".to_string(),
            });
        } else {
            let _ = app_handle.emit("download-progress", DownloadProgressPayload {
                task_id: task_id_clone,
                status: "error".to_string(),
                progress: 0.0,
                speed: "".to_string(),
                eta: "".to_string(),
                message: if final_err.is_empty() { "Processo do yt-dlp encerrou com erro".to_string() } else { final_err },
            });
        }
    });

    Ok(task_id)
}

pub fn load_settings_sync(app: &AppHandle) -> Settings {
    let settings_file = get_app_dir(app).join("settings.json");
    if settings_file.exists() {
        if let Ok(content) = fs::read_to_string(&settings_file) {
            if let Ok(s) = serde_json::from_str::<Settings>(&content) {
                return s;
            }
        }
    }
    let default_downloads = match std::env::var("USERPROFILE") {
        Ok(up) => format!("{}\\Downloads", up),
        Err(_) => "C:\\Downloads".to_string(),
    };
    Settings { paths: vec![default_downloads], proxies: vec![] }
}

#[tauri::command]
async fn get_settings(app: AppHandle) -> Result<Settings, String> {
    let settings = load_settings_sync(&app);
    let settings_file = get_app_dir(&app).join("settings.json");
    if !settings_file.exists() {
        let _ = fs::write(&settings_file, serde_json::to_string_pretty(&settings).unwrap_or_default());
    }
    Ok(settings)
}

#[tauri::command]
async fn save_setting_proxies(app: AppHandle, proxies: Vec<String>) -> Result<Settings, String> {
    let mut settings = load_settings_sync(&app);
    settings.proxies = proxies
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    let settings_file = get_app_dir(&app).join("settings.json");
    fs::write(&settings_file, serde_json::to_string_pretty(&settings).unwrap_or_default())
        .map_err(|e| format!("Falha ao salvar proxies: {}", e))?;
    Ok(settings)
}

#[tauri::command]
async fn save_setting_path(app: AppHandle, path: String) -> Result<Settings, String> {
    let mut settings = get_settings(app.clone()).await.unwrap_or(Settings { paths: vec![], proxies: vec![] });
    if !path.is_empty() && !settings.paths.contains(&path) {
        settings.paths.insert(0, path);
        settings.paths.truncate(10);
        let settings_file = get_app_dir(&app).join("settings.json");
        let _ = fs::write(&settings_file, serde_json::to_string_pretty(&settings).unwrap_or_default());
    }
    Ok(settings)
}

#[tauri::command]
async fn choose_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |folder| {
        let _ = tx.send(folder.map(|p| p.to_string()));
    });
    rx.await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_history(app: AppHandle) -> Result<Vec<HistoryItem>, String> {
    let history_file = get_app_dir(&app).join("history.json");
    if history_file.exists() {
        if let Ok(content) = fs::read_to_string(&history_file) {
            if let Ok(items) = serde_json::from_str::<Vec<HistoryItem>>(&content) {
                return Ok(items);
            }
        }
    }
    Ok(vec![])
}

#[tauri::command]
async fn open_folder(path: String) -> Result<(), String> {
    if Path::new(&path).exists() {
        create_hidden_command("explorer")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    } else {
        Err("Path does not exist".to_string())
    }
}

pub mod analysis_cache;
pub mod identity;
pub mod updater;

#[cfg(test)]
mod proc_timeout_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn cmd(script: &str) -> Command {
        let mut c = create_hidden_command("cmd.exe");
        c.arg("/c").arg(script);
        c
    }

    #[test]
    fn captura_stdout_de_comando_rapido() {
        let out = run_command_capture(cmd("echo ola"), Duration::from_secs(20), "teste", None).unwrap();
        assert!(out.success, "stderr: {}", out.stderr);
        assert!(!out.timed_out);
        assert!(out.stdout.contains("ola"));
    }

    #[test]
    fn comando_travado_e_morto_no_teto() {
        let start = Instant::now();
        let out = run_command_capture(
            cmd("ping -n 30 127.0.0.1"),
            Duration::from_secs(2),
            "teste-lento",
            None,
        )
        .unwrap();
        assert!(out.timed_out, "deveria marcar timeout");
        assert!(!out.success);
        assert!(start.elapsed() < Duration::from_secs(15), "watchdog nao matou o processo");
    }

    #[test]
    fn grava_comando_no_arquivo_de_log() {
        let path = std::env::temp_dir().join(format!("ytdl-log-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let _ = run_command_capture(cmd("echo logado"), Duration::from_secs(20), "label-x", Some(&path)).unwrap();
        let txt = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(txt.contains("label-x"), "log sem o label: {txt}");
        assert!(txt.contains("echo logado"), "log sem a linha de comando: {txt}");
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod analyze_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn lean_video_nao_tem_js_nem_sleep() {
        let a = analyze_args("https://youtu.be/x", AnalyzeMode::LeanVideo, None, None, None);
        assert!(a.iter().all(|s| s != "--js-runtimes" && s != "--remote-components" && s != "--sleep-requests"));
        assert_eq!(a[a.iter().position(|s| s == "--retries").unwrap() + 1], "2");
        assert_eq!(a[a.iter().position(|s| s == "--socket-timeout").unwrap() + 1], "10");
        assert_eq!(a.last().unwrap(), "https://youtu.be/x");
        let b = analyze_args("https://youtu.be/x", AnalyzeMode::LeanVideo, None, None, Some("http://p:1"));
        assert_eq!(b[b.iter().position(|s| s == "--proxy").unwrap() + 1], "http://p:1");
    }

    #[test]
    fn full_video_tem_node_e_quickjs() {
        let a = analyze_args("u", AnalyzeMode::FullVideo, Some(Path::new("qjs.exe")), Some(Path::new("jar.txt")), Some("http://p:1"));
        assert!(a.iter().any(|s| s == "--js-runtimes"));
        assert!(a.iter().any(|s| s == "quickjs:qjs.exe"));
        assert!(a.iter().any(|s| s == "jar.txt"));
        assert!(a.iter().any(|s| s == "http://p:1"));
        assert!(a.iter().all(|s| s != "--sleep-requests"));
    }

    #[test]
    fn lean_playlist_e_flat_e_retry_tem_cookie_proxy() {
        let a = analyze_args("u", AnalyzeMode::LeanPlaylist, None, None, None);
        assert_eq!(a[0], "--flat-playlist");
        assert!(a.iter().all(|s| s != "--js-runtimes" && s != "--cookies"));
        let a2 = analyze_args("u", AnalyzeMode::LeanPlaylist, None, None, Some("http://p:1"));
        assert_eq!(a2[a2.iter().position(|s| s == "--proxy").unwrap() + 1], "http://p:1");
        let b = analyze_args("u", AnalyzeMode::PlaylistRetry, None, Some(Path::new("jar.txt")), Some("http://p:1"));
        assert_eq!(b[0], "--flat-playlist");
        assert!(b.iter().any(|s| s == "jar.txt"));
        assert!(b.iter().any(|s| s == "http://p:1"));
        assert!(b.iter().all(|s| s != "--js-runtimes"));
    }

    #[test]
    fn parse_video_extraia_alturas_ordenadas() {
        let json = r#"{"title":"T","thumbnail":"th","uploader":"U","duration":125,"formats":[
            {"vcodec":"avc1","ext":"mp4","height":720},
            {"vcodec":"avc1","ext":"mp4","height":1080},
            {"vcodec":"none","ext":"m4a","height":720},
            {"vcodec":"avc1","ext":"mhtml","height":720},
            {"vcodec":"vp9","ext":"webm","height":1080},
            {"vcodec":"avc1","ext":"mp4","height":144}]}"#;
        let r = parse_video_json(json).unwrap();
        assert_eq!(r.title, "T");
        assert_eq!(r.duration.as_deref(), Some("02:05"));
        assert_eq!(r.resolutions, vec!["1080".to_string(), "720".to_string(), "144".to_string()]);
        assert!(!needs_fallback(&r));
    }

    #[test]
    fn parse_video_sem_formatos_cai_para_melhor_e_precisa_fallback() {
        let r = parse_video_json(r#"{"title":"T","formats":[]}"#).unwrap();
        assert_eq!(r.resolutions, vec!["Melhor".to_string()]);
        assert!(needs_fallback(&r));
    }

    #[test]
    fn baixa_resolucao_unica_precisa_fallback() {
        let r = parse_video_json(r#"{"title":"T","formats":[{"vcodec":"avc1","ext":"mp4","height":360}]}"#).unwrap();
        assert_eq!(r.resolutions, vec!["360".to_string()]);
        assert!(needs_fallback(&r));
    }

    #[test]
    fn parse_playlist_le_so_linhas_validas() {
        let s = "{\"playlist_title\":\"PL\",\"title\":\"A\",\"url\":\"https://youtu.be/a\"}\n\nlixo\n{\"title\":\"B\",\"webpage_url\":\"https://youtu.be/b\"}\n{\"title\":\"C\"}\n";
        let r = parse_playlist_stdout(s);
        assert_eq!(r.title, "PL");
        assert_eq!(r.videos.len(), 2);
        assert_eq!(r.videos[1].url, "https://youtu.be/b");
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .invoke_handler(tauri::generate_handler![
            analyze_video,
            analyze_playlist,
            start_download,
            get_settings,
            save_setting_path,
            save_setting_proxies,
            choose_folder,
            get_history,
            open_folder,
            updater::check_for_updates,
            updater::install_update
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
