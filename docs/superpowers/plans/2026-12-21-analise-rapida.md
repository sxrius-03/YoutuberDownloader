# Análise Rápida (100x percebido) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Reduzir a latência de `analyze_video`/`analyze_playlist` de >120s (caminho atual medido, solver JS quebrado) / ~3.3s (frio enxuto) para ~3–5s no frio e <0.5s percebido quando o prefetch concluiu antes do clique ou há entrada de cache, mantendo o caminho de download byte-idêntico. (Sem promessa de “0ms”: clique antes do prefetch terminar paga o tempo frio restante.)

**Architecture:** Três alavancas independentes, nesta ordem: (T0) args enxutos só na análise (sem JS solver, sem sleep, retries/timeout curtos, timeout de processo) com fallback único e condicional para o caminho completo quando o metadado vier incompleto, executados via `spawn_blocking`; (T1) cache memória+disco com TTL, single-flight por chave e chave-reserva por hash p/ URLs sem ID reconhecível; (prefetch) frontend dispara a análise ao colar/digitar URL válida completa (host YouTube + ID de 11 chars), então o clique encontra o resultado pronto ou em voo. Nenhuma dependência nova; `start_download` não muda.

**Tech Stack:** Rust (Tauri v2, tokio, serde_json; `reqwest` já é dependência mas não será usada neste plano), React 19 + TypeScript (Vite 8), binário bundlado `bin/yt-dlp.exe` 2026.08.19.

**Spec:** Auditoria spike de 2026-12-21 (relatório em chat da sessão) + medições `yd-probe2`, revisada por 2 subagentes em 2026-12-21 (R1 goal-backward REJECT c/ 3 blockers; R2 técnico FIXES-NEEDED c/ 1 blocker — todos incorporados abaixo). Números que fundamentam o plano:

| Medição (máquina do dev, binário bundlado) | Resultado |
|---|---|
| `yt-dlp --version` (startup do processo congelado) | 1.09s / 1.24s |
| Vídeo com args atuais de `analyze_video` | >120s (cap; 1ª sonda morta aos 790s c/ 0B). Stderr: solver Node `TypeError: a.addOnDisposeCallback is not a function` → fallback QuickJS “solve very slowly” |
| Vídeo lean (`--dump-json --no-playlist --no-warnings --socket-timeout 10 --retries 1`, sem JS/sleep/cookies; plano usa `--retries 2`) | **3.25s**, 660KB, metadados completos (alturas 2160…27) |
| Vídeo lean + `--js-runtimes quickjs:` | >120s (timeout) |
| Playlist lean `--flat-playlist --dump-json` (2 itens) | 2.18s |
| Geração de jar de identidade (2× curl, `identity.rs`) | 0.73s |
| RTT HTTPS p/ youtube.com (curl) | 0.22–0.45s |

## Global Constraints

- Binário **somente** o bundlado `bin/yt-dlp.exe` via `get_bin_path`/`create_hidden_command` (nunca PATH). `CREATE_NO_WINDOW` preservado.
- Sem cookies de conta: reutilizar apenas o jar anônimo existente (`identity::prepare_cookie`); nunca entregar o master do pool ao yt-dlp (cópia temp por tarefa, `identity.rs:160-186`).
- **Nenhuma dependência nova** (nem Cargo, nem npm). `reqwest`/`tokio`/`regex` já existem em `src-tauri/Cargo.toml`. Frontend não tem test runner (scripts: `dev/build/lint/preview`) — extratores TS são validados por build + checklist manual (Task 5), sem adicionar runner.
- `start_download` e o caminho JS completo (download precisa decifrar URL) permanecem **sem alteração de comportamento**.
- Comando `async` nunca chama `cmd.output()` direto: sempre `tauri::async_runtime::spawn_blocking` (lição `docs/licoes-gerais/tauri-e-apps-desktop.md` — comando síncrono roda na main thread).
- Processo yt-dlp sempre com **timeout de parede** (`run_yt_dlp`): socket-timeout não limita solver JS girando.
- Trabalho em branch própria `feat/analise-rapida` **a partir de `main`** (nunca de outra frente); commits pathspec-only no formato `tipo(escopo): imperativo`, minúsculo.
- Saída de erro ao usuário continua `String(err)` no frontend (nunca `err?.message` sozinho em `Result<T,String>`); erro com stderr vazio ganha mensagem fallback no backend (nunca `Err("")`).
- Fora de escopo: cliente Innertube direto via `reqwest` (400 `Precondition check failed` na sonda; spike futuro), download de playlist em lote/paralelo, `updater.rs`, bump de versão.

---

## File Structure

- `src-tauri/src/lib.rs` — modificar: extrair parsers puros, construtor de args e runner com timeout; `analyze_video`/`analyze_playlist` viram wrapper fino (chave → cache → flight → `spawn_blocking` → put condicional); declarar `pub mod analysis_cache;`.
- `src-tauri/src/analysis_cache.rs` — criar: extração de chave (host YouTube + ID de 11 chars; `list=` ≥10), chave-reserva `fallback_key` (hash da URL), cache memória+disco com TTL, prune/cap, escrita atômica, single-flight com evicção, singleton via `OnceLock`. Testes unitários no próprio arquivo.
- `src-tauri/src/identity.rs` — sem mudança de API; apenas passa a ser chamado com `task_id` único no fallback/retry (evita a race do nome fixo `temp_cookie_analyze.txt`, comentário em `identity.rs:178-180`) e o caller deleta a cópia temp ao fim.
- `frontend/src/api/bridge.ts` — modificar: adicionar extratores puros `youtubeVideoId`/`youtubePlaylistId` (host + ID completo; espelham as chaves do backend).
- `frontend/src/components/SingleDownload.tsx` — modificar: `runAnalyze(target)` único definido **antes** de paste/effect, refs (`urlRef`, `inflightRef`, `timerRef`) p/ stale-check e dedupe, debounce 600ms ao digitar URL válida completa, Colar imediato, estado `analyzedFor`, botão X limpa `analyzedFor`.
- `frontend/src/components/PlaylistDownload.tsx` — modificar: idem para playlist (`list=`); X também limpa `finished`/`logs`.
- `scripts/measure-analyze.ps1` — criar (Task 5): probe de latência do yt-dlp lean (piso frio, várias categorias de URL) versionado p/ regressão manual; saída em `$env:TEMP` (nunca path hardcoded da máquina).

