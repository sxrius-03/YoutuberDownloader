use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

use crate::{create_hidden_command, get_app_dir, load_settings_sync};

pub const POOL_CAP: usize = 100;

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct RrState {
    pub jar_idx: usize,
    pub proxy_idx: usize,
}

const VISITOR_COOKIE_TOKEN: &str = "VISITOR_INFO1_LIVE";

/// Aceita jar Netscape do curl (linhas "#HttpOnly_" contam); valida pela presença
/// do cookie de identidade VISITOR_INFO1_LIVE em qualquer linha de cookie.
pub fn validate_cookie_jar(content: &str) -> bool {
    content.lines().any(|line| {
        let body = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        !body.starts_with('#') && body.split('\t').nth(5) == Some(VISITOR_COOKIE_TOKEN)
    })
}

const BLOCK_MARKERS: &[&str] = &[
    "Sign in to confirm",
    "not a bot",
    "This content isn't available, try again later",
    "The page needs to be reloaded",
    "HTTP Error 403",
    "HTTP Error 429",
];

pub fn is_block_error(stderr: &str) -> bool {
    BLOCK_MARKERS.iter().any(|m| stderr.contains(m))
}

pub fn next_index(idx: usize, len: usize) -> usize {
    if len == 0 { 0 } else { (idx + 1) % len }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Formato NETSCAPE real emitido pelo curl.exe do Windows (probe 17-10-2026):
    // linhas HttpOnly vem com prefixo "#HttpOnly_" e SÃO válidas.
    const VALID_JAR: &str = "# Netscape HTTP Cookie File\n\
    #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1807793894\t__Secure-BUCKET\tCCM\n\
    #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1807793894\tVISITOR_INFO1_LIVE\teXZxRjvMqOw\n\
    #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1792243694\tGPS\t1\n";

    #[test]
    fn jar_valido_aceito() {
        assert!(validate_cookie_jar(VALID_JAR));
    }

    #[test]
    fn jar_sem_visitor_rejeitado() {
        let no_visitor = "# Netscape HTTP Cookie File\n\
        .youtube.com\tTRUE\t/\tTRUE\t1792243694\tGPS\t1\n";
        assert!(!validate_cookie_jar(no_visitor));
    }

    #[test]
    fn jar_vazio_ou_sem_sentido_rejeitado() {
        assert!(!validate_cookie_jar(""));
        assert!(!validate_cookie_jar("lixo de texto qualquer"));
    }

    #[test]
    fn mensagens_de_bloqueio_detectadas() {
        for msg in [
            "ERROR: [youtube] vid: Sign in to confirm you're not a bot. Use --cookies-from-browser",
            "ERROR: [youtube] vid: This content isn't available, try again later",
            "WARNING: [youtube] The page needs to be reloaded.",
            "ERROR: [youtube] vid: HTTP Error 403: Forbidden",
            "ERROR: [youtube] vid: HTTP Error 429: Too Many Requests",
        ] {
            assert!(is_block_error(msg), "deveria detectar: {msg}");
        }
    }

    #[test]
    fn mensagens_normais_nao_sao_bloqueio() {
        assert!(!is_block_error(""));
        assert!(!is_block_error("ERROR: unable to parse output template"));
        assert!(!is_block_error("[download] Destination: pasta\\video.mp4"));
    }

    #[test]
    fn round_robin_retorna_ao_comeco() {
        let mut idx = 0usize;
        for _ in 0..POOL_CAP + 5 {
            idx = next_index(idx, POOL_CAP);
        }
        assert_eq!(idx, 5);
    }

    #[test]
    fn round_robin_sem_opcoes_nao_panica() {
        assert_eq!(next_index(7, 0), 0);
    }

    #[test]
    fn proxy_at_vazia_e_round_robin_com_wrap() {
        assert_eq!(proxy_at(&[], 3), None);
        let proxies = vec!["p0".to_string(), "p1".to_string()];
        assert_eq!(proxy_at(&proxies, 0), Some((1, "p0".to_string())));
        assert_eq!(proxy_at(&proxies, 3), Some((0, "p1".to_string()))); // 3 % 2 = 1, próximo 0
        assert_eq!(proxy_at(&proxies, 4), Some((1, "p0".to_string())));
    }

    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ytdl-identity-{}-{}", std::process::id(), name));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn ensure_cookie_slot_valido_nao_gera() {
        let dir = test_dir("valido");
        let slot = dir.join("jar.txt");
        std::fs::write(&slot, VALID_JAR).unwrap();
        assert!(ensure_cookie_slot(&slot, |_| panic!("slot válido não deveria gerar")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_cookie_slot_ausente_gera_uma_vez() {
        let dir = test_dir("gera");
        let slot = dir.join("jar.txt");
        let _ = std::fs::remove_file(&slot);
        let ok = ensure_cookie_slot(&slot, |p| std::fs::write(p, VALID_JAR).map_err(|e| e.to_string()));
        assert!(ok);
        assert!(validate_cookie_jar(&std::fs::read_to_string(&slot).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_cookie_slot_falha_de_geracao_retorna_false() {
        let dir = test_dir("falha");
        let slot = dir.join("jar.txt");
        let _ = std::fs::remove_file(&slot);
        assert!(!ensure_cookie_slot(&slot, |_| Err("curl indisponível".to_string())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_cookie_slot_invalido_tenta_gerar() {
        let dir = test_dir("invalido");
        let slot = dir.join("jar.txt");
        std::fs::write(&slot, "lixo sem visitor").unwrap();
        let ok = ensure_cookie_slot(&slot, |p| std::fs::write(p, VALID_JAR).map_err(|e| e.to_string()));
        assert!(ok);
        assert!(validate_cookie_jar(&std::fs::read_to_string(&slot).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub fn identity_dir(app: &AppHandle) -> PathBuf {
    let dir = get_app_dir(app).join("yt-identity");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn state_path(app: &AppHandle) -> PathBuf {
    identity_dir(app).join("identity.json")
}

pub fn load_state(app: &AppHandle) -> RrState {
    fs::read_to_string(state_path(app))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_state(app: &AppHandle, st: &RrState) {
    let _ = fs::write(state_path(app), serde_json::to_string_pretty(st).unwrap_or_default());
}

/// Gera jar anônimo (SEM conta) via curl.exe nativo do Windows: 2 GETs quentes.
/// Timeouts curtos: curl sem `--max-time` pode travar indefinidamente e prender
/// a análise em "Analisando..." (não há watchdog no `Command::output`).
pub fn generate_cookie_jar(slot: &Path) -> Result<(), String> {
    let jar = slot.to_string_lossy().to_string();
    let ua = BROWSER_UA.to_string();

    let mut home = create_hidden_command("curl.exe");
    home.arg("-s").arg("-L")
        .arg("--connect-timeout").arg("10")
        .arg("--max-time").arg("20")
        .arg("-c").arg(&jar)
        .arg("-A").arg(&ua)
        .arg("https://www.youtube.com/?hl=pt-BR");
    home.output().map_err(|e| format!("curl indisponivel: {}", e))?;

    let mut robots = create_hidden_command("curl.exe");
    robots.arg("-s").arg("-L")
        .arg("--connect-timeout").arg("10")
        .arg("--max-time").arg("20")
        .arg("-c").arg(&jar).arg("-b").arg(&jar)
        .arg("-A").arg(&ua)
        .arg("https://www.youtube.com/robots.txt");
    let _ = robots.output();

    let content = fs::read_to_string(slot).unwrap_or_default();
    if validate_cookie_jar(&content) {
        Ok(())
    } else {
        let _ = fs::remove_file(slot);
        Err("Não foi possível gerar identidade anônima do YouTube".to_string())
    }
}

/// Slot válido dispensa gerar (lazy); ausente/inválido gera uma vez via
/// `generate`. Falha de geração => false (download segue sem cookies).
pub fn ensure_cookie_slot(slot: &Path, generate: impl FnOnce(&Path) -> Result<(), String>) -> bool {
    let valid = fs::read_to_string(slot).ok()
        .map(|c| validate_cookie_jar(&c))
        .unwrap_or(false);
    valid || generate(slot).is_ok()
}

/// Avança o índice do pool (round-robin persistido), gera o slot se faltar e
/// devolve uma CÓPIA temporária por tarefa — o yt-dlp reescreve o jar ao sair
/// e o master não pode ser tocado por runs concorrentes.
/// Falha de geração => None (download segue sem cookies).
pub fn prepare_cookie(app: &AppHandle, task_id: &str) -> Option<PathBuf> {
    let dir = identity_dir(app);
    let mut st = load_state(app);
    let idx = st.jar_idx;
    st.jar_idx = next_index(idx, POOL_CAP);
    save_state(app, &st);

    let slot = dir.join(format!("jar_{}.txt", idx));
    if !ensure_cookie_slot(&slot, generate_cookie_jar) {
        return None;
    }

    // ponytail: mesmo nome de copy para multiplas analyze_* concorrentes;
    // race teorica aceita, trocar por sufixo unico se virar problema real.
    let tmp = dir.join(format!("temp_cookie_{}.txt", task_id));
    match fs::copy(&slot, &tmp) {
        Ok(_) => Some(tmp),
        // Nunca entregar o master do pool ao yt-dlp (ele reescreve o jar ao sair).
        Err(_) => None,
    }
}

/// Escolha round-robin pura: devolve (próximo índice, proxy sorteado);
/// lista vazia => None. O índice persistido pode exceder a lista (wrap % len).
pub fn proxy_at(proxies: &[String], proxy_idx: usize) -> Option<(usize, String)> {
    if proxies.is_empty() {
        return None;
    }
    let idx = proxy_idx % proxies.len();
    Some((next_index(idx, proxies.len()), proxies[idx].clone()))
}

/// Round-robin da lista de proxies do usuário (vazia => None).
pub fn next_proxy(app: &AppHandle) -> Option<String> {
    let proxies = load_settings_sync(app).proxies;
    if proxies.is_empty() {
        return None;
    }
    let mut st = load_state(app);
    let (next, value) = proxy_at(&proxies, st.proxy_idx)?;
    st.proxy_idx = next;
    save_state(app, &st);
    Some(value)
}
