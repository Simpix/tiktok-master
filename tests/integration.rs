use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tiktok_master::core::encoder::decide_action;
use tiktok_master::core::pipeline::{process_single_file, AppSettings};
use tiktok_master::core::probe::{detect_capabilities, probe_media};

fn temp_dir(name: &str) -> PathBuf {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("tm_rs_{name}_{ts}"));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make_video(
    dst: &PathBuf,
    size: &str,
    fps: u32,
    dur: &str,
    pix_fmt: &str,
    vcodec: &str,
    acodec: &str,
    ar: &str,
    bt709: bool,
    faststart: bool,
) {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y", "-v", "error",
        "-f", "lavfi", "-i", &format!("testsrc2=size={size}:rate={fps}:duration={dur}"),
        "-f", "lavfi", "-i", &format!("sine=frequency=440:sample_rate={ar}:duration={dur}"),
        "-c:v", vcodec, "-pix_fmt", pix_fmt,
    ]);
    if vcodec == "libx264" {
        cmd.args(["-profile:v", "high", "-level:v", "4.2", "-crf", "22"]);
    }
    if bt709 {
        cmd.args(["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"]);
    }
    cmd.args(["-c:a", acodec, "-ac", "2", "-ar", ar]);
    if acodec == "aac" {
        cmd.args(["-b:a", "192k"]);
    }
    if faststart {
        cmd.args(["-movflags", "+faststart"]);
    }
    cmd.arg(dst);
    let status = cmd.status().expect("ffmpeg spawn failed");
    assert!(status.success(), "ffmpeg fixture failed");
}

#[test]
fn test_capabilities() {
    let caps = detect_capabilities();
    assert!(caps.ffmpeg_ok, "ffmpeg/ffprobe must be in PATH");
    println!("  [caps] GPU={} NVENC={} bref={}", caps.gpu_name, caps.nvenc_ok, caps.nvenc_bref_ok);
}

#[test]
fn test_auto_smart_zero_reencode() {
    let td = temp_dir("smart");
    let src = td.join("clean.mp4");
    make_video(&src, "1080x1920", 60, "0.8", "yuv420p", "libx264", "aac", "48000", true, true);
    let info = probe_media(&src).unwrap();
    let s = AppSettings {
        engine: "auto_smart".into(),
        output_dir: td.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let (re_v, re_a) = decide_action(&info, &s.to_encode_settings());
    assert!(!re_v && !re_a, "Clean H.264/AAC should stream copy");

    let cancel = Arc::new(AtomicBool::new(false));
    let res = process_single_file(&src, &s, &cancel, &mut |_| {}).unwrap();
    assert!(res.qa.all_ok, "QA failed: {:?}", res.qa.checks);
    assert!(res.qa.checks[2].detail.contains("100% бит-в-бит"));
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn test_x264_anime_master_4k_10bit() {
    let td = temp_dir("x264");
    let src = td.join("anime.mov");
    make_video(&src, "2160x3840", 60, "0.5", "yuv420p10le", "libx265", "pcm_s16le", "44100", false, false);
    let s = AppSettings {
        engine: "x264_master".into(),
        x264_preset: "medium".into(),
        crf: 15,
        max_bitrate_mbps: 20,
        deband: true,
        cas_enabled: true,
        cas_strength: 0.25,
        loudnorm: true,
        force_bt709: true,
        output_dir: td.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let res = process_single_file(&src, &s, &cancel, &mut |_| {}).unwrap();
    assert!(res.qa.all_ok, "QA failed: {:?}", res.qa.checks);
    let out_info = res.qa.output_info.unwrap();
    assert_eq!(out_info.width, 1080);
    assert_eq!(out_info.height, 1920);
    assert_eq!(out_info.pix_fmt, "yuv420p");
    assert!(out_info.is_bt709);
    assert_eq!(out_info.sample_rate, 48000);
    assert!(res.encoder.loudnorm_applied);
    let _ = std::fs::remove_dir_all(&td);
}

#[test]
fn test_nvenc_rtx_master() {
    let caps = detect_capabilities();
    if !caps.nvenc_ok {
        return;
    }
    let td = temp_dir("nvenc");
    let src = td.join("raw.mp4");
    make_video(&src, "1080x1920", 60, "0.6", "yuv420p", "libx264", "aac", "48000", false, true);
    let s = AppSettings {
        engine: "nvenc_rtx".into(),
        crf: 16,
        max_bitrate_mbps: 20,
        force_bt709: true,
        output_dir: td.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let res = process_single_file(&src, &s, &cancel, &mut |_| {}).unwrap();
    assert!(res.qa.all_ok, "QA failed: {:?}", res.qa.checks);
    assert!(res.encoder.encoder_used.contains("NVENC"));
    let _ = std::fs::remove_dir_all(&td);
}
