//! T03 内置翻译引擎真机冒烟（qwen2.5:1.5b Q4_K_M；本机手动跑，默认 ignore）。
//!
//! 验收链路（架构 T03 验收标准）：
//! 1. 模型加载 ≤10s（懒加载验收）
//! 2. 单句翻译延迟实测采样（目标均值 0.3–0.7s/句，上限 2.5s 超时线）
//! 3. KV cache 会话复用：第 2 句起无重复加载开销（首句含 prompt 处理，后续显著更快）
//! 4. 译文质量抽查：中→英、英→中各一句（人工评估语义完整性）
//! 5. 卸载：drop 后模型权重释放（进程 RSS 回落——由外部脚本观察，此处验证不 panic）
//!
//! 运行：cargo test --test embedded_smoke -- --ignored --nocapture

use std::time::Instant;

use live_subtitles_lib::translate::embedded::{resolve_model_path, EmbeddedTranslator};
use live_subtitles_lib::translate::{TranslationRequest, Translator};

fn req(text: &str, source_lang: &str, target_lang: &str) -> TranslationRequest {
    TranslationRequest {
        line_id: format!("smoke-{}", ulid_like()),
        text: text.into(),
        source_lang: source_lang.into(),
        target_lang: target_lang.into(),
    }
}

fn ulid_like() -> String {
    format!("{}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis())
}

#[test]
#[ignore]
fn embedded_load_translate_latency_and_unload() {
    let model_path = resolve_model_path(None);
    assert!(
        model_path.exists(),
        "模型文件缺失：{}（先运行 sh src-tauri/models/fetch-model.sh）",
        model_path.display()
    );
    println!("model: {}", model_path.display());

    // 1. 懒加载 ≤10s
    let t0 = Instant::now();
    let mut engine = EmbeddedTranslator::load(&model_path)
        .expect("embedded translator load");
    let load_secs = t0.elapsed().as_secs_f64();
    println!("load_seconds: {load_secs:.2}");
    assert!(load_secs <= 10.0, "模型加载 {load_secs:.2}s 超过 10s 验收线");

    // 2/3. 单句延迟采样（首句 + 复用句对比）
    // (text, source, target)——P1 修复后方向由链路显式给出
    let cases = [
        ("Hello everyone, welcome to today's presentation.", "en", "zh"),
        ("This is the second sentence with the cache warm.", "en", "zh"),
        ("The quick brown fox jumps over the lazy dog near the river bank.", "en", "zh"),
        ("今天我们来讲一下实时字幕系统的整体架构设计。", "zh", "en"),
        ("模型加载完成后，后续句子应该明显更快。", "zh", "en"),
    ];
    let mut first: Option<f64> = None;
    let mut rest_total = 0.0;
    let mut rest_n = 0;
    for (i, (text, src, lang)) in cases.iter().enumerate() {
        let t = Instant::now();
        let out = engine.translate(&req(text, src, lang)).expect("translate");
        let dt = t.elapsed().as_secs_f64();
        if i == 0 {
            first = Some(dt);
        } else {
            rest_total += dt;
            rest_n += 1;
        }
        println!("[{i}] {dt:.3}s  {text}  =>  {out}");
    }
    let first = first.unwrap();
    let rest_avg = rest_total / rest_n as f64;
    println!(
        "first_sentence: {first:.3}s | reused_avg: {rest_avg:.3}s（KV 复用收益 {:.1}x）",
        first / rest_avg.max(f64::EPSILON)
    );
    // 验收线：均值在 0.05–2.5s 之间（架构预估 0.3–0.7s，留实测余量）
    assert!(
        rest_avg < 2.5,
        "复用均值 {rest_avg:.3}s 超过单句超时线 2.5s"
    );

    // 4. 双向质量抽查输出（人工评估）
    let zh_out = engine.translate(&req("Nice to meet you all.", "en", "zh")).unwrap();
    let en_out = engine.translate(&req("很高兴见到大家。", "zh", "en")).unwrap();
    println!("quality: EN→ZH 'Nice to meet you all.' => {zh_out}");
    println!("quality: ZH→EN '很高兴见到大家。' => {en_out}");

    // 4.5 专名高占比场景（Iteration #17 P2 回归）：拉丁专名占主导的正确译文
    // 不再误触发后验重试——判据已放宽为「有中文即过」；同时锁译文质量（必须含中文）
    let proper_noun = engine
        .translate(&req("The iPhone 17 Pro Max and AirPods Pro 3 are now on sale.", "en", "zh"))
        .unwrap();
    println!("quality: EN→ZH proper-noun => {proper_noun}");
    assert!(
        proper_noun.chars().any(|c| matches!(c, '\u{4E00}'..='\u{9FFF}')),
        "专名场景译文应含中文：{proper_noun}"
    );

    // 5. 卸载不 panic（权重释放由外部 RSS 观察脚本验证）
    let used = engine.used_tokens();
    println!("used_tokens before drop: {used}");
    drop(engine);
    println!("✅ EMBEDDED SMOKE PASS: load {load_secs:.2}s, first {first:.3}s, reused_avg {rest_avg:.3}s");
}