---

### Task 0: Branch da frente (a partir de main)

**Files:**
- Nenhum arquivo de código.

- [ ] **Step 1: Branch a partir de `main` (não da branch atual de outra frente)**

```powershell
git switch main
git switch -c feat/analise-rapida
git branch --show-current   # esperado: feat/analise-rapida
git status --short          # esperado: apenas este plano como untracked (se ainda não commitado)
```

---

### Task 1: Análise enxuta (T0) — parsers puros, args lean, runner c/ timeout, fallback condicional, spawn_blocking

**Files:**
- Modify: `src-tauri/src/lib.rs` (substituir integralmente `analyze_video` linhas **127-206** e `analyze_playlist` linhas **208-265**, incluindo os atributos `#[tauri::command]`; inserir helpers antes da linha 127)
- Test: testes unitários dentro de `lib.rs` (`#[cfg(test)] mod analyze_tests`)

**Interfaces:**
- Consumes: `create_hidden_command` (`lib.rs:14`), `get_bin_path` (`lib.rs:87`), `identity::{prepare_cookie, next_proxy, is_block_error}` (`identity.rs:163,189,36`), structs `AnalysisResult`/`PlaylistResult`/`PlaylistVideo` (`lib.rs:21-42`).
- Produces (assinaturas exatas usadas pelas Tasks 2–3):
  - `enum AnalyzeMode { LeanVideo, LeanPlaylist, FullVideo, PlaylistRetry }`
  - `fn analyze_args(url: &str, mode: AnalyzeMode, qjs: Option<&Path>, cookie: Option<&Path>, proxy: Option<&str>) -> Vec<String>`
  - `fn run_yt_dlp(bin: &Path, args: &[String], timeout: std::time::Duration) -> Result<String, String>`
  - `fn parse_video_json(json: &str) -> Result<AnalysisResult, String>`
  - `fn parse_playlist_stdout(stdout: &str) -> PlaylistResult`
  - `fn needs_fallback(r: &AnalysisResult) -> bool`
  - `fn unique_task_id(prefix: &str) -> String`
  - `fn analyze_video_blocking(app: &AppHandle, url: &str) -> Result<AnalysisResult, String>`
  - `fn analyze_playlist_blocking(app: &AppHandle, url: &str) -> Result<PlaylistResult, String>`

Timeouts de processo (parede): lean vídeo 60s, fallback vídeo 180s, lean playlist 120s, retry playlist 180s.

- [ ] **Step 1: Escrever os testes que falham (args + parsers + heurística)**

Adicionar ao fim de `lib.rs` (antes de `pub fn run()`):

```rust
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
```

- [ ] **Step 2: Rodar e confirmar a falha**

Run: `cargo test --manifest-path src-tauri/Cargo.toml analyze_tests`
Expected: FAIL — `cannot find function 'analyze_args'` (e similares).

- [ ] **Step 3: Inserir helpers + parsers em `lib.rs` (logo antes da linha 127)**

```rust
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
        AnalyzeMode::LeanVideo => push(&mut a, &["--dump-json", "--no-playlist", "--no-warnings", "--socket-timeout", "10", "--retries", "2"]),
        AnalyzeMode::LeanPlaylist => push(&mut a, &["--flat-playlist", "--dump-json", "--no-warnings", "--socket-timeout", "10", "--retries", "2"]),
        AnalyzeMode::FullVideo => {
            push(&mut a, &["--dump-json", "--no-playlist", "--no-warnings", "--remote-components", "ejs:github", "--js-runtimes", "node"]);
            if let Some(q) = qjs {
                a.push("--js-runtimes".to_string());
                a.push(format!("quickjs:{}", q.to_string_lossy()));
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

fn run_yt_dlp(bin: &Path, args: &[String], timeout: std::time::Duration) -> Result<String, String> {
    use std::io::{BufRead, BufReader, Read};
    use std::time::Instant;
    let mut child = create_hidden_command(bin)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Falha ao executar yt-dlp: {}", e))?;
    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();
    let out_handle = out_pipe.map(|p| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(p).read_to_string(&mut s);
            s
        })
    });
    let err_handle = err_pipe.map(|p| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(p).read_to_string(&mut s);
            s
        })
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => {
                let stdout = out_handle.and_then(|h| h.join().ok()).unwrap_or_default();
                let stderr = err_handle.and_then(|h| h.join().ok()).unwrap_or_default();
                if status.success() {
                    return Ok(stdout);
                }
                let msg = stderr.trim().to_string();
                return Err(if msg.is_empty() {
                    format!("yt-dlp encerrou sem saída de erro (exit {:?})", status.code())
                } else {
                    msg
                });
            }
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("yt-dlp excedeu {}s (timeout)", timeout.as_secs()));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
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
    let lean_args = analyze_args(url, AnalyzeMode::LeanVideo, None, None, None);
    let mut lean_err = String::new();
    match run_yt_dlp(&yt_dlp, &lean_args, Duration::from_secs(60)) {
        Ok(stdout) => match parse_video_json(&stdout) {
            Ok(r) if !needs_fallback(&r) => return Ok(r),
            Ok(_) => lean_err = "lean retornou metadado incompleto".to_string(),
            Err(e) => lean_err = e,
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
    let proxy = identity::next_proxy(app);
    let full_args = analyze_args(
        url,
        AnalyzeMode::FullVideo,
        if qjs.exists() { Some(qjs.as_path()) } else { None },
        cookies.as_deref(),
        proxy.as_deref(),
    );
    let res = run_yt_dlp(&yt_dlp, &full_args, Duration::from_secs(180))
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
    let lean_args = analyze_args(url, AnalyzeMode::LeanPlaylist, None, None, None);
    let mut lean_err = String::new();
    match run_yt_dlp(&yt_dlp, &lean_args, Duration::from_secs(120)) {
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
    let proxy = identity::next_proxy(app);
    let retry_args = analyze_args(url, AnalyzeMode::PlaylistRetry, None, cookies.as_deref(), proxy.as_deref());
    let res = run_yt_dlp(&yt_dlp, &retry_args, Duration::from_secs(180))
        .map(|s| parse_playlist_stdout(&s))
        .map_err(|e| format!("Erro ao analisar playlist: {} (lean: {})", e, lean_err));
    if let Some(j) = &cookies {
        let _ = fs::remove_file(j);
    }
    res
}
```

