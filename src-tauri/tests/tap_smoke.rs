//! T02 真实音频冒烟（集成测试，仅本机手动跑：`cargo test --test tap_smoke -- --ignored --nocapture`）。
//!
//! 验收链路：ProcessTapSource::start → 3s 静默基线 → afplay 系统音效 →
//! 断言收到 f32/16k/mono 采样流且播放期非零采样显著增加。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use live_subtitles_lib::audio::{create_source, AudioSource, TARGET_RATE};

#[test]
#[ignore] // 需要真实音频输出设备，CI/无头环境跳过
fn tap_smoke_real_audio() {
    let mut source = create_source(live_subtitles_lib::audio::SourceKind::System);
    let capture = source.start().expect("tap start");
    let stop_flag = Arc::new(AtomicBool::new(false));

    // 消费线程：统计帧数与非零采样
    let frames = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let nonzero = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let f2 = Arc::clone(&frames);
    let n2 = Arc::clone(&nonzero);
    let stop2 = Arc::clone(&stop_flag);
    let consumer = std::thread::spawn(move || {
        while !stop2.load(Ordering::Acquire) {
            match capture.samples.recv_timeout(Duration::from_millis(100)) {
                Ok(chunk) => {
                    assert!(
                        chunk.len() < 32_768,
                        "单块异常大：{}",
                        chunk.len()
                    );
                    f2.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                    let nz = chunk.iter().filter(|&&s| s.abs() > 1e-5).count() as u64;
                    n2.fetch_add(nz, Ordering::Relaxed);
                }
                Err(_) => continue,
            }
        }
    });

    // 3s 静默基线
    std::thread::sleep(Duration::from_secs(3));
    let base_frames = frames.load(Ordering::Relaxed) as f64;
    let base_nonzero = nonzero.load(Ordering::Relaxed);

    // 播放系统音效（3 个，总 ~5s）
    let t0 = Instant::now();
    let _ = std::process::Command::new("bash")
        .args(["-c", "for f in /System/Library/Sounds/Glass.aiff /System/Library/Sounds/Ping.aiff /System/Library/Sounds/Hero.aiff; do afplay \"$f\"; done"])
        .status();

    std::thread::sleep(Duration::from_secs(1));
    let play_frames = frames.load(Ordering::Relaxed) as f64 - base_frames;
    let play_nonzero = nonzero.load(Ordering::Relaxed) - base_nonzero;
    let elapsed = t0.elapsed().as_secs_f64();

    stop_flag.store(true, Ordering::Release);
    capture.handle.request_stop();
    let _ = consumer.join();

    // 断言：PCM 持续流出（≈实时速率 16k/s，容差 ±30%）+ 播放期非零采样显著
    let expected = elapsed * TARGET_RATE as f64;
    println!(
        "base_frames={base_frames:.0} play_frames={play_frames:.0} expected≈{expected:.0} play_nonzero={play_nonzero}"
    );
    assert!(
        play_frames > expected * 0.7,
        "采样流不足：{play_frames} vs 期望 {expected}"
    );
    assert!(
        play_frames < expected * 1.3,
        "采样流过快（重复帧？）：{play_frames} vs 期望 {expected}"
    );
    assert!(
        play_nonzero > 10_000,
        "播放期非零采样过少：{play_nonzero}（tap 未收到真实声音？）"
    );
    println!("✅ TAP SMOKE PASS: f32/16k/mono 流速正常且播放期有真实音频");
}
