use crate::core::mp4;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn silent_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    pub ffmpeg_ok: bool,
    pub nvenc_ok: bool,
    pub nvenc_bref_ok: bool,
    pub gpu_name: String,
    pub filters: Vec<String>,
}

static CAPS_CACHE: OnceLock<Capabilities> = OnceLock::new();

pub fn detect_capabilities() -> &'static Capabilities {
    CAPS_CACHE.get_or_init(|| {
        let ffmpeg_ok = silent_command("ffmpeg")
            .args(["-version"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
            && silent_command("ffprobe")
                .args(["-version"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

        let mut nvenc_ok = false;
        let mut nvenc_bref_ok = false;
        let mut filters = Vec::new();

        if ffmpeg_ok {
            nvenc_ok = silent_command("ffmpeg")
                .args([
                    "-hide_banner", "-v", "error",
                    "-f", "lavfi", "-i", "color=c=black:s=256x256:r=30:d=0.1",
                    "-c:v", "h264_nvenc", "-preset", "p7", "-tune", "hq",
                    "-multipass", "fullres", "-rc", "vbr", "-cq", "18",
                    "-b:v", "0", "-spatial-aq", "1", "-temporal-aq", "1",
                    "-pix_fmt", "yuv420p", "-f", "null", "-",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

            if nvenc_ok {
                nvenc_bref_ok = silent_command("ffmpeg")
                    .args([
                        "-hide_banner", "-v", "error",
                        "-f", "lavfi", "-i", "color=c=black:s=256x256:r=30:d=0.1",
                        "-c:v", "h264_nvenc", "-preset", "p7", "-tune", "hq",
                        "-multipass", "fullres", "-rc", "vbr", "-cq", "18",
                        "-b:v", "0", "-bf", "3", "-b_ref_mode", "middle",
                        "-pix_fmt", "yuv420p", "-f", "null", "-",
                    ])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
            }

            if let Ok(out) = silent_command("ffmpeg")
                .args(["-hide_banner", "-filters"])
                .output()
            {
                let text = String::from_utf8_lossy(&out.stdout);
                for f in ["cas", "deband", "zscale", "tonemap", "loudnorm"] {
                    if text.contains(&format!(" {f} ")) {
                        filters.push(f.to_string());
                    }
                }
            }
        }

        let gpu_name = silent_command("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "(Get-CimInstance Win32_VideoController | Where-Object { $_.Name -notmatch 'Virtual|Basic|RDP' } | Select-Object -First 1 -ExpandProperty Name)",
            ])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "CPU".to_string());

        Capabilities {
            ffmpeg_ok,
            nvenc_ok,
            nvenc_bref_ok,
            gpu_name,
            filters,
        }
    })
}

pub fn is_safe_h264_profile(profile: &str) -> bool {
    matches!(
        profile.to_ascii_lowercase().as_str(),
        "baseline" | "constrained baseline" | "main" | "high"
    )
}

fn parse_frac(val: Option<&str>) -> f64 {
    let Some(s) = val else { return 0.0 };
    if s.is_empty() || s == "0/0" || s == "N/A" {
        return 0.0;
    }
    if let Some((a, b)) = s.split_once('/') {
        let num: f64 = a.parse().unwrap_or(0.0);
        let den: f64 = b.parse().unwrap_or(0.0);
        if den.abs() > f64::EPSILON {
            return num / den;
        }
        return 0.0;
    }
    s.parse().unwrap_or(0.0)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaInfo {
    pub path: String,
    pub filename: String,
    pub file_size: u64,
    pub container: String,
    pub duration: f64,
    pub total_bitrate_mbps: f64,
    pub has_video: bool,
    pub has_audio: bool,
    pub video_codec: String,
    pub video_profile: String,
    pub video_level: i64,
    pub pix_fmt: String,
    pub is_10bit: bool,
    pub width: u32,
    pub height: u32,
    pub r_fps: f64,
    pub avg_fps: f64,
    pub is_vfr: bool,
    pub video_bitrate_mbps: f64,
    pub nb_video_frames: u64,
    pub color_space: String,
    pub color_transfer: String,
    pub color_primaries: String,
    pub color_range: String,
    pub is_hdr: bool,
    pub is_bt709: bool,
    pub audio_codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub audio_bitrate_kbps: f64,
    pub faststart: bool,
    pub clean_mp4_layout: bool,
    pub box_summary: Vec<String>,
    pub recommendation: String,
    pub recommendation_reason: String,
    pub issues: Vec<String>,
}

pub fn probe_media(path: &Path) -> Result<MediaInfo, String> {
    if !path.exists() {
        return Err(format!("Файл не найден: {}", path.display()));
    }
    let out = silent_command("ffprobe")
        .args([
            "-v", "error", "-print_format", "json",
            "-show_format", "-show_streams",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("Не удалось запустить ffprobe: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "ffprobe не прочитал файл: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let json: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Ошибка разбора JSON ffprobe: {e}"))?;

    let fmt = json.get("format");
    let streams = json
        .get("streams")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let file_size = path.metadata().map(|m| m.len()).unwrap_or(0);
    let abs_path = std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string();

    let duration = fmt
        .and_then(|f| f.get("duration"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    let total_br = fmt
        .and_then(|f| f.get("bit_rate"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    let mut info = MediaInfo {
        path: abs_path,
        filename: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        file_size,
        container: fmt
            .and_then(|f| f.get("format_name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        duration,
        total_bitrate_mbps: ((total_br / 1_000_000.0) * 100.0).round() / 100.0,
        ..Default::default()
    };

    let vstream = streams.iter().find(|s| {
        s.get("codec_type").and_then(|v| v.as_str()) == Some("video")
            && s.get("disposition")
                .and_then(|d| d.get("attached_pic"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                == 0
    });
    let astream = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(|v| v.as_str()) == Some("audio"));

    if let Some(vs) = vstream {
        info.has_video = true;
        info.video_codec = vs
            .get("codec_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        info.video_profile = vs
            .get("profile")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        info.video_level = vs.get("level").and_then(|v| v.as_i64()).unwrap_or(0);
        info.pix_fmt = vs
            .get("pix_fmt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        info.is_10bit = ["10", "12", "p010"]
            .iter()
            .any(|k| info.pix_fmt.contains(k));
        info.width = vs.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        info.height = vs.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        info.r_fps = (parse_frac(vs.get("r_frame_rate").and_then(|v| v.as_str())) * 1000.0).round() / 1000.0;
        info.avg_fps = (parse_frac(vs.get("avg_frame_rate").and_then(|v| v.as_str())) * 1000.0).round() / 1000.0;
        info.is_vfr = info.r_fps > 0.0
            && info.avg_fps > 0.0
            && (info.r_fps - info.avg_fps).abs() / info.r_fps > 0.015;
        let mut v_br = vs
            .get("bit_rate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        if v_br == 0.0 && info.duration > 0.0 {
            v_br = (info.file_size as f64 * 8.0) / info.duration;
        }
        info.video_bitrate_mbps = ((v_br / 1_000_000.0) * 100.0).round() / 100.0;
        info.nb_video_frames = vs
            .get("nb_frames")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        info.color_space = vs.get("color_space").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
        info.color_transfer = vs.get("color_transfer").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
        info.color_primaries = vs.get("color_primaries").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
        info.color_range = vs.get("color_range").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
        info.is_hdr = matches!(info.color_transfer.as_str(), "smpte2084" | "arib-std-b67")
            || info.color_primaries == "bt2020"
            || info.color_space.contains("bt2020");
        info.is_bt709 = info.color_primaries == "bt709"
            && info.color_transfer == "bt709"
            && info.color_space == "bt709";
    }

    if let Some(a) = astream {
        info.has_audio = true;
        info.audio_codec = a.get("codec_name").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
        info.sample_rate = a
            .get("sample_rate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        info.channels = a.get("channels").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let a_br = a
            .get("bit_rate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        info.audio_bitrate_kbps = ((a_br / 1000.0) * 10.0).round() / 10.0;
    }

    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "m4v") {
            if let Ok((tops, _)) = mp4::read_top_boxes(path) {
                info.box_summary = tops.iter().take(12).map(|b| b.type_str()).collect();
                info.faststart = mp4::is_faststart(&tops);
                info.clean_mp4_layout = mp4::load_moov_tree(path).is_ok();
            }
        }
    }

    if !info.has_video {
        info.issues.push("Видеодорожка не найдена".into());
        info.recommendation = "unsupported".into();
        return Ok(info);
    }

    let short = info.width.min(info.height);
    let video_safe = info.video_codec == "h264"
        && is_safe_h264_profile(&info.video_profile)
        && info.pix_fmt == "yuv420p"
        && short <= 1080
        && !info.is_hdr
        && !info.is_vfr;

    let audio_safe = info.has_audio
        && info.audio_codec == "aac"
        && info.sample_rate == 48000
        && info.channels == 2
        && info.audio_bitrate_kbps >= 120.0;

    if info.video_codec != "h264" {
        info.issues.push(format!("Кодек {} -> нужен H.264", info.video_codec.to_uppercase()));
    }
    if info.is_10bit {
        info.issues.push(format!("10-bit ({}) -> нужен 8-bit yuv420p", info.pix_fmt));
    }
    if short > 1080 {
        info.issues.push(format!("{}x{} -> оптимально 1080p", info.width, info.height));
    }
    if info.is_hdr {
        info.issues.push("HDR -> нужен тонмаппинг BT.709 SDR".into());
    } else if !info.is_bt709 {
        info.issues.push("Не прописаны теги цвета BT.709".into());
    }
    if info.is_vfr {
        info.issues.push("Плавающий FPS (VFR)".into());
    }
    if info.has_audio {
        if info.audio_codec != "aac" {
            info.issues.push(format!("Звук {} -> нужен AAC-LC 48 кГц", info.audio_codec.to_uppercase()));
        } else if info.sample_rate != 48000 || info.channels != 2 {
            info.issues.push(format!("Звук {} Гц / {} кан. -> 48 кГц стерео", info.sample_rate, info.channels));
        }
    } else {
        info.issues.push("Нет звука (будет добавлена тишина)".into());
    }
    if !info.faststart {
        info.issues.push("Нет +faststart (moov в конце)".into());
    }

    if video_safe && audio_safe && info.clean_mp4_layout && info.faststart && info.is_bt709 {
        info.recommendation = "stream_copy".into();
        info.recommendation_reason = "Уже эталон — копия без пережатия".into();
    } else if video_safe {
        info.recommendation = "remux_audio".into();
        info.recommendation_reason = "Видео без потерь, правка звука/контейнера".into();
    } else {
        info.recommendation = "video_master_encode".into();
        info.recommendation_reason = "Полный мастеринг H.264 High 4.2 + BT.709".into();
    }

    Ok(info)
}