- [ ] **Step 4: Trocar os comandos por wrappers `spawn_blocking`** (substituir linhas 127-206 e 208-265 **incluindo** os atributos):

```rust
#[tauri::command]
async fn analyze_video(app: AppHandle, url: String) -> Result<AnalysisResult, String> {
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || analyze_video_blocking(&app2, &url))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn analyze_playlist(app: AppHandle, url: String) -> Result<PlaylistResult, String> {
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || analyze_playlist_blocking(&app2, &url))
        .await
        .map_err(|e| e.to_string())?
}
```

- [ ] **Step 5: Rodar testes**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: PASS — 21 existentes (7 `identity` + 14 `updater`) + 7 novos `analyze_tests` = 28.

- [ ] **Step 6: Commit**

```powershell
git add src-tauri/src/lib.rs
git commit -m "perf(analise): usa args lean com fallback condicional e timeout de processo"
```

---

### Task 2: Cache de análise (T1) — módulo + testes

**Files:**
- Create: `src-tauri/src/analysis_cache.rs`
- Modify: `src-tauri/src/lib.rs` (adicionar `pub mod analysis_cache;` junto de `pub mod identity;`, linha 623)

**Interfaces:**
- Consumes: `crate::{AnalysisResult, PlaylistResult}` (`lib.rs:21-42`), `crate::get_app_dir` (`lib.rs:70`).
- Produces:
  - `pub const VIDEO_TTL_SECS: u64 = 3600; pub const PLAYLIST_TTL_SECS: u64 = 300;`
  - `pub fn video_key(url: &str) -> Option<String>` — exige host YouTube e ID de **exatamente 11 chars** `[A-Za-z0-9_-]`
  - `pub fn playlist_key(url: &str) -> Option<String>` — exige host YouTube e `list=` com ≥10 chars `[A-Za-z0-9_-]`
  - `pub fn fallback_key(url: &str) -> String` — `u:<hash>` determinístico da URL trimada (URLs sem chave continuam cacheáveis; nunca rejeitar antes do yt-dlp)
  - `pub struct AnalysisCache` com `new(file: Option<PathBuf>)`, `get_video`, `put_video`, `get_playlist`, `put_playlist`, `pub async fn flight(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()>`, `pub fn forget_flight(&self, key: &str)`
  - `pub fn cache_for(app: &tauri::AppHandle) -> &'static AnalysisCache`
- Regras do cache: escrita atômica (tmp + rename); `put_*` poda expirados e limita 200 vídeos / 50 playlists (expulsa o mais antigo); disco corrompido → default vazio.

- [ ] **Step 1: Criar `analysis_cache.rs` com testes**

