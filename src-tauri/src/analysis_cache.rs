use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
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

fn host_of(u: &str) -> Option<String> {
    let s = u.trim();
    let s = match s.split_once("://") {
        Some((_, rest)) => rest,
        None => s.strip_prefix("//").unwrap_or(s),
    };
    let end = s.find(['/', '?', '#']).unwrap_or(s.len());
    let authority = &s[..end];
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = authority.split(':').next().unwrap_or(authority);
    if host.is_empty() {
        None
    } else {
        Some(host.to_lowercase())
    }
}

fn has_yt_host(u: &str) -> bool {
    match host_of(u) {
        Some(h) => h == "youtu.be" || h == "youtube.com" || h.ends_with(".youtube.com"),
        None => false,
    }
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
    let path_part = u.split(['?', '#']).next().unwrap_or(u);
    for p in ["youtu.be/", "/shorts/", "/live/", "/embed/"] {
        if let Some(i) = path_part.find(p) {
            let rest = &path_part[i + p.len()..];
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

fn prune<T>(map: &mut HashMap<String, Entry<T>>, ttl: u64, cap: usize, protect: &str) {
    map.retain(|_, e| fresh(e, ttl));
    while map.len() > cap {
        let oldest = map
            .iter()
            .filter(|(k, _)| k.as_str() != protect)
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
            d.videos.insert(key.to_string(), Entry { value: v, saved_at: now_secs() });
            prune(&mut d.videos, VIDEO_TTL_SECS, MAX_VIDEOS, key);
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
            d.playlists.insert(key.to_string(), Entry { value: v, saved_at: now_secs() });
            prune(&mut d.playlists, PLAYLIST_TTL_SECS, MAX_PLAYLISTS, key);
        }
        self.save();
    }

    fn save(&self) {
        let Some(f) = &self.file else { return };
        let data = {
            let d = self.disk.lock().unwrap();
            match serde_json::to_string_pretty(&*d) {
                Ok(s) => s,
                Err(_) => return,
            }
        };
        static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = f.with_extension(format!("tmp-{}-{}", std::process::id(), seq));
        if fs::write(&tmp, data).is_ok() && fs::rename(&tmp, f).is_err() {
            let _ = fs::remove_file(&tmp);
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
            // Only remove when unlocked: if a guard is held, keep the entry so
            // later flight() calls reuse the same mutex and still serialize.
            let removable = match m.get(key) {
                Some(arc) => arc.try_lock().is_ok(),
                None => false,
            };
            if removable {
                m.remove(key);
            }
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
    fn video_key_rejeita_host_spoofado() {
        assert_eq!(video_key("https://fakeyoutube.com/watch?v=dQw4w9WgXcQ"), None);
        assert_eq!(video_key("https://example.com/watch?v=dQw4w9WgXcQ&x=youtube.com/"), None);
        assert_eq!(video_key("https://youtube.com@evil.example/watch?v=dQw4w9WgXcQ"), None);
        assert_eq!(video_key("https://www.youtube.com/watch?x=/shorts/dQw4w9WgXcQ"), None);
        assert_eq!(playlist_key("https://fakeyoutube.com/playlist?list=PLrAXtm123"), None);
        assert_eq!(playlist_key("https://example.com/playlist?list=PLrAXtm123&x=youtube.com/"), None);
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
    fn cap_videos_respeita_limite_apos_muitas_insercoes() {
        let c = AnalysisCache::new(None);
        for i in 0..205 {
            c.put_video(&format!("k{i}"), fake_video("T"));
        }
        assert!(c.disk.lock().unwrap().videos.len() <= 200);
        assert!(c.get_video("k204").is_some());
    }

    #[tokio::test]
    async fn forget_flight_enquanto_held_nao_quebra_serializacao() {
        let cache = Arc::new(AnalysisCache::new(None));
        let notify = Arc::new(tokio::sync::Notify::new());
        let g1 = cache.flight("v:k").await;
        cache.forget_flight("v:k");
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
