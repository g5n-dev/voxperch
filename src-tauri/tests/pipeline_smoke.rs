//! T02 pipeline 冒烟（真实 tap + 电平事件；仅本机手动跑）。
//!
//! 验收链路：Pipeline::start(ProcessTapSource) → 播放音效 → 断言
//! audio-level 事件携带非零电平（波形条数据源验证）。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use live_subtitles_lib::audio::{create_source, SourceKind};
use live_subtitles_lib::events::AudioLevelPayload;
use live_subtitles_lib::pipeline::{EventSink, Pipeline};

struct LevelCounter {
    count: AtomicUsize,
    max_level: std::sync::Mutex<f32>,
}

impl EventSink for LevelCounter {
    fn audio_level(&self, p: AudioLevelPayload) {
        self.count.fetch_add(1, Ordering::Relaxed);
        let mut m = self.max_level.lock().unwrap();
        if p.level > *m {
            *m = p.level;
        }
    }
    fn heartbeat(&self, _p: live_subtitles_lib::events::HeartbeatPayload) {}
    fn subtitle_partial(&self, _p: live_subtitles_lib::events::SubtitlePartialPayload) {}
    fn subtitle_line(&self, _p: live_subtitles_lib::events::SubtitleLinePayload) {}
    fn error(&self, _p: live_subtitles_lib::events::ErrorPayload) {}
}

#[test]
#[ignore]
fn pipeline_level_events_real_audio() {
    let sink = Arc::new(LevelCounter {
        count: AtomicUsize::new(0),
        max_level: std::sync::Mutex::new(0.0),
    });
    let s2 = Arc::clone(&sink);
    struct S(Arc<LevelCounter>);
    impl EventSink for S {
        fn audio_level(&self, p: AudioLevelPayload) {
            self.0.audio_level(p)
        }
        fn heartbeat(&self, p: live_subtitles_lib::events::HeartbeatPayload) {
            self.0.heartbeat(p)
        }
        fn subtitle_partial(&self, p: live_subtitles_lib::events::SubtitlePartialPayload) {
            self.0.subtitle_partial(p)
        }
        fn subtitle_line(&self, p: live_subtitles_lib::events::SubtitleLinePayload) {
            self.0.subtitle_line(p)
        }
        fn error(&self, p: live_subtitles_lib::events::ErrorPayload) {
            self.0.error(p)
        }
    }

    let mut source = create_source(SourceKind::System);
    let mut pipeline = Pipeline::start(source.as_mut(), Box::new(S(s2)), None)
        .expect("pipeline start with real tap");

    // 静默 2s 基线
    std::thread::sleep(Duration::from_secs(2));
    let base_count = sink.count.load(Ordering::Relaxed);
    let base_max = *sink.max_level.lock().unwrap();

    // 播放音效
    let _ = std::process::Command::new("bash")
        .args(["-c", "afplay /System/Library/Sounds/Hero.aiff"])
        .status();
    std::thread::sleep(Duration::from_millis(500));

    let after_count = sink.count.load(Ordering::Relaxed);
    let after_max = *sink.max_level.lock().unwrap();
    println!(
        "level events: base={base_count} after={after_count} max_level: {base_max:.4} → {after_max:.4}"
    );

    pipeline.stop();

    assert!(after_count > base_count, "播放期应有新电平事件");
    assert!(
        after_max > base_max + 0.001 || after_max > 0.01,
        "播放期最大电平应显著上升：{after_max}"
    );
    println!("✅ PIPELINE LEVEL SMOKE PASS: audio-level 事件携带真实电平");
}