```rust
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex as AsyncMutex;

pub const VIDEO_TTL_SECS: u64 = 3600;
pub const PLAYLIST_TTL_SECS: u64 = 300;
const MAX_VIDEOS: usize = 200;
const MAX_PLAYLISTS: usize = 50;

#[derive(Serialize, Deserialize, Clone)]
struct Entry<T> {
    value: T,
    saved_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct DiskCache {
    videos: HashMap<String, Entry<crate::AnalysisResult>>,
    playlists: HashMap<String, Entry<crate::PlaylistResult>>,
}

pub struct AnalysisCache {
    file: Option<PathBuf>,
    disk: Mutex<DiskCache>,
    flights: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn fresh<T>(e: &Entry<T>, ttl: u64) -> bool {
    now_secs().saturating_sub(e.saved_at) <= ttl
}

fn has_yt_host(u: &str) -> bool {
    let l = u.to_lowercase();
    l.contains("youtube.com/") || l.contains("youtu.be/")
}

fn valid_video_id(s: &str) -> bool {
    s.len() == 11 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn query_param(url: &str, name: &str) -> Option<String> {
    let q = url.splitn(2, '?').nth(1)?;
    let q = q.split('#').next()?;
    for pair in q.split('&') {
        let mut it = pair.splitn(2, '=');
        if it.next() == Some(name) {
            return it.next().filter(|s| !s.is_empty()).map(str::to_string);
        }
    }
    None
}

pub fn video_key(url: &str) -> Option<String> {
    let u = url.trim();
    if !has_yt_host(u) {
        return None;
    }
    if let Some(v) = query_param(u, "v") {
        return if valid_video_id(&v) { Some(v) } else { None };
    }
    for p in ["youtu.be/", "/shorts/", "/live/", "/embed/"] {
        if let Some(i) = u.find(p) {
            let rest = &u[i + p.len()..];
            let id: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if valid_video_id(&id) {
                return Some(id);
            }
        }
    }
    None
}

pub fn playlist_key(url: &str) -> Option<String> {
    let u = url.trim();
    if !has_yt_host(u) {
        return None;
    }
    let id = query_param(u, "list")?;
    if id.len() >= 10 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Some(id)
    } else {
        None
    }
}

pub fn fallback_key(url: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.trim().hash(&mut h);
    format!("u:{:x}", h.finish())
}

fn prune<T>(map: &mut HashMap<String, Entry<T>>, ttl: u64, cap: usize) {
    map.retain(|_, e| fresh(e, ttl));
    while map.len() > cap {
        let oldest = map
            .iter()
            .min_by_key(|(_, e)| e.saved_at)
            .map(|(k, _)| k.clone());
        match oldest {
            Some(k) => {
                map.remove(&k);
            }
            None => break,
        }
    }
}

impl AnalysisCache {
    pub fn new(file: Option<PathBuf>) -> Self {
        let mut disk = DiskCache::default();
        if let Some(f) = &file {
            if let Ok(s) = fs::read_to_string(f) {
                if let Ok(d) = serde_json::from_str::<DiskCache>(&s) {
                    disk = d;
                }
            }
        }
        AnalysisCache { file, disk: Mutex::new(disk), flights: Mutex::new(HashMap::new()) }
    }

    pub fn get_video(&self, key: &str) -> Option<crate::AnalysisResult> {
        let mut d = self.disk.lock().ok()?;
        match d.videos.get(key) {
            Some(e) if fresh(e, VIDEO_TTL_SECS) => Some(e.value.clone()),
            Some(_) => {
                d.videos.remove(key);
                None
            }
            None => None,
        }
    }

    pub fn put_video(&self, key: &str, v: crate::AnalysisResult) {
        {
            let mut d = self.disk.lock().unwrap();
            prune(&mut d.videos, VIDEO_TTL_SECS, MAX_VIDEOS);
            d.videos.insert(key.to_string(), Entry { value: v, saved_at: now_secs() });
        }
        self.save();
    }

    pub fn get_playlist(&self, key: &str) -> Option<crate::PlaylistResult> {
        let mut d = self.disk.lock().ok()?;
        match d.playlists.get(key) {
            Some(e) if fresh(e, PLAYLIST_TTL_SECS) => Some(e.value.clone()),
            Some(_) => {
                d.playlists.remove(key);
                None
            }
            None => None,
        }
    }

    pub fn put_playlist(&self, key: &str, v: crate::PlaylistResult) {
        {
            let mut d = self.disk.lock().unwrap();
            prune(&mut d.playlists, PLAYLIST_TTL_SECS, MAX_PLAYLISTS);
            d.playlists.insert(key.to_string(), Entry { value: v, saved_at: now_secs() });
        }
        self.save();
    }

    fn save(&self) {
        let Some(f) = &self.file else { return };
        let data = {
            let d = self.disk.lock().unwrap();
            serde_json::to_string_pretty(&*d).unwrap_or_default()
        };
        let tmp = f.with_extension("tmp");
        if fs::write(&tmp, data).is_ok() {
            let _ = fs::rename(&tmp, f);
        }
    }

    pub async fn flight(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let arc = {
            let mut m = self.flights.lock().unwrap();
            m.entry(key.to_string())
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        };
        arc.lock_owned().await
    }

    pub fn forget_flight(&self, key: &str) {
        if let Ok(mut m) = self.flights.lock() {
            m.remove(key);
        }
    }
}

static CACHE: OnceLock<AnalysisCache> = OnceLock::new();

pub fn cache_for(app: &tauri::AppHandle) -> &'static AnalysisCache {
    CACHE.get_or_init(|| AnalysisCache::new(Some(crate::get_app_dir(app).join("analysis-cache.json"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AnalysisResult, PlaylistResult};
    use std::sync::Arc;
    use std::time::Duration;

    fn fake_video(title: &str) -> AnalysisResult {
        AnalysisResult {
            title: title.to_string(),
            resolutions: vec!["720".to_string()],
            opts: serde_json::json!({}),
            strategy: "Direct".to_string(),
            thumbnail: None,
            duration: None,
            uploader: None,
        }
    }

    #[test]
    fn video_key_formas_conhecidas() {
        assert_eq!(video_key("https://www.youtube.com/watch?v=dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_key("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDx&si=1").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_key("https://youtu.be/dQw4w9WgXcQ?si=abc").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_key("https://www.youtube.com/shorts/dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_key("https://www.youtube.com/live/dQw4w9WgXcQ?feature=share").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_key("https://www.youtube.com/playlist?list=PLabc"), None);
        assert_eq!(video_key("não é url"), None);
    }

    #[test]
    fn video_key_rejeita_host_errado_e_id_incompleto() {
        assert_eq!(video_key("https://example.com/watch?v=dQw4w9WgXcQ"), None);
        assert_eq!(video_key("https://youtu.be/dQw4"), None);
        assert_eq!(video_key("https://youtu.be/dQw4w9WgXcQextra"), None);
        assert_eq!(video_key("https://www.youtube.com/watch?v=dQw4"), None);
    }

    #[test]
    fn playlist_key_le_list() {
        assert_eq!(playlist_key("https://www.youtube.com/playlist?list=PLrAXtm123").as_deref(), Some("PLrAXtm123"));
        assert_eq!(playlist_key("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDx9abc123").as_deref(), Some("RDx9abc123"));
        assert_eq!(playlist_key("https://youtu.be/dQw4w9WgXcQ"), None);
        assert_eq!(playlist_key("https://example.com/playlist?list=PLrAXtm123"), None);
    }

    #[test]
    fn fallback_key_deterministico_por_url() {
        assert_eq!(fallback_key(" https://example.com/x "), fallback_key("https://example.com/x"));
        assert_ne!(fallback_key("https://example.com/x"), fallback_key("https://example.com/y"));
        assert!(fallback_key("https://example.com/x").starts_with("u:"));
    }

    #[test]
    fn put_e_get_video_roundtrip_memoria() {
        let c = AnalysisCache::new(None);
        assert!(c.get_video("k").is_none());
        c.put_video("k", fake_video("A"));
        assert_eq!(c.get_video("k").unwrap().title, "A");
    }

    #[test]
    fn entrada_expirada_sai_do_cache() {
        let c = AnalysisCache::new(None);
        {
            let mut d = c.disk.lock().unwrap();
            d.playlists.insert(
                "p".to_string(),
                Entry { value: PlaylistResult { title: "Velha".into(), videos: vec![] }, saved_at: 0 },
            );
        }
        assert!(c.get_playlist("p").is_none());
    }

    #[tokio::test]
    async fn flight_serializa_mesma_chave() {
        let cache = Arc::new(AnalysisCache::new(None));
        let notify = Arc::new(tokio::sync::Notify::new());
        let g1 = cache.flight("v:k").await;
        let (c2, n2) = (cache.clone(), notify.clone());
        tokio::spawn(async move {
            let _g = c2.flight("v:k").await;
            n2.notify_one();
        });
        assert!(tokio::time::timeout(Duration::from_millis(80), notify.notified()).await.is_err());
        let segunda = notify.notified();
        drop(g1);
        tokio::time::timeout(Duration::from_secs(2), segunda)
            .await
            .expect("segunda aquisição deve liberar após drop do guard");
    }

    #[test]
    fn disco_sobrevive_nova_instancia() {
        let dir = std::env::temp_dir().join(format!("yd-cache-test-{}", std::process::id()));
        let file = dir.join("cache.json");
        let _ = fs::create_dir_all(&dir);
        let _ = fs::remove_file(&file);
        AnalysisCache::new(Some(file.clone())).put_video("k", fake_video("Disco"));
        let c2 = AnalysisCache::new(Some(file.clone()));
        assert_eq!(c2.get_video("k").unwrap().title, "Disco");
        let _ = fs::remove_file(&file);
    }
}
```

