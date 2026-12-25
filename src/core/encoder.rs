use crate::core::probe::{detect_capabilities, is_safe_h264_profile, silent_command, Capabilities, MediaInfo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub stage: String,
    pub percent: f64,
    pub fps: f64,
    pub speed: String,
    pub eta_sec: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncodeSettings {
    pub engine: String,            // auto_smart | x264_master | nvenc_rtx | copy_only
    pub x264_preset: String,       // medium | slow | slower
    pub crf: i32,                  // 12..22
    pub max_bitrate_mbps: i32,     // 8..35
    pub resolution_policy: String, // 1080p_fit | keep
    pub fps_policy: String,        // keep | cap60 | cfr60
    pub deband: bool,
    pub cas_enabled: bool,
    pub cas_strength: f64,
    pub force_bt709: bool,
    pub audio_bitrate_kbps: i32,
    pub loudnorm: bool,
    pub target_lufs: f64,
    pub strip_metadata: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncodeResult {
    pub reencoded_video: bool,
    pub reencoded_audio: bool,
    pub encoder_used: String,
    pub nvenc_fallback: bool,
    pub loudnorm_applied: bool,
}

fn even(v: f64) -> u32 {
    let n = (v.round() as i64).max(2) as u32;
    if n % 2 == 0 { n } else { n - 1 }
}

pub fn compute_target_dims(w: u32, h: u32, policy: &str) -> (u32, u32, bool) {
    if policy != "1080p_fit" || w == 0 || h == 0 {
        return (w, h, false);
    }
    let short = w.min(h);
    if short <= 1080 {
        return (even(w as f64), even(h as f64), w % 2 != 0 || h % 2 != 0);
    }
    let scale = 1080.0 / (short as f64);
    (even(w as f64 * scale), even(h as f64 * scale), true)
}

pub fn decide_action(info: &MediaInfo, s: &EncodeSettings) -> (bool, bool) {
    let filters_on = s.deband || (s.cas_enabled && s.cas_strength > 0.001);
    let (_, _, needs_scale) = compute_target_dims(info.width, info.height, &s.resolution_policy);
    let fps_change = (s.fps_policy == "cap60" && info.r_fps > 60.5)
        || (s.fps_policy == "cfr60" && ((info.r_fps - 60.0).abs() > 0.2 || info.is_vfr));

    if s.engine == "copy_only" {
        let a_ok = info.has_audio && info.audio_codec == "aac" && info.sample_rate == 48000 && info.channels == 2;
        return (false, !a_ok || s.loudnorm);
    }
    if matches!(s.engine.as_str(), "x264_master" | "nvenc_rtx") {
        return (true, true);
    }

    let short = info.width.min(info.height);
    let v_clean = info.video_codec == "h264"
        && is_safe_h264_profile(&info.video_profile)
        && info.pix_fmt == "yuv420p"
        && short <= 1080
        && !info.is_hdr
        && !info.is_vfr
        && !needs_scale
        && !fps_change
        && !filters_on
        && info.video_bitrate_mbps <= (s.max_bitrate_mbps as f64) * 1.15;

    let a_clean = info.has_audio
        && info.audio_codec == "aac"
        && info.sample_rate == 48000
        && info.channels == 2
        && info.audio_bitrate_kbps >= 120.0
        && !s.loudnorm;

    (!v_clean, !a_clean)
}

fn build_video_filters(info: &MediaInfo, s: &EncodeSettings, caps: &Capabilities) -> Vec<String> {
    let mut vf = Vec::new();
    let (out_w, out_h, needs_scale) = compute_target_dims(info.width, info.height, &s.resolution_policy);
    let has = |name: &str| caps.filters.iter().any(|f| f == name);

    if info.is_hdr && has("zscale") && has("tonemap") {
        let sc = if needs_scale {
            format!("w={out_w}:h={out_h}:f=lanczos,")
        } else {
            String::new()
        };
        vf.push(format!(
            "zscale={sc}t=linear:npl=100:rin=limited:r=pc:p=bt2020:m=bt2020nc,format=gbrpf32le,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:p=bt709:r=tv:d=error_diffusion,format=yuv420p"
        ));
    } else {
        if needs_scale {
            vf.push(format!("scale={out_w}:{out_h}:flags=lanczos+accurate_rnd+full_chroma_int"));
        }
        if info.pix_fmt != "yuv420p" {
            vf.push("format=yuv420p".into());
        }
    }

    if s.deband && has("deband") {
        vf.push("deband=1thr=0.02:2thr=0.02:3thr=0.02:blur=1".into());
    }
    if s.cas_enabled && s.cas_strength > 0.001 && has("cas") {
        let st = s.cas_strength.clamp(0.0, 0.6);
        vf.push(format!("cas=strength={st:.2}"));
    }
    if s.force_bt709 {
        vf.push("setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv".into());
    }
    vf
}

fn build_encoder_args(use_nvenc: bool, info: &MediaInfo, s: &EncodeSettings, caps: &Capabilities) -> Vec<String> {
    let fps_target = if s.fps_policy == "cfr60" || (s.fps_policy == "cap60" && info.r_fps > 60.5) {
        60.0
    } else if info.r_fps > 0.0 {
        info.r_fps
    } else {
        60.0
    };
    let keyint = (fps_target * 2.0).round().max(24.0) as i32;
    let min_keyint = (fps_target * 0.5).round().max(12.0) as i32;
    let max_mbps = s.max_bitrate_mbps.clamp(6, 40);
    let crf = s.crf.clamp(10, 28);

    if use_nvenc {
        let mut args = vec![
            "-c:v".into(), "h264_nvenc".into(),
            "-preset".into(), "p7".into(),
            "-tune".into(), "hq".into(),
            "-profile:v".into(), "high".into(),
            "-level:v".into(), "4.2".into(),
            "-pix_fmt".into(), "yuv420p".into(),
            "-multipass".into(), "fullres".into(),
            "-rc".into(), "vbr".into(),
            "-cq".into(), crf.to_string(),
            "-b:v".into(), "0".into(),
            "-maxrate".into(), format!("{max_mbps}M"),
            "-bufsize".into(), format!("{}M", max_mbps * 2),
            "-rc-lookahead".into(), "32".into(),
            "-spatial-aq".into(), "1".into(),
            "-temporal-aq".into(), "1".into(),
            "-aq-strength".into(), "8".into(),
            "-bf".into(), "3".into(),
            "-g".into(), keyint.to_string(),
        ];
        if caps.nvenc_bref_ok {
            args.extend(["-b_ref_mode".into(), "middle".into()]);
        }
        return args;
    }

    let preset = match s.x264_preset.as_str() {
        "medium" | "slow" | "slower" | "fast" | "veryfast" => s.x264_preset.as_str(),
        _ => "slow",
    };
    let params = format!(
        "aq-mode=3:aq-strength=0.85:deblock=-1,-1:psy-rd=1.0,0.15:bframes=3:ref=4:rc-lookahead=60:keyint={keyint}:min-keyint={min_keyint}:scenecut=40:colorprim=bt709:transfer=bt709:colormatrix=bt709"
    );
    vec![
        "-c:v".into(), "libx264".into(),
        "-preset".into(), preset.into(),
        "-profile:v".into(), "high".into(),
        "-level:v".into(), "4.2".into(),
        "-pix_fmt".into(), "yuv420p".into(),
        "-crf".into(), crf.to_string(),
        "-maxrate".into(), format!("{max_mbps}M"),
        "-bufsize".into(), format!("{}M", max_mbps * 2),
        "-x264-params".into(), params,
    ]
}

fn measure_loudnorm(src: &Path, target_lufs: f64, cancel: &Arc<AtomicBool>) -> Option<Value> {
    let mut child = silent_command("ffmpeg")
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(src)
        .args([
            "-vn",
            "-af",
            &format!("loudnorm=I={target_lufs:.1}:TP=-1.0:LRA=11:print_format=json"),
            "-f", "null", "-",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    let mut stderr = String::new();
    let handle = child.stderr.take().map(|err| {
        thread::spawn(move || {
            let mut buf = String::new();
            let _ = std::io::Read::read_to_string(&mut BufReader::new(err), &mut buf);
            buf
        })
    });

    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        thread::sleep(Duration::from_millis(60));
    }

    if let Some(h) = handle {
        if let Ok(s) = h.join() {
            stderr = s;
        }
    }

    let start = stderr.find("{\"input_i\"")
        .or_else(|| stderr.find("{\n\t\"input_i\""))
        .or_else(|| stderr.find("{\r\n\t\"input_i\""))?;
    let end = stderr[start..].find('}')?;
    serde_json::from_str(&stderr[start..start + end + 1]).ok()
}

fn run_ffmpeg_progress(
    args: &[String],
    total_dur: f64,
    stage: &str,
    cancel: &Arc<AtomicBool>,
    progress_offset: f64,
    progress_weight: f64,
    on_progress: &mut dyn FnMut(ProgressEvent),
) -> Result<(i32, String), String> {
    let mut child = silent_command("ffmpeg")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Не удалось запустить ffmpeg: {e}"))?;

    let err_handle = child.stderr.take().map(|err| {
        thread::spawn(move || {
            let reader = BufReader::new(err);
            let mut lines = Vec::new();
            for line in reader.lines().map_while(Result::ok) {
                lines.push(line);
                if lines.len() > 80 {
                    lines.remove(0);
                }
            }
            lines.join("\n")
        })
    });

    let stdout = child.stdout.take().ok_or("Нет stdout от ffmpeg")?;
    let reader = BufReader::new(stdout);
    let mut cur_fps = 0.0f64;
    let mut cur_speed = String::new();
    let mut cur_sec = 0.0f64;
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    for line in reader.lines().map_while(Result::ok) {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Операция отменена.".into());
        }
        let Some((k, v)) = line.trim().split_once('=') else { continue };
        match k {
            "out_time_us" | "out_time_ms" => {
                if let Ok(us) = v.parse::<f64>() {
                    cur_sec = us / 1_000_000.0;
                }
            }
            "fps" => {
                if let Ok(f) = v.parse::<f64>() {
                    cur_fps = f;
                }
            }
            "speed" => cur_speed = v.trim().to_string(),
            "progress" => {
                let is_end = v == "end";
                if is_end || last_emit.elapsed() >= Duration::from_millis(80) {
                    let frac = if is_end {
                        1.0
                    } else if total_dur > 0.0 {
                        (cur_sec / total_dur).clamp(0.0, 0.99)
                    } else {
                        0.0
                    };
                    let pct = ((progress_offset + frac * progress_weight) * 1000.0).round() / 10.0;
                    let eta_sec = cur_speed
                        .strip_suffix('x')
                        .and_then(|x| x.parse::<f64>().ok())
                        .filter(|sp| *sp > 0.01 && total_dur > cur_sec)
                        .map(|sp| (((total_dur - cur_sec) / sp) * 10.0).round() / 10.0);
                    on_progress(ProgressEvent {
                        stage: stage.to_string(),
                        percent: pct,
                        fps: (cur_fps * 10.0).round() / 10.0,
                        speed: cur_speed.clone(),
                        eta_sec,
                    });
                    last_emit = Instant::now();
                }
            }
            _ => {}
        }
    }

    let status = child.wait().map_err(|e| e.to_string())?;
    let stderr = err_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((status.code().unwrap_or(-1), stderr))
}

pub fn master_video(
    src: &Path,
    dst: &Path,
    info: &MediaInfo,
    settings: &EncodeSettings,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(ProgressEvent),
) -> Result<EncodeResult, String> {
    let caps = detect_capabilities();
    if !caps.ffmpeg_ok {
        return Err("ffmpeg/ffprobe не найдены в PATH.".into());
    }

    let (reenc_v, reenc_a) = decide_action(info, settings);
    let use_nvenc = reenc_v && settings.engine == "nvenc_rtx" && caps.nvenc_ok;

    let measured_ln = if reenc_a && settings.loudnorm && info.has_audio {
        on_progress(ProgressEvent {
            stage: "Анализ громкости (EBU R128)".into(),
            percent: 6.0,
            fps: 0.0,
            speed: String::new(),
            eta_sec: None,
        });
        let m = measure_loudnorm(src, settings.target_lufs, cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err("Операция отменена.".into());
        }
        m
    } else {
        None
    };

    let build_args = |nvenc_flag: bool| -> Vec<String> {
        let mut args = vec![
            "-y".into(), "-hide_banner".into(), "-v".into(), "error".into(),
            "-progress".into(), "pipe:1".into(), "-nostats".into(),
            "-i".into(), src.to_string_lossy().into_owned(),
        ];
        let add_silence = !info.has_audio;
        if add_silence {
            args.extend([
                "-f".into(), "lavfi".into(),
                "-i".into(), "anullsrc=channel_layout=stereo:sample_rate=48000".into(),
            ]);
        }
        args.extend([
            "-map".into(), "0:v:0".into(),
            "-map".into(), if add_silence { "1:a:0" } else { "0:a:0" }.into(),
        ]);

        if reenc_v {
            let vf = build_video_filters(info, settings, caps);
            if !vf.is_empty() {
                args.extend(["-vf".into(), vf.join(",")]);
            }
            if settings.fps_policy == "cfr60" || (settings.fps_policy == "cap60" && info.r_fps > 60.5) {
                args.extend(["-fps_mode".into(), "cfr".into(), "-r".into(), "60".into()]);
            } else if info.is_vfr {
                let target = (info.r_fps.round() as i32).clamp(24, 120);
                args.extend(["-fps_mode".into(), "cfr".into(), "-r".into(), target.to_string()]);
            }
            args.extend(build_encoder_args(nvenc_flag, info, settings, caps));
            if settings.force_bt709 {
                args.extend([
                    "-color_primaries".into(), "bt709".into(),
                    "-color_trc".into(), "bt709".into(),
                    "-colorspace".into(), "bt709".into(),
                    "-color_range".into(), "tv".into(),
                ]);
            }
        } else {
            args.extend(["-c:v".into(), "copy".into()]);
        }

        if add_silence {
            args.extend([
                "-c:a".into(), "aac".into(),
                "-ar".into(), "48000".into(),
                "-ac".into(), "2".into(),
                "-b:a".into(), "128k".into(),
                "-shortest".into(),
            ]);
        } else if reenc_a {
            if let Some(m) = &measured_ln {
                let str_val = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or("0");
                args.extend([
                    "-af".into(),
                    format!(
                        "loudnorm=I={:.1}:TP=-1.0:LRA=11:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true",
                        settings.target_lufs,
                        str_val("input_i"),
                        str_val("input_tp"),
                        str_val("input_lra"),
                        str_val("input_thresh"),
                        str_val("target_offset"),
                    ),
                ]);
            } else if settings.loudnorm {
                args.extend([
                    "-af".into(),
                    format!("loudnorm=I={:.1}:TP=-1.0:LRA=11", settings.target_lufs),
                ]);
            }
            args.extend([
                "-c:a".into(), "aac".into(),
                "-aac_coder".into(), "twoloop".into(),
                "-ar".into(), "48000".into(),
                "-ac".into(), "2".into(),
                "-b:a".into(), format!("{}k", settings.audio_bitrate_kbps),
            ]);
        } else {
            args.extend(["-c:a".into(), "copy".into()]);
        }

        if settings.strip_metadata {
            args.extend(["-map_metadata".into(), "-1".into()]);
        }

        args.extend([
            "-movflags".into(), "+faststart".into(),
            "-metadata:s:v".into(), "handler_name=VideoHandler".into(),
            "-metadata:s:a".into(), "handler_name=SoundHandler".into(),
            dst.to_string_lossy().into_owned(),
        ]);
        args
    };

    let mut label = if !reenc_v {
        "Stream Copy (0% потерь)".to_string()
    } else if use_nvenc {
        "RTX NVENC p7 HQ".to_string()
    } else {
        format!("libx264 {} CRF {}", settings.x264_preset, settings.crf)
    };

    let stage = if reenc_v {
        format!("Мастеринг: {label}")
    } else if reenc_a {
        "Переупаковка аудио и faststart".to_string()
    } else {
        "Чистая переупаковка (faststart)".to_string()
    };

    let offset = if measured_ln.is_some() { 0.12 } else { 0.04 };
    let weight = if measured_ln.is_some() { 0.72 } else { 0.80 };

    let (mut rc, mut stderr) = run_ffmpeg_progress(
        &build_args(use_nvenc), info.duration, &stage, cancel, offset, weight, on_progress,
    )?;

    let mut fallback = false;
    if rc != 0 && use_nvenc && !cancel.load(Ordering::Relaxed) {
        fallback = true;
        label = format!("libx264 {} CRF {} (fallback)", settings.x264_preset, settings.crf);
        let res = run_ffmpeg_progress(
            &build_args(false), info.duration, &format!("Мастеринг: {label}"), cancel, offset, weight, on_progress,
        )?;
        rc = res.0;
        stderr = res.1;
    }

    if rc != 0 {
        return Err(format!("Ошибка FFmpeg (код {rc}): {stderr}"));
    }

    Ok(EncodeResult {
        reencoded_video: reenc_v,
        reencoded_audio: reenc_a || !info.has_audio,
        encoder_used: label,
        nvenc_fallback: fallback,
        loudnorm_applied: reenc_a && settings.loudnorm && info.has_audio,
    })
}
