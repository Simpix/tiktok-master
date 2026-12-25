use crate::core::encoder::{master_video, EncodeResult, EncodeSettings, ProgressEvent};
use crate::core::probe::{detect_capabilities, probe_media, Capabilities, MediaInfo};
use crate::core::verifier::{verify_output, QaReport};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "m4v", "mkv", "webm", "avi", "wmv", "ts", "mts",
];

pub fn is_video_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| VIDEO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
            .unwrap_or(false)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub engine: String,
    pub x264_preset: String,
    pub crf: i32,
    pub max_bitrate_mbps: i32,
    pub resolution_policy: String,
    pub fps_policy: String,
    pub deband: bool,
    pub cas_enabled: bool,
    pub cas_strength: f64,
    pub force_bt709: bool,
    pub audio_bitrate_kbps: i32,
    pub loudnorm: bool,
    pub target_lufs: f64,
    pub strip_metadata: bool,
    pub output_dir: String,
    pub suffix: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            engine: "auto_smart".into(),
            x264_preset: "slow".into(),
            crf: 15,
            max_bitrate_mbps: 20,
            resolution_policy: "1080p_fit".into(),
            fps_policy: "keep".into(),
            deband: false,
            cas_enabled: false,
            cas_strength: 0.25,
            force_bt709: true,
            audio_bitrate_kbps: 256,
            loudnorm: false,
            target_lufs: -14.0,
            strip_metadata: false,
            output_dir: String::new(),
            suffix: "_tiktok".into(),
        }
    }
}

impl AppSettings {
    pub fn to_encode_settings(&self) -> EncodeSettings {
        EncodeSettings {
            engine: self.engine.clone(),
            x264_preset: self.x264_preset.clone(),
            crf: self.crf,
            max_bitrate_mbps: self.max_bitrate_mbps,
            resolution_policy: self.resolution_policy.clone(),
            fps_policy: self.fps_policy.clone(),
            deband: self.deband,
            cas_enabled: self.cas_enabled,
            cas_strength: self.cas_strength,
            force_bt709: self.force_bt709,
            audio_bitrate_kbps: self.audio_bitrate_kbps,
            loudnorm: self.loudnorm,
            target_lufs: self.target_lufs,
            strip_metadata: self.strip_metadata,
        }
    }
}

fn settings_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("TikTokMaster");
        if fs::create_dir_all(&dir).is_ok() {
            return dir.join("settings.json");
        }
    }
    PathBuf::from("settings.json")
}