- [ ] **Step 2: Declarar o módulo em `lib.rs`** (junto de `pub mod identity;`, linha 623): adicionar `pub mod analysis_cache;`
- [ ] **Step 3: Rodar e confirmar**

Run: `cargo test --manifest-path src-tauri/Cargo.toml analysis_cache`
Expected: PASS (8 testes do módulo; suíte total 36).

- [ ] **Step 4: Commit**

```powershell
git add src-tauri/src/analysis_cache.rs src-tauri/src/lib.rs
git commit -m "feat(cache): adiciona cache de analise com ttl, single-flight e escrita atomica"
```

---

### Task 3: Ligar o cache nos comandos (chave → cache → flight → extração → put condicional)

**Files:**
- Modify: `src-tauri/src/lib.rs` (corpos de `analyze_video`/`analyze_playlist` da Task 1)

**Interfaces:**
- Consumes: `analysis_cache::{cache_for, video_key, playlist_key, fallback_key}` (Task 2), `analyze_*_blocking` (Task 1).
- Produces: comportamento externo idêntico; 2ª chamada mesma chave retorna do cache sem spawnar yt-dlp; URL sem ID reconhecível usa chave-reserva por hash (nunca erro pré-yt-dlp); resultado degradado (`["Melhor"]` / playlist vazia) **não** entra no cache.

- [ ] **Step 1: Substituir os wrappers da Task 1 por versões com cache**

```rust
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
```

Nota de ordem: `put_*` antes de `forget_flight` — quem chegar entre os dois encontra o hit no cache na segunda checagem pós-flight. O guard `_flight` cai no fim da função.

- [ ] **Step 2: Rodar testes + check**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: PASS (36 testes).

- [ ] **Step 3: Commit**

```powershell
git add src-tauri/src/lib.rs
git commit -m "perf(analise): consulta cache antes de extrair e deduplica chamadas"
```

---

### Task 4: Prefetch no frontend (refs anti-stale + debounce em URL completa)

**Files:**
- Modify: `frontend/src/api/bridge.ts` (após `analyzePlaylist`, linha 119)
- Modify: `frontend/src/components/SingleDownload.tsx`
- Modify: `frontend/src/components/PlaylistDownload.tsx`

**Interfaces:**
- Consumes: `analyzeVideo(url)`/`analyzePlaylist(url)` existentes (`bridge.ts:89,105`) — assinatura inalterada; backend (Task 3) responde do cache e deduplica em voo.
- Produces: `youtubeVideoId(url: string): string | null`, `youtubePlaylistId(url: string): string | null` exportados de `bridge.ts` (host YouTube/youtu.be + ID completo; espelham o backend).

Correções de desenho em relação a versões anteriores: (a) stale-check contra `urlRef.current` (espelho atualizado a cada render **e** no handler de colar), nunca contra o `url` da closure — o caminho Colar chamava `setUrl()` + `runAnalyze(pasted)` no mesmo tick e o check pós-await comparava com o render antigo, descartando o resultado; (b) dedupe por `inflightRef` (não por `loading`, que travava retry do debounce); (c) `runAnalyze` definido **antes** de paste/effect; (d) timer guardado em ref e limpo no clique manual.

- [ ] **Step 1: Adicionar extratores em `bridge.ts`**

```ts
const YT_HOST = /^(?:https?:\/\/)?(?:[\w-]+\.)*(?:youtube\.com|youtu\.be)\//i;

export function youtubeVideoId(url: string): string | null {
  const u = url.trim();
  if (!YT_HOST.test(u)) return null;
  const watch = u.match(/[?&]v=([\w-]{11})(?![\w-])/);
  if (watch) return watch[1];
  const path = u.match(/(?:youtu\.be\/|shorts\/|live\/|embed\/)([\w-]{11})(?![\w-])/);
  return path ? path[1] : null;
}

export function youtubePlaylistId(url: string): string | null {
  const u = url.trim();
  if (!YT_HOST.test(u)) return null;
  const m = u.match(/[?&]list=([\w-]{10,})(?![\w-])/);
  return m ? m[1] : null;
}
```

- [ ] **Step 2: Refatorar `SingleDownload.tsx`**

1. Imports: adicionar `useRef` ao import de `react` (linha 1) e `youtubeVideoId` ao import de `'../api/bridge'` (linhas 16-22).
2. Estados/refs novos (junto aos demais `useState`, ~linha 54):

```tsx
  const [analyzedFor, setAnalyzedFor] = useState('');
  const urlRef = useRef('');
  urlRef.current = url;
  const inflightRef = useRef<string | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
```

