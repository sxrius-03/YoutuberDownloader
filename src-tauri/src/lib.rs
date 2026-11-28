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

#[tauri::command]
async fn analyze_video(app: AppHandle, url: String) -> Result<AnalysisResult, String> {
    let yt_dlp = get_bin_path(&app, "yt-dlp.exe");
    let qjs = get_bin_path(&app, "qjs.exe");
    println!("[analyze_video] Using yt-dlp binary at: {:?}", yt_dlp);

    let mut cmd = create_hidden_command(&yt_dlp);
    cmd.args(&["--dump-json", "--no-playlist"]);
    cmd.arg("--remote-components").arg("ejs:github");
    if qjs.exists() {
        cmd.arg("--js-runtimes").arg(format!("quickjs:{}", qjs.to_string_lossy()));
    } else {
        cmd.arg("--js-runtimes").arg("node");
    }
    cmd.arg("--socket-timeout").arg("20");
    cmd.arg("--retries").arg("2");
    let cookies = identity::prepare_cookie(&app, "analyze");
    if let Some(jar) = &cookies {
        cmd.arg("--cookies").arg(jar);
    }
    let proxy = identity::next_proxy(&app);
    if let Some(proxy) = &proxy {
        cmd.arg("--proxy").arg(proxy);
    }
    cmd.arg("--sleep-requests").arg("1");
    cmd.arg(&url);

    let log = log_file_path(&app);
    append_log(&log, &format!(
        "[analyze_video] yt-dlp={} ({} bytes) qjs={} (existe={}) cookies={} proxy={}",
        yt_dlp.display(),
        fs::metadata(&yt_dlp).map(|m| m.len()).unwrap_or(0),
        qjs.display(),
        qjs.exists(),
        cookies.is_some(),
        proxy.is_some()
    ));
    let out = run_command_capture(cmd, ANALYZE_TIMEOUT, "analyze_video", Some(&log))?;
    if out.timed_out {
        let probe = create_hidden_command(&yt_dlp).arg("--version").output();
        let probe_txt = match probe {
            Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
            Err(e) => format!("yt-dlp nao iniciou: {e}"),
        };
        append_log(&log, &format!("[analyze_video] apos timeout, probe --version: {probe_txt}"));
        return Err(format!(
            "Tempo esgotado ({}s) ao analisar o vídeo. Verifique conexão/proxy. Log: {}",
            ANALYZE_TIMEOUT.as_secs(),
            log.display()
        ));
    }

    if !out.success {
        eprintln!("[analyze_video error] {}", out.stderr);
        return Err(format!("Erro no yt-dlp: {}", out.stderr.trim()));
    }

    let json_str = out.stdout;
    let val: serde_json::Value = serde_json::from_str(&json_str).map_err(|e| e.to_string())?;

    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("video").to_string();
    let thumbnail = val.get("thumbnail").and_then(|v| v.as_str()).map(|s| s.to_string());
    let uploader = val.get("uploader").or_else(|| val.get("channel")).and_then(|v| v.as_str()).map(|s| s.to_string());
    let duration = val.get("duration").and_then(|v| v.as_i64()).map(|d| {
        let mins = d / 60;
        let secs = d % 60;
        format!("{:02}:{:02}", mins, secs)
    });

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

    resolutions.sort_by(|a, b| b.parse::<i32>().unwrap_or(0).cmp(&a.parse::<i32>().unwrap_or(0)));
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

#[tauri::command]
async fn analyze_playlist(app: AppHandle, url: String) -> Result<PlaylistResult, String> {
    let yt_dlp = get_bin_path(&app, "yt-dlp.exe");
    let qjs = get_bin_path(&app, "qjs.exe");
    println!("[analyze_playlist] Using yt-dlp binary at: {:?}", yt_dlp);

    let mut cmd = create_hidden_command(&yt_dlp);
    cmd.args(&["--flat-playlist", "--dump-json"]);
    cmd.arg("--remote-components").arg("ejs:github");
    if qjs.exists() {
        cmd.arg("--js-runtimes").arg(format!("quickjs:{}", qjs.to_string_lossy()));
    } else {
        cmd.arg("--js-runtimes").arg("node");
    }
    cmd.arg("--socket-timeout").arg("20");
    cmd.arg("--retries").arg("2");
    let cookies = identity::prepare_cookie(&app, "analyze");
    if let Some(jar) = &cookies {
        cmd.arg("--cookies").arg(jar);
    }
    let proxy = identity::next_proxy(&app);
    if let Some(proxy) = &proxy {
        cmd.arg("--proxy").arg(proxy);
    }
    cmd.arg("--sleep-requests").arg("1");
    cmd.arg(&url);

    let log = log_file_path(&app);
    append_log(&log, &format!(
        "[analyze_playlist] yt-dlp={} ({} bytes) qjs={} (existe={}) cookies={} proxy={}",
        yt_dlp.display(),
        fs::metadata(&yt_dlp).map(|m| m.len()).unwrap_or(0),
        qjs.display(),
        qjs.exists(),
        cookies.is_some(),
        proxy.is_some()
    ));
    let out = run_command_capture(cmd, ANALYZE_TIMEOUT, "analyze_playlist", Some(&log))?;
    if out.timed_out {
        let probe = create_hidden_command(&yt_dlp).arg("--version").output();
        let probe_txt = match probe {
            Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
            Err(e) => format!("yt-dlp nao iniciou: {e}"),
        };
        append_log(&log, &format!("[analyze_playlist] apos timeout, probe --version: {probe_txt}"));
        return Err(format!(
            "Tempo esgotado ({}s) ao analisar a playlist. Verifique conexão/proxy. Log: {}",
            ANALYZE_TIMEOUT.as_secs(),
            log.display()
        ));
    }

    if !out.success {
        eprintln!("[analyze_playlist error] {}", out.stderr);
        return Err(format!("Erro ao analisar playlist: {}", out.stderr.trim()));
    }

    let stdout_str = out.stdout;
    let mut videos = Vec::new();
    let mut playlist_title = "Playlist".to_string();

    for line in stdout_str.lines() {
        if line.trim().is_empty() { continue; }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(pt) = val.get("playlist_title").and_then(|v| v.as_str()) {
                playlist_title = pt.to_string();
            }
            let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("Vídeo").to_string();
            let video_url = val.get("url").or_else(|| val.get("webpage_url"))
                .and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !video_url.is_empty() {
                videos.push(PlaylistVideo { title, url: video_url });
            }
        }
    }

    Ok(PlaylistResult {
        title: playlist_title,
        videos,
    })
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
