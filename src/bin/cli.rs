use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tiktok_master::core::pipeline::{load_settings, process_single_file, save_settings};
use tiktok_master::core::probe::detect_capabilities;
use tiktok_master::core::verifier::verify_output;
use tiktok_master::APP_VERSION;

fn print_usage() {
    println!("TikTokMaster CLI v{APP_VERSION}");
    println!("Использование: tiktok-master-cli [опции] <видео1> [видео2 ...]");
    println!("  --profile <autopilot|anime_max|fast_gpu|custom>");
    println!("  --engine <auto_smart|x264_master|nvenc_rtx|copy_only>");
    println!("  --preset <medium|slow|slower>");
    println!("  --crf <12..22>");
    println!("  --max-mbps <8..35>");
    println!("  --res <1080p_fit|keep>");
    println!("  --fps <keep|cap60|cfr60>");
    println!("  --deband");
    println!("  --cas <0.0..0.6>");
    println!("  --loudnorm");
    println!("  --out-dir <путь>");
    println!("  --suffix <суффикс>");
    println!("  --verify-only");
    println!("  --save-defaults");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return;
    }

    let mut settings = load_settings();
    let mut files = Vec::new();
    let mut verify_only = false;
    let mut save_defaults = false;
    let mut i = 0usize;

    while i < args.len() {
        match args[i].as_str() {
            "--profile" => {
                i += 1;
                if let Some(v) = args.get(i) { settings.profile = v.clone(); }
            }
            "--engine" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    settings.engine = v.clone();
                    settings.profile = "custom".into();
                }
            }
            "--preset" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    settings.x264_preset = v.clone();
                    settings.profile = "custom".into();
                }
            }
            "--crf" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    settings.crf = v;
                    settings.profile = "custom".into();
                }
            }
            "--max-mbps" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    settings.max_bitrate_mbps = v;
                    settings.profile = "custom".into();
                }
            }
            "--res" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    settings.resolution_policy = v.clone();
                    settings.profile = "custom".into();
                }
            }
            "--fps" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    settings.fps_policy = v.clone();
                    settings.profile = "custom".into();
                }
            }
            "--deband" => {
                settings.deband = true;
                settings.profile = "custom".into();
            }
            "--cas" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse::<f64>().ok()) {
                    settings.cas_enabled = v > 0.0;
                    settings.cas_strength = v;
                    settings.profile = "custom".into();
                }
            }
            "--loudnorm" => {
                settings.loudnorm = true;
                settings.profile = "custom".into();
            }
            "--out-dir" => {
                i += 1;
                if let Some(v) = args.get(i) { settings.output_dir = v.clone(); }
            }
            "--suffix" => {
                i += 1;
                if let Some(v) = args.get(i) { settings.suffix = v.clone(); }
            }
            "--verify-only" => verify_only = true,
            "--save-defaults" => save_defaults = true,
            other => files.push(other.to_string()),
        }
        i += 1;
    }

    if save_defaults {
        save_settings(&settings);
    }

    let caps = detect_capabilities();
    println!(
        "\n  TikTokMaster v{APP_VERSION} | GPU: {} | NVENC: {}",
        caps.gpu_name,
        if caps.nvenc_ok { "OK" } else { "NO" }
    );
    println!("  {}", "-".repeat(62));

    let cancel = Arc::new(AtomicBool::new(false));
    let mut failed = false;

    for f in files {
        let p = Path::new(&f);
        if !p.exists() {
            println!("  [!] Не найден: {}", p.display());
            failed = true;
            continue;
        }
        if verify_only {
            let qa = verify_output(p, None, true, true);
            println!("\n  QA: {} ({}/{})", p.display(), qa.passed, qa.total);
            for c in qa.checks {
                println!("    [{}] {}: {}", if c.ok { "OK" } else { "FAIL" }, c.label, c.detail);
            }
            if !qa.all_ok { failed = true; }
            continue;
        }

        println!("\n  > {}", p.file_name().unwrap_or_default().to_string_lossy());
        let mut last_pct = -1.0;
        let res = process_single_file(p, &settings, &cancel, &mut |ev| {
            if ev.percent - last_pct >= 5.0 || ev.percent >= 100.0 {
                last_pct = ev.percent;
                print!("\r    [{:5.1}%] {} {}   ", ev.percent, ev.stage, ev.speed);
                let _ = io::stdout().flush();
            }
        });

        match res {
            Ok(r) => {
                println!("\r  [OK] {} ({:.1}s) | {}", r.output_path, r.elapsed_sec, r.encoder.encoder_used);
                if !r.plan_summary.is_empty() {
                    println!("       План: {}", r.plan_summary);
                }
                for c in r.qa.checks {
                    println!("       [{}] {}: {}", if c.ok { "OK" } else { "FAIL" }, c.label, c.detail);
                }
                if !r.qa.all_ok { failed = true; }
            }
            Err(e) => {
                println!("\n  [ERR] {e}");
                failed = true;
            }
        }
    }

    println!();
    if failed {
        std::process::exit(1);
    }
}