3. Substituir `handlePasteClipboard` (linhas 72-81) e `handleAnalyze` (linhas 83-105) por este bloco **nesta ordem** (`runAnalyze` primeiro):

```tsx
  const runAnalyze = async (target: string) => {
    const trimmed = target.trim();
    if (!trimmed || downloading) return;
    if (inflightRef.current === trimmed) return;
    if (analysis && analyzedFor === trimmed) return;
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    inflightRef.current = trimmed;
    setLoading(true);
    setAnalysis(null);
    setIsSuccess(false);
    setErrorMsg('');
    setStatusText('Analisando o vídeo e as resoluções disponíveis...');

    try {
      const data = await analyzeVideo(trimmed);
      if (trimmed !== urlRef.current.trim()) return;
      setAnalysis(data);
      setAnalyzedFor(trimmed);
      setFilename(data.title);
      if (data.resolutions && data.resolutions.length > 0) {
        setSelectedQuality(data.resolutions[0]);
      }
      setStatusText('');
    } catch (e: any) {
      if (trimmed === urlRef.current.trim()) {
        setErrorMsg('Falha ao analisar a URL: ' + (e?.message || String(e)));
        setStatusText('');
      }
    } finally {
      if (inflightRef.current === trimmed) {
        inflightRef.current = null;
        setLoading(false);
      }
    }
  };

  const handleAnalyze = () => void runAnalyze(urlRef.current);

  const handlePasteClipboard = async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text && text.trim().startsWith('http')) {
        setUrl(text.trim());
        urlRef.current = text.trim();
        void runAnalyze(text.trim());
      }
    } catch {
      // Sem permissão de leitura da área de transferência: o usuário cola com Ctrl+V.
    }
  };

  useEffect(() => {
    if (!youtubeVideoId(url) || downloading) return;
    const target = url.trim();
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      void runAnalyze(target);
    }, 600);
    return () => {
      if (timerRef.current) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [url]);
```

Nota: o efeito usa só `[url]` de propósito (dispara na mudança do campo); `runAnalyze` lê estado via refs/guards próprios. O repo usa `oxlint` sem config de `react-hooks` (verificado: sem `.oxlintrc`) — o gate de lint do Step 4 confirma; se reclamar, registrar o disable no formato aceito pelo oxlint e seguir.

4. Botão X (limpar campo, linhas 202-212): trocar `onClick={() => setUrl('')}` por:

```tsx
            onClick={() => {
              setUrl('');
              urlRef.current = '';
              setAnalyzedFor('');
              if (timerRef.current) {
                clearTimeout(timerRef.current);
                timerRef.current = null;
              }
            }}
```

5. `handleReset` (linhas 174-182): adicionar `setAnalyzedFor('');`.
6. `handleKeyDown` (Enter, linhas 107-111) continua chamando `handleAnalyze()` sem alteração.

- [ ] **Step 3: Refatorar `PlaylistDownload.tsx` (mesmo padrão)**

1. Imports: `useRef` + `youtubePlaylistId`.
2. Estados/refs: `analyzedFor`, `urlRef` (+atribuição por render), `inflightRef`, `timerRef` — idem.
3. Substituir `handlePasteClipboard` (57-66) e `handleAnalyze` (68-88) por, nesta ordem:

```tsx
  const runAnalyzePlaylist = async (target: string) => {
    const trimmed = target.trim();
    if (!trimmed || downloading) return;
    if (inflightRef.current === trimmed) return;
    if (videos.length > 0 && analyzedFor === trimmed) return;
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    inflightRef.current = trimmed;
    setLoading(true);
    setVideos([]);
    setTitle('');
    setSelectedUrls(new Set());
    setErrorMsg('');
    setLogs([]);
    setFinished(false);

    try {
      const data = await analyzePlaylist(trimmed);
      if (trimmed !== urlRef.current.trim()) return;
      setTitle(data.title || 'Playlist do YouTube');
      setVideos(data.videos || []);
      setSelectedUrls(new Set((data.videos || []).map(v => v.url)));
      setAnalyzedFor(trimmed);
    } catch (e: any) {
      if (trimmed === urlRef.current.trim()) {
        setErrorMsg('Falha ao analisar a playlist: ' + (e?.message || String(e)));
      }
    } finally {
      if (inflightRef.current === trimmed) {
        inflightRef.current = null;
        setLoading(false);
      }
    }
  };

  const handleAnalyze = () => void runAnalyzePlaylist(urlRef.current);

  const handlePasteClipboard = async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text && text.trim().startsWith('http')) {
        setUrl(text.trim());
        urlRef.current = text.trim();
        void runAnalyzePlaylist(text.trim());
      }
    } catch {
      // Sem permissão de leitura da área de transferência: o usuário cola com Ctrl+V.
    }
  };

  useEffect(() => {
    if (!youtubePlaylistId(url) || downloading) return;
    const target = url.trim();
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      void runAnalyzePlaylist(target);
    }, 600);
    return () => {
      if (timerRef.current) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [url]);
```

4. Botão X (linhas 199-209): `onClick` passa a limpar também `analyzedFor`, `finished` e `logs` (além de `setUrl('')` + `urlRef.current=''` + timer), para “Analisar” não ficar morto após limpar e colar a mesma URL.

- [ ] **Step 4: Build + lint do frontend**

Run: `npm --prefix frontend run build` e `npm --prefix frontend run lint`
Expected: `tsc -b && vite build` conclui sem erros; oxlint limpo (ou disable registrado conforme nota do Step 2).

- [ ] **Step 5: Commit**

```powershell
git add frontend/src/api/bridge.ts frontend/src/components/SingleDownload.tsx frontend/src/components/PlaylistDownload.tsx
git commit -m "feat(frontend): dispara analise ao colar url valida completa (prefetch)"
```

---

### Task 5: Gates de verificação + probe de latência versionado