pub fn load_settings() -> AppSettings {
    let p = settings_path();
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(s: &AppSettings) {
    if let Ok(json) = serde_json::to_string_pretty(s) {
        let _ = fs::write(settings_path(), json);
    }
}

pub fn build_output_path(src: &Path, output_dir: &str, suffix: &str) -> Result<PathBuf, String> {
    let out_dir = if !output_dir.trim().is_empty() {
        PathBuf::from(output_dir.trim())
    } else {
        src.parent().unwrap_or_else(|| Path::new(".")).to_path_buf()
    };
    fs::create_dir_all(&out_dir).map_err(|e| format!("Не удалось создать папку вывода: {e}"))?;
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into());
    let base = out_dir.join(format!("{stem}{suffix}.mp4"));
    if !base.exists() || fs::canonicalize(&base).ok() != fs::canonicalize(src).ok() {
        return Ok(base);
    }
    for i in 2..999 {
        let cand = out_dir.join(format!("{stem}{suffix}_{i}.mp4"));
        if !cand.exists() {
            return Ok(cand);
        }
    }
    Err("Не удалось подобрать имя выходного файла.".into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobResult {
    pub source_path: String,
    pub source_name: String,
    pub output_path: String,
    pub output_name: String,
    pub output_size: u64,
    pub encoder: EncodeResult,
    pub qa: QaReport,
    pub elapsed_sec: f64,
    pub timestamp: u64,
}

pub fn process_single_file(
    src: &Path,
    settings: &AppSettings,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(ProgressEvent),
) -> Result<JobResult, String> {
    let started = Instant::now();
    on_progress(ProgressEvent {
        stage: "Анализ исходника".into(),
        percent: 2.0,
        fps: 0.0,
        speed: String::new(),
        eta_sec: None,
    });

    let src_info = probe_media(src)?;
    if !src_info.has_video {
        return Err("Видеодорожка не найдена.".into());
    }
    let out_path = build_output_path(src, &settings.output_dir, &settings.suffix)?;
    let enc = master_video(
        src,
        &out_path,
        &src_info,
        &settings.to_encode_settings(),
        cancel,
        on_progress,
    )?;

    on_progress(ProgressEvent {
        stage: "Проверка качества (5 тестов)".into(),
        percent: 92.0,
        fps: 0.0,
        speed: String::new(),
        eta_sec: None,
    });

    let qa = verify_output(
        &out_path,
        Some(src),
        enc.reencoded_video,
        enc.reencoded_audio,
    );

    let elapsed_sec = ((started.elapsed().as_secs_f64()) * 10.0).round() / 10.0;
    let out_size = out_path.metadata().map(|m| m.len()).unwrap_or(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    on_progress(ProgressEvent {
        stage: "Готово".into(),
        percent: 100.0,
        fps: 0.0,
        speed: String::new(),
        eta_sec: Some(0.0),
    });

    Ok(JobResult {
        source_path: src_info.path,
        source_name: src_info.filename,
        output_path: fs::canonicalize(&out_path)
            .unwrap_or_else(|_| out_path.clone())
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string(),
        output_name: out_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        output_size: out_size,
        encoder: enc,
        qa,
        elapsed_sec,
        timestamp: ts,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobItem {
    pub id: String,
    pub path: String,
    pub filename: String,
    pub status: String, // queued | processing | done | error | cancelled
    pub stage: String,
    pub percent: f64,
    pub fps: f64,
    pub speed: String,
    pub eta_sec: Option<f64>,
    pub source_info: Option<MediaInfo>,
    pub result: Option<JobResult>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InitPayload {
    pub version: &'static str,
    pub capabilities: Capabilities,
    pub settings: AppSettings,
    pub jobs: Vec<JobItem>,
}

struct QueueState {
    settings: AppSettings,
    jobs: HashMap<String, JobItem>,
    order: Vec<String>,
    cancels: HashMap<String, Arc<AtomicBool>>,
    busy: bool,
}

static ID_SEQ: AtomicU64 = AtomicU64::new(1);

pub type EmitFn = Arc<dyn Fn(serde_json::Value) + Send + Sync>;

#[derive(Clone)]
pub struct JobManager {
    inner: Arc<Mutex<QueueState>>,
    emit: EmitFn,
}

impl JobManager {
    pub fn new(emit: EmitFn) -> Self {
        Self {
            inner: Arc::new(Mutex::new(QueueState {
                settings: load_settings(),
                jobs: HashMap::new(),
                order: Vec::new(),
                cancels: HashMap::new(),
                busy: false,
            })),
            emit,
        }
    }

    pub fn init_payload(&self) -> InitPayload {
        let st = self.inner.lock().unwrap();
        let jobs = st
            .order
            .iter()
            .filter_map(|id| st.jobs.get(id).cloned())
            .collect();
        InitPayload {
            version: crate::core::APP_VERSION,
            capabilities: detect_capabilities().clone(),
            settings: st.settings.clone(),
            jobs,
        }
    }

    pub fn list_jobs(&self) -> Vec<JobItem> {
        let st = self.inner.lock().unwrap();
        st.order
            .iter()
            .filter_map(|id| st.jobs.get(id).cloned())
            .collect()
    }

    fn emit_jobs(&self) {
        let jobs = self.list_jobs();
        (self.emit)(serde_json::json!({
            "type": "jobs",
            "jobs": jobs,
        }));
    }

    pub fn update_settings(&self, patch: serde_json::Value) -> AppSettings {
        let updated = {
            let mut st = self.inner.lock().unwrap();
            let mut cur = serde_json::to_value(&st.settings).unwrap_or_default();
            if let (Some(dst), Some(src)) = (cur.as_object_mut(), patch.as_object()) {
                for (k, v) in src {
                    if dst.contains_key(k) {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            if let Ok(next) = serde_json::from_value::<AppSettings>(cur) {
                st.settings = next;
                save_settings(&st.settings);
            }
            st.settings.clone()
        };
        (self.emit)(serde_json::json!({
            "type": "settings",
            "settings": updated,
        }));
        updated
    }

    pub fn add_paths_async(&self, paths: Vec<String>) {
        let mgr = self.clone();
        thread::spawn(move || {
            let mut changed = false;
            for raw in paths {
                let p = PathBuf::from(&raw);
                if !is_video_file(&p) {
                    continue;
                }
                let id = format!("j{}", ID_SEQ.fetch_add(1, Ordering::Relaxed));
                let filename = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| raw.clone());
                let (source_info, status, stage, error) = match probe_media(&p) {
                    Ok(info) => (Some(info), "queued".into(), "В очереди".into(), None),
                    Err(e) => (None, "error".into(), "Ошибка анализа".into(), Some(e)),
                };
                let item = JobItem {
                    id: id.clone(),
                    path: source_info
                        .as_ref()
                        .map(|i| i.path.clone())
                        .unwrap_or_else(|| raw.clone()),
                    filename,
                    status,
                    stage,
                    percent: 0.0,
                    fps: 0.0,
                    speed: String::new(),
                    eta_sec: None,
                    source_info,
                    result: None,
                    error,
                };
                {
                    let mut st = mgr.inner.lock().unwrap();
                    st.order.push(id.clone());
                    st.jobs.insert(id, item);
                }
                changed = true;
            }
            if changed {
                mgr.emit_jobs();
            }
        });
    }

    pub fn remove_job(&self, id: &str) {
        {
            let mut st = self.inner.lock().unwrap();
            if let Some(ev) = st.cancels.get(id) {
                ev.store(true, Ordering::Relaxed);
            }
            if let Some(job) = st.jobs.get(id) {
                if job.status != "processing" {
                    st.jobs.remove(id);
                    st.order.retain(|x| x != id);
                }
            }
        }
        self.emit_jobs();
    }

    pub fn cancel_job(&self, id: &str) {
        let st = self.inner.lock().unwrap();
        if let Some(ev) = st.cancels.get(id) {
            ev.store(true, Ordering::Relaxed);
        }
    }

    pub fn clear_finished(&self) {
        {
            let mut st = self.inner.lock().unwrap();
            let keep: Vec<String> = st
                .order
                .iter()
                .filter(|id| {
                    st.jobs
                        .get(*id)
                        .map(|j| j.status == "queued" || j.status == "processing")
                        .unwrap_or(false)
                })
                .cloned()
                .collect();
            st.jobs.retain(|k, _| keep.contains(k));
            st.order = keep;
        }
        self.emit_jobs();
    }

    pub fn start_queue(&self) {
        {
            let mut st = self.inner.lock().unwrap();
            if st.busy {
                return;
            }
            let has_queued = st
                .order
                .iter()
                .any(|id| st.jobs.get(id).map(|j| j.status == "queued").unwrap_or(false));
            if !has_queued {
                return;
            }
            st.busy = true;
        }

        let mgr = self.clone();
        thread::spawn(move || {
            loop {
                let next = {
                    let mut st = mgr.inner.lock().unwrap();
                    let found = st
                        .order
                        .iter()
                        .find(|id| st.jobs.get(*id).map(|j| j.status == "queued").unwrap_or(false))
                        .cloned();
                    if let Some(id) = found {
                        let cancel = Arc::new(AtomicBool::new(false));
                        st.cancels.insert(id.clone(), cancel.clone());
                        let path = if let Some(j) = st.jobs.get_mut(&id) {
                            j.status = "processing".into();
                            j.stage = "Запуск".into();
                            j.path.clone()
                        } else {
                            continue;
                        };
                        let settings = st.settings.clone();
                        Some((id, path, settings, cancel))
                    } else {
                        st.busy = false;
                        None
                    }
                };

                let Some((id, path, settings, cancel)) = next else {
                    mgr.emit_jobs();
                    break;
                };
                mgr.emit_jobs();

                let mgr_prog = mgr.clone();
                let id_prog = id.clone();
                let mut last_emit = Instant::now() - Duration::from_secs(1);

                let res = process_single_file(
                    Path::new(&path),
                    &settings,
                    &cancel,
                    &mut |ev| {
                        {
                            let mut st = mgr_prog.inner.lock().unwrap();
                            if let Some(j) = st.jobs.get_mut(&id_prog) {
                                j.stage = ev.stage.clone();
                                j.percent = ev.percent;
                                j.fps = ev.fps;
                                j.speed = ev.speed.clone();
                                j.eta_sec = ev.eta_sec;
                            }
                        }
                        if ev.percent >= 100.0 || last_emit.elapsed() >= Duration::from_millis(90) {
                            (mgr_prog.emit)(serde_json::json!({
                                "type": "progress",
                                "id": id_prog,
                                "progress": ev,
                            }));
                            last_emit = Instant::now();
                        }
                    },
                );

                {
                    let mut st = mgr.inner.lock().unwrap();
                    st.cancels.remove(&id);
                    if let Some(j) = st.jobs.get_mut(&id) {
                        match res {
                            Ok(r) => {
                                j.status = "done".into();
                                j.stage = "Готово".into();
                                j.percent = 100.0;
                                j.result = Some(r);
                                j.error = None;
                            }
                            Err(e) => {
                                let cancelled = e.to_lowercase().contains("отменена");
                                j.status = if cancelled { "cancelled" } else { "error" }.into();
                                j.stage = if cancelled { "Отменено" } else { "Ошибка" }.into();
                                j.error = Some(e);
                            }
                        }
                    }
                }
                mgr.emit_jobs();
            }
        });
    }
}
