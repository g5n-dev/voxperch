// Offline integration test. Only the audio device is replaced. To regenerate
// the two-sentence, signed 16-bit little-endian mono fixture on macOS:
//
//     say -v Samantha -o meeting.wav --data-format=LEI16@16000 'The meeting starts in five minutes. [[slnc 2000]] Please open the document and look at the last page. [[slnc 3000]]'
//     python3 -c 'import wave; w=wave.open("meeting.wav"); open("meeting.s16le","wb").write(w.readframes(w.getnframes()))'
//     VP_TEST_PCM=meeting.s16le cargo test --lib pipeline::apple_test -- --ignored --nocapture

use super::*;
use crate::audio::Capture;
use crate::events::SubtitleUpdatedPayload;
use crate::translate::apple::{self, AppleTranslator};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Default)]
struct PcmSource {
    feed: Option<mpsc::Sender<Vec<f32>>>,
    stopped: Arc<AtomicBool>,
}

impl AudioSource for PcmSource {
    fn kind(&self) -> SourceKind {
        SourceKind::System
    }

    fn start(&mut self) -> Result<Capture, AudioError> {
        let (tx, samples) = mpsc::channel();
        self.feed = Some(tx);
        Ok(Capture {
            samples,
            handle: CaptureHandle::new(self.stopped.clone(), || {}),
        })
    }
}

#[derive(Default, Debug)]
struct Report {
    peak: f32,
    partials: Vec<String>,
    lines: Vec<SubtitleLinePayload>,
    updates: Vec<SubtitleUpdatedPayload>,
    errors: Vec<String>,
}

#[derive(Clone, Default)]
struct Probe(Arc<Mutex<Report>>);

impl EventSink for Probe {
    fn audio_level(&self, event: AudioLevelPayload) {
        let mut report = self.0.lock().unwrap();
        report.peak = report.peak.max(event.level);
    }
    fn heartbeat(&self, _: HeartbeatPayload) {}
    fn subtitle_partial(&self, event: SubtitlePartialPayload) {
        self.0.lock().unwrap().partials.push(event.text);
    }
    fn subtitle_line(&self, event: SubtitleLinePayload) {
        self.0.lock().unwrap().lines.push(event);
    }
    fn error(&self, event: ErrorPayload) {
        self.0.lock().unwrap().errors.push(format!("{event:?}"));
    }
}

impl backpressure::TranslateSink for Probe {
    fn subtitle_updated(&self, event: SubtitleUpdatedPayload) {
        self.0.lock().unwrap().updates.push(event);
    }
    fn error(&self, event: ErrorPayload) {
        EventSink::error(self, event);
    }
    fn dropped(&self, line_id: &str, reason: &str) {
        self.0
            .lock()
            .unwrap()
            .errors
            .push(format!("{line_id} dropped: {reason}"));
    }
}

#[test]
#[ignore = "requires VP_TEST_PCM and installed macOS 26 en-US SpeechAnalyzer and en→zh Translation assets"]
fn offline_pcm_to_bilingual_subtitles() {
    let pcm = std::fs::read(std::env::var("VP_TEST_PCM").unwrap()).unwrap();
    assert!(!pcm.is_empty() && pcm.len() % 2 == 0);
    assert!(crate::asr::system::uses_analyzer("en-US"));
    assert_eq!(apple::status("en", "zh").unwrap(), "installed");

    let mut source = PcmSource::default();
    let probe = Probe::default();
    let mut pipeline = Pipeline::start(
        &mut source,
        Box::new(probe.clone()),
        Some(("en-US".into(), AsrMode::SystemOnDevice)),
        Some(TranslateConfig {
            engine: EngineKind::Apple,
            source_lang: "en".into(),
            target_lang: "zh".into(),
        }),
        Arc::new(probe.clone()),
        Box::new(|engine, sink| {
            Ok(backpressure::TranslateDispatcher::start(
                engine,
                sink,
                || Ok(AppleTranslator),
            ))
        }),
    )
    .unwrap();
    assert!(pipeline.is_running());

    // Keep the sender alive until stop, just like an active output device.
    let tx = source.feed.as_ref().unwrap();
    let started = Instant::now();
    let mut frames = 0;
    for bytes in pcm.chunks(2 * TARGET_RATE / 50) {
        let samples: Vec<_> = bytes
            .chunks_exact(2)
            .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0)
            .collect();
        frames += samples.len();
        tx.send(samples).unwrap();
        let due = started + Duration::from_secs_f64(frames as f64 / TARGET_RATE as f64);
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline && probe.0.lock().unwrap().updates.len() < 2 {
        thread::sleep(Duration::from_millis(50));
    }

    // Catch a stuck dispatcher join or leaked ASR worker without hanging cargo.
    let (done, stopped) = mpsc::channel();
    let stopping = Instant::now();
    thread::spawn(move || {
        pipeline.stop();
        pipeline.stop();
        assert!(!pipeline.is_running() && pipeline.translate_status().is_none());
        drop(pipeline);
        done.send(()).unwrap();
    });
    stopped
        .recv_timeout(Duration::from_secs(3))
        .expect("pipeline shutdown");
    assert!(source.stopped.load(Ordering::Acquire));
    assert!(tx.send(vec![0.0]).is_err());

    let report = probe.0.lock().unwrap();
    eprintln!("stop={:?} {report:?}", stopping.elapsed());
    assert!(report.errors.is_empty());
    assert!(report.peak > level::SILENCE_RMS_THRESHOLD);
    assert!(report.partials.iter().any(|s| !s.trim().is_empty()));
    assert_eq!(report.lines.len(), 2);
    assert_eq!(report.updates.len(), 2);
    assert_ne!(report.lines[0].id, report.lines[1].id);
    for (line, (english, chinese)) in report
        .lines
        .iter()
        .zip([("meeting", "会议"), ("page", "页")])
    {
        assert!(line.source_text.to_lowercase().contains(english));
        assert!(line.translated_text.is_none());
        let update = report
            .updates
            .iter()
            .find(|event| event.id == line.id)
            .expect("matching subtitle ID");
        assert!(update.translated_text.contains(chinese));
    }
}