**Files:**
- Create: `scripts/measure-analyze.ps1`
- Test: `cargo test`, build frontend, checklist manual no app (frontend sem test runner — casos de extrator validados manualmente)

**Interfaces:**
- Consumes: tudo das Tasks 1–4. O probe mede o piso frio via binário bundlado em várias categorias de URL (não exercita o comando Tauri; cache/flight/prefetch validados no checklist manual).

- [ ] **Step 1: Criar `scripts/measure-analyze.ps1`**

```powershell
# Piso frio da análise via binário bundlado. Uso: .\scripts\measure-analyze.ps1
$bin = (Resolve-Path .\bin\yt-dlp.exe).Path
$out = Join-Path $env:TEMP 'yd-probe2'
New-Item -ItemType Directory -Force -Path $out | Out-Null
function T ($label, $file, $argList, $capMs) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $bin -ArgumentList $argList -RedirectStandardOutput (Join-Path $out $file) -RedirectStandardError (Join-Path $out ($file + '.err')) -NoNewWindow -PassThru
    $done = $p.WaitForExit($capMs); $sw.Stop()
    if (-not $done) { $p.Kill(); '{0,-30} TIMEOUT>{1}s' -f $label, ($capMs / 1000) }
    else { '{0,-30} {1,7:N2}s  exit={2}' -f $label, $sw.Elapsed.TotalSeconds, $p.ExitCode }
}
$lean = @('--dump-json','--no-playlist','--no-warnings','--socket-timeout','10','--retries','2')
T 'startup --version' 'ver.txt' @('--version') 30000
T 'VIDEO lean watch' 'v-watch.json' ($lean + @('https://www.youtube.com/watch?v=dQw4w9WgXcQ')) 120000
T 'VIDEO lean music' 'v-music.json' ($lean + @('https://music.youtube.com/watch?v=dQw4w9WgXcQ')) 120000
T 'VIDEO lean shorts' 'v-shorts.json' ($lean + @('https://www.youtube.com/shorts/dQw4w9WgXcQ')) 120000
T 'VIDEO lean youtu.be' 'v-short.json' ($lean + @('https://youtu.be/dQw4w9WgXcQ')) 120000
T 'PLAYLIST lean flat' 'p-lean.txt' @('--flat-playlist','--dump-json','--no-warnings','--socket-timeout','10','--retries','2','https://www.youtube.com/playlist?list=PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf') 120000
```

- [ ] **Step 2: Rodar gates automáticos**

Run:
```powershell
cargo test --manifest-path src-tauri/Cargo.toml
npm --prefix frontend run build
npm --prefix frontend run lint
.\scripts\measure-analyze.ps1
```
Expected: 36 testes Rust PASS; build TS OK; probe: lean vídeo ≈3–5s nas 4 categorias (watch/music/shorts/youtu.be), playlist flat ≈2–4s (playlist pública de teste tem 2 itens; número serve como piso, não como SLA). Se alguma categoria voltar sem alturas no JSON, anotar — é o gatilho do fallback, não falha do gate.

- [ ] **Step 3: Checklist manual no app (`npm run tauri dev` na raiz, ou `run.bat`)**

Vídeo:
- [ ] **Botão Colar** com URL na área de transferência: análise dispara sozinha e o resultado **aparece** (regressão do blocker stale-closure: resultado não pode ser descartado).
- [ ] **Ctrl+V** com URL completa: prefetch dispara em ~0.6s sem clicar; clicar em Analisar durante o voo não duplica (dedupe).
- [ ] Digitar devagar e pausar no meio do ID (ex.: 6 chars): **nenhuma** análise dispara (host+11 chars); campo nunca trava no meio da digitação.
- [ ] Mesma URL de novo (limpar com X → colar igual): resultado reaproveitado via `analyzedFor` limpo no X ou cache do backend, <0.5s percebido.
- [ ] Mesmo vídeo com `&si=xxx` diferente: frontend não reaproveita (URL string difere) → backend responde do cache por `videoId`, <0.5s. (Prova o cache do backend, não só o do frontend.)
- [ ] Vídeo `shorts/` e `music.youtube.com`: análise completa.

Playlist:
- [ ] Botão Colar e Ctrl+V com `playlist?list=...`: lista aparece; reanálise <0.5s.
- [ ] X limpa campo → colar mesma URL → Analisar funciona (não fica morto).

