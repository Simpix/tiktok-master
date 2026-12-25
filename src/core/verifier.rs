use crate::core::mp4;
use crate::core::probe::{is_safe_h264_profile, probe_media, silent_command, MediaInfo};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QaCheck {
    pub id: String,
    pub label: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QaReport {
    pub all_ok: bool,
    pub passed: usize,
    pub total: usize,
    pub checks: Vec<QaCheck>,
    pub output_info: Option<MediaInfo>,
}

fn mk(id: &str, label: &str, ok: bool, detail: String) -> QaCheck {
    QaCheck {
        id: id.into(),
        label: label.into(),
        ok,
        detail,
    }
}

pub fn verify_output(
    out_path: &Path,
    source_path: Option<&Path>,
    reencoded_video: bool,
    reencoded_audio: bool,
) -> QaReport {
    let mut checks = Vec::with_capacity(5);

    // 1. faststart layout
    match mp4::read_top_boxes(out_path) {
        Ok((tops, _)) => {
            let fs_ok = mp4::is_faststart(&tops);
            let layout = tops
                .iter()
                .take(6)
                .map(|b| b.type_str())
                .collect::<Vec<_>>()
                .join(" -> ");
            checks.push(mk(
                "faststart",
                "Контейнер faststart",
                fs_ok,
                if fs_ok {
                    layout
                } else {
                    format!("moov не в начале ({layout})")
                },
            ));
        }
        Err(e) => checks.push(mk("faststart", "Контейнер faststart", false, e)),
    }

    // 2. TikTok ingest compatibility
    let info = probe_media(out_path).ok();
    if let Some(ref i) = info {
        let short = i.width.min(i.height);
        let ok = i.has_video
            && i.video_codec == "h264"
            && is_safe_h264_profile(&i.video_profile)
            && i.pix_fmt == "yuv420p"
            && short <= 1080
            && i.has_audio
            && i.audio_codec == "aac"
            && i.sample_rate == 48000
            && i.channels == 2;
        let color = if i.is_bt709 {
            "BT.709"
        } else if !i.color_primaries.is_empty() {
            i.color_primaries.as_str()
        } else {
            "untagged"
        };
        let detail = format!(
            "{}x{} · {:.0} fps · {:.1} Мбит/с · H.264 {} · {} · AAC {} кГц",
            i.width,
            i.height,
            i.r_fps,
            i.video_bitrate_mbps,
            i.video_profile,
            color,
            i.sample_rate / 1000
        );
        checks.push(mk("ingest", "Совместимость TikTok", ok, detail));
    } else {
        checks.push(mk(
            "ingest",
            "Совместимость TikTok",
            false,
            "Не удалось прочитать выходной файл".into(),
        ));
    }

    // 3. Video SHA-256
    if let (Some(src), false) = (source_path, reencoded_video) {
        match (mp4::hash_first_track(src, b"vide"), mp4::hash_first_track(out_path, b"vide")) {
            (Some((sn, sh)), Some((on, oh))) => {
                let ok = sn == on && sh == oh;
                let detail = if ok {
                    format!("100% бит-в-бит ({on} кадров · {})", &oh[..12])
                } else {
                    format!("Несовпадение: src={} out={}", &sh[..10], &oh[..10])
                };
                checks.push(mk("video_sha", "Видео без потерь", ok, detail));
            }
            _ => checks.push(mk(
                "video_sha",
                "Видео без потерь",
                false,
                "Ошибка подсчёта SHA-256 видео".into(),
            )),
        }
    } else if let Some((on, oh)) = mp4::hash_first_track(out_path, b"vide") {
        checks.push(mk(
            "video_sha",
            "Видеопоток",
            true,
            format!("Перекодировано ({on} кадров · {})", &oh[..12]),
        ));
    } else {
        checks.push(mk("video_sha", "Видеопоток", false, "Хэш недоступен".into()));
    }

    // 4. Audio SHA-256 / codec check
    if let (Some(src), false) = (source_path, reencoded_audio) {
        match (mp4::hash_first_track(src, b"soun"), mp4::hash_first_track(out_path, b"soun")) {
            (Some((sn, sh)), Some((on, oh))) => {
                let ok = sn == on && sh == oh;
                let detail = if ok {
                    format!("100% бит-в-бит ({on} пакетов · {})", &oh[..12])
                } else {
                    format!("Отличается: src={} out={}", &sh[..10], &oh[..10])
                };
                checks.push(mk("audio_sha", "Аудиопоток", ok, detail));
            }
            _ => checks.push(mk(
                "audio_sha",
                "Аудиопоток",
                false,
                "Ошибка подсчёта SHA-256 аудио".into(),
            )),
        }
    } else {
        let oa = mp4::hash_first_track(out_path, b"soun");
        let ok = info
            .as_ref()
            .map(|i| i.has_audio && i.audio_codec == "aac" && oa.is_some())
            .unwrap_or(false);
        let br = info
            .as_ref()
            .map(|i| format!("{:.0} kbps", i.audio_bitrate_kbps))
            .unwrap_or_default();
        checks.push(mk(
            "audio_sha",
            "Аудиопоток",
            ok,
            if ok {
                format!("AAC-LC 48 кГц стерео {br}")
            } else {
                "Аудиопоток повреждён".into()
            },
        ));
    }

    // 5. Full ffmpeg decode verification
    match silent_command("ffmpeg")
        .args([
            "-hide_banner", "-v", "error", "-i",
        ])
        .arg(out_path)
        .args(["-map", "0:v:0", "-map", "0:a:0", "-f", "null", "-"])
        .output()
    {
        Ok(res) => {
            let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
            let ok = res.status.success() && err.is_empty();
            checks.push(mk(
                "decode",
                "Декодирование",
                ok,
                if ok {
                    "0 ошибок видео и звука".into()
                } else {
                    err.chars().take(200).collect()
                },
            ));
        }
        Err(e) => checks.push(mk("decode", "Декодирование", false, e.to_string())),
    }

    let passed = checks.iter().filter(|c| c.ok).count();
    let total = checks.len();
    QaReport {
        all_ok: passed == total,
        passed,
        total,
        checks,
        output_info: info,
    }
}
