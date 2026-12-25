use crate::core::encoder::{master_video, EncodeResult, EncodeSettings, ProgressEvent};
use crate::core::probe::{detect_capabilities, is_safe_h264_profile, probe_media, Capabilities, MediaInfo};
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
    pub profile: String,     // autopilot | anime_max | fast_gpu | custom
    pub auto_start: bool,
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
            profile: "autopilot".into(),
            auto_start: true,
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

fn capitalize_ru(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn join_ru_list(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} и {}", items[0], items[1]),
        _ => {
            let last = &items[items.len() - 1];
            let head = items[..items.len() - 1].join(", ");
            format!("{head} и {last}")
        }
    }
}

pub fn resolve_effective_settings(
    settings: &AppSettings,
    info: &MediaInfo,
    caps: &Capabilities,
) -> (EncodeSettings, String) {
    match settings.profile.as_str() {
        "anime_max" => {
            let enc = EncodeSettings {
                engine: "x264_master".into(),
                x264_preset: "slow".into(),
                crf: 14,
                max_bitrate_mbps: 22,
                resolution_policy: "1080p_fit".into(),
                fps_policy: "keep".into(),
                deband: true,
                cas_enabled: true,
                cas_strength: 0.20,
                force_bt709: true,
                audio_bitrate_kbps: 256,
                loudnorm: true,
                target_lufs: -14.0,
                strip_metadata: settings.strip_metadata,
            };
            (
                enc,
                "Максимум чёткости для аниме: ровные тёмные сцены, лёгкая резкость и идеальная громкость".into(),
            )
        }
        "fast_gpu" => {
            let use_gpu = caps.nvenc_ok;
            let enc = EncodeSettings {
                engine: if use_gpu { "nvenc_rtx" } else { "x264_master" }.into(),
                x264_preset: "medium".into(),
                crf: 16,
                max_bitrate_mbps: 20,
                resolution_policy: "1080p_fit".into(),
                fps_policy: "keep".into(),
                deband: false,
                cas_enabled: false,
                cas_strength: 0.0,
                force_bt709: true,
                audio_bitrate_kbps: 256,
                loudnorm: false,
                target_lufs: -14.0,
                strip_metadata: settings.strip_metadata,
            };
            let summary = if use_gpu {
                "Быстрая обработка на видеокарте с высоким качеством"
            } else {
                "Быстрая обработка с высоким качеством"
            };
            (enc, summary.into())
        }
        "custom" => {
            let enc = settings.to_encode_settings();
            let summary = match enc.engine.as_str() {
                "copy_only" => "Свои настройки: без пережатия видео",
                "nvenc_rtx" => "Свои настройки: быстрое кодирование на видеокарте",
                "x264_master" => "Свои настройки: ручной эталон x264",
                _ => "Свои настройки обработки",
            };
            (enc, summary.into())
        }
        _ => {
            // "autopilot" (default)
            let short = info.width.min(info.height);
            let v_clean = info.video_codec == "h264"
                && is_safe_h264_profile(&info.video_profile)
                && info.pix_fmt == "yuv420p"
                && short <= 1080
                && !info.is_hdr
                && !info.is_vfr
                && info.video_bitrate_mbps <= 23.0;
            let a_clean = info.has_audio
                && info.audio_codec == "aac"
                && info.sample_rate == 48000
                && info.channels == 2
                && info.audio_bitrate_kbps >= 120.0;

            if v_clean && a_clean && info.is_bt709 && info.faststart && info.clean_mp4_layout {
                let enc = EncodeSettings {
                    engine: "copy_only".into(),
                    x264_preset: "slow".into(),
                    crf: 15,
                    max_bitrate_mbps: 20,
                    resolution_policy: "keep".into(),
                    fps_policy: "keep".into(),
                    deband: false,
                    cas_enabled: false,
                    cas_strength: 0.0,
                    force_bt709: false,
                    audio_bitrate_kbps: 256,
                    loudnorm: false,
                    target_lufs: -14.0,
                    strip_metadata: settings.strip_metadata,
                };
                return (
                    enc,
                    "Видео уже отличное — сохраним без пережатия, поправим только контейнер".into(),
                );
            }

            if v_clean {
                let enc = EncodeSettings {
                    engine: "copy_only".into(),
                    x264_preset: "slow".into(),
                    crf: 15,
                    max_bitrate_mbps: 20,
                    resolution_policy: "keep".into(),
                    fps_policy: "keep".into(),
                    deband: false,
                    cas_enabled: false,
                    cas_strength: 0.0,
                    force_bt709: false,
                    audio_bitrate_kbps: 256,
                    loudnorm: false,
                    target_lufs: -14.0,
                    strip_metadata: settings.strip_metadata,
                };
                let summary = if !a_clean {
                    "Картинку не трогаем — улучшим только звук и ускорим загрузку"
                } else {
                    "Картинку не трогаем — аккуратно пересоберём файл для быстрой загрузки"
                };
                return (enc, summary.into());
            }

            let is_long = info.duration > 90.0;
            let use_nvenc = is_long && caps.nvenc_ok;
            let auto_deband = info.is_10bit || info.video_bitrate_mbps >= 18.0;

            let enc = EncodeSettings {
                engine: if use_nvenc { "nvenc_rtx" } else { "x264_master" }.into(),
                x264_preset: if is_long { "medium" } else { "slow" }.into(),
                crf: 15,
                max_bitrate_mbps: 20,
                resolution_policy: "1080p_fit".into(),
                fps_policy: "keep".into(),
                deband: auto_deband,
                cas_enabled: false,
                cas_strength: 0.0,
                force_bt709: true,
                audio_bitrate_kbps: 256,
                loudnorm: false,
                target_lufs: -14.0,
                strip_metadata: settings.strip_metadata,
            };

            let mut parts: Vec<String> = Vec::new();
            if short > 1080 {
                let res_label = if short >= 2000 {
                    "4K".to_string()
                } else if short >= 1400 {
                    "2K".to_string()
                } else {
                    format!("{}×{}", info.width, info.height)
                };
                parts.push(format!("уменьшим {res_label} → 1080p"));
            }
            if info.is_hdr {
                parts.push("переведём HDR в сочный цвет".into());
            } else if !info.is_bt709 && parts.len() < 3 {
                parts.push("выровняем цвет".into());
            }
            if info.video_codec != "h264" && parts.len() < 3 {
                parts.push("переведём в формат для TikTok".into());
            }
            if info.is_vfr && parts.len() < 3 {
                parts.push("сделаем кадры ровными".into());
            }
            if auto_deband && parts.len() < 3 {
                parts.push("сгладим тёмные сцены".into());
            }
            if !a_clean && parts.len() < 3 {
                parts.push(if info.has_audio {
                    "улучшим звук".into()
                } else {
                    "добавим тишину вместо отсутствующего звука".into()
                });
            }
            if info.r_fps >= 58.0 && !info.is_vfr {
                parts.push("сохраним 60 кадров/с".into());
            }

            let summary = if parts.is_empty() {
                "Подберём оптимальное качество и ускорим загрузку".into()
            } else {
                capitalize_ru(&join_ru_list(&parts))
            };
            (enc, summary)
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
    pub plan_summary: String,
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
    let (enc_settings, plan_summary) =
        resolve_effective_settings(settings, &src_info, detect_capabilities());
    let enc = master_video(
        src,
        &out_path,
        &src_info,
        &enc_settings,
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
        plan_summary,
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
    pub plan_summary: String,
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
        let mut jobs_updated = false;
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
                let caps = detect_capabilities();
                let cur_settings = st.settings.clone();
                for j in st.jobs.values_mut() {
                    if j.status == "queued" {
                        if let Some(info) = &j.source_info {
                            let (_, summary) = resolve_effective_settings(&cur_settings, info, caps);
                            j.plan_summary = summary;
                            jobs_updated = true;
                        }
                    }
                }
            }
            st.settings.clone()
        };
        (self.emit)(serde_json::json!({
            "type": "settings",
            "settings": updated,
        }));
        if jobs_updated {
            self.emit_jobs();
        }
        updated
    }

    pub fn add_paths_async(&self, paths: Vec<String>) {
        let mgr = self.clone();
        thread::spawn(move || {
            let mut changed = false;
            let mut queued_any = false;
            let caps = detect_capabilities();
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
                let cur_settings = mgr.inner.lock().unwrap().settings.clone();
                let (source_info, status, stage, plan_summary, error) = match probe_media(&p) {
                    Ok(info) => {
                        let (_, summary) = resolve_effective_settings(&cur_settings, &info, caps);
                        queued_any = true;
                        (Some(info), "queued".into(), "В очереди".into(), summary, None)
                    }
                    Err(e) => (None, "error".into(), "Ошибка анализа".into(), String::new(), Some(e)),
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
                    plan_summary,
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
            if queued_any {
                let auto_start = mgr.inner.lock().unwrap().settings.auto_start;
                if auto_start {
                    mgr.start_queue();
                }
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
                                j.plan_summary = r.plan_summary.clone();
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