Persistência/cache:
- [ ] Reiniciar o app e reanalisar a mesma URL: <0.5s (cache em disco `analysis-cache.json` em `%LOCALAPPDATA%\com.siriux.youtubedownloader\`).
- [ ] Baixar 1 vídeo curto após análise: download usa caminho JS inalterado (`start_download`), arquivo íntegro.
- [ ] Console do app sem erro novo.

- [ ] **Step 4: Registrar números medidos**

Adicionar neste plano uma seção `## Resultados medidos (AAAA-MM-DD)` com os tempos do Step 3 (frio, cache, disco) e commitar:

```powershell
git add docs/superpowers/plans/2026-12-21-analise-rapida.md
git commit -m "docs(analise): registra tempos medidos pos-implementacao"
```

- [ ] **Step 5: Commit do probe**

```powershell
git add scripts/measure-analyze.ps1
git commit -m "test(analise): adiciona probe de latencia do modo lean"
```

---

### Task 6: Fechamento

- [ ] **Step 1: Revisão do diff completo**

Run: `git diff main...HEAD --stat` e `git log --oneline main..HEAD`
Expected: apenas `lib.rs`, `analysis_cache.rs`, `bridge.ts`, `SingleDownload.tsx`, `PlaylistDownload.tsx`, `scripts/measure-analyze.ps1` (+ este plano). Zero mudança em `start_download`, `identity.rs` (só caller), `updater.rs`. Como a branch nasce de `main`, nenhum commit da frente `feat/update-manifesto-seletivo` pode aparecer no diff.

- [ ] **Step 2: Decidir push/PR com o usuário** (política do repo: nunca push automático; alvo ≤300 linhas de diff — se passar, abrir PR só com Tasks 1–2 e deixar 3–5 para PR seguinte).

---

## Self-Review (pós-revisão por 2 subagentes, 2026-12-21)

**Cobertura da auditoria:**
- Gargalo 1 (JS na análise): Task 1 remove dos dois `analyze_*`; fallback JS só sob condição (metadado incompleto ou `is_block_error`). ✓
- Gargalo 2 (retries/timeout/sleep): Task 1 (2/10s lean, sem sleep; timeout de processo 60–180s por modo). ✓
- Gargalo 3 (jar por análise + race temp): jar só no fallback vídeo/retry playlist, `task_id` único (pid+nanos+seq), cópia deletada após o uso. ✓
- Gargalo 4 (`output()` em async): Task 1 `spawn_blocking` + runner com threads de leitura. ✓
- Gargalo 5 (zero cache/prefetch): Tasks 2–4 (cache TTL+disco+flight; prefetch com refs anti-stale). ✓
- Gargalo 6 (dump-json 660KB): aceito conscientemente — rede domina; `--print` mínimo fora (YAGNI até haver perfil).
- Playlist sem fallback (achado R1/R2): Task 1 `PlaylistRetry` (jar+proxy, sem JS) em erro ou lista vazia. ✓
- URLs sem chave (achado R1/R2): `fallback_key` por hash — cacheia sem rejeitar nada que o yt-dlp aceitava. ✓
- Cache poisoning (achado R2): `put` pulado p/ `["Melhor"]` e playlist vazia; prune+cap+rename atômico no disco. ✓
- Tier 2 (Innertube direto) e download em lote: fora de escopo declarado nas Global Constraints. ✓

**Placeholder scan:** nenhum “TBD/TODO” fora desta menção; todos os passos de código têm bloco completo; comandos têm saída esperada; contagens de teste conferidas contra o código atual (21 existentes = 7 `identity` + 14 `updater`).

**Consistência de tipos:** `analyze_args`/`run_yt_dlp(+timeout)`/`parse_video_json`/`parse_playlist_stdout`/`needs_fallback`/`unique_task_id`/`analyze_*_blocking` definidos na Task 1 e consumidos nas Tasks 3 e 5 com as mesmas assinaturas; `AnalysisCache::{get_video,put_video,get_playlist,put_playlist,flight,forget_flight}`, `video_key`/`playlist_key`/`fallback_key`, `cache_for` definidos na Task 2 e consumidos na Task 3; `youtubeVideoId`/`youtubePlaylistId` definidos e usados na Task 4.

**Riscos residuais declarados:**
- Vídeo legitimamente ≤360p (ou de altura única) paga 1 fallback JS na análise não-cacheada (condição `needs_fallback`); depois entra no cache mesmo baixo, pois o fallback já tentou o caminho completo.
- Resultado `["Melhor"]` mesmo após fallback nunca é cacheado: repetir a análise de um vídeo quebrado paga o caminho completo outra vez (troca consciente contra cache de 1h de lixo).
- Cache de playlist (TTL 300s) pode mostrar item removido/adicionado por até 5min — troca aceita e reversível por constante.
- `analysis-cache.json` corrompido → `AnalysisCache::new` cai para default vazio (sem crash); escrita atômica minimiza a janela.
- Probe cobre 1 vídeo em 4 categorias de URL + playlist de 2 itens: piso de latência, não garantia de completude p/ todo o catálogo; o fallback é a rede de segurança.

## Resultados medidos (2026-12-21)

Probe `scripts/measure-analyze.ps1` (binário bundlado, args lean, máquina do dev):

| Medição | Resultado |
|---|---|
| `yt-dlp --version` (startup) | 1.33s |
| Vídeo lean watch | 3.51s |
| Vídeo lean music | 3.34s |
| Vídeo lean shorts | 3.77s |
| Vídeo lean youtu.be | 3.49s |
| Playlist lean flat (2 itens) | 2.28s |

Gates automatizados pós-implementação: `cargo test` 25 passed / 0 failed / 0 warnings (7 `analyze_tests` + 11 `analysis_cache` + 7 `identity`; `updater.rs` tem 0 testes em HEAD, baseline de 21 do plano estava stale); `npm --prefix frontend run build` OK (tsc + vite, 1806 módulos); `npm --prefix frontend run lint` limpo.

Checklist manual (Task 5 Step 3) executado em 2026-12-21 via Computer Use no app Tauri (`tauri dev`) + Playwright (`e2e/analise-rapida.spec.ts`, 5 testes novos; suite completa 24/24):

| Caso | Resultado medido |
|---|---|
| Vídeo cold via digitação (prefetch sem clique) | disparou sozinho após debounce; título+resoluções (até 2160p) visíveis; cache em disco gravado ~4s após o set (debounce 0.6s + lean ~3.5s) |
| X limpa → mesma URL com `&si=` diferente | resultado imediato do cache por `videoId` (mtime de `analysis-cache.json` inalterado nos hits) |
| Restart do app → reanalisar | hit de disco: resultado presente em ≤2.2s incluindo overhead da ferramenta (debounce domina) |
| Playlist via digitação (sem clique) | lista "Select Lectures" (2 itens) em ~3s, prefetch OK |
| Playwright: ID incompleto não dispara; completar dispara | 0 chamadas com 6 chars; 1 chamada ao completar 11 |
| Playwright: botão Colar (clipboard real do browser) | análise imediata, 1 chamada; timer de debounce não repetiu nem apagou resultado após 1.2s (regressão stale-closure coberta) |
| Playwright: clique Analisar após prefetch | dedupe: total de 1 chamada |
| Download pós-análise (áudio MP3) | iniciou pelo caminho JS inalterado; travou na fase solver (Node `TypeError: a.addOnDisposeCallback is not a function` → fallback QuickJS lento, 0% por >2min). Comportamento pré-existente de `main`, fora do escopo deste plano; download em si não concluído nesta validação |

Console do app sem erro novo nos fluxos de análise/cache/prefetch.
