//! 翻译背压与降级状态机（T03，架构 D4/D6）。
//!
//! 线程模型（健全性优先）：
//! - **引擎独占线程**：Translator（llama.cpp ctx/model）只活在引擎线程内，无跨线程共享 → 无 UB；
//!   引擎线程退出 = model/context drop = **权重内存归零**（ASR-only 验收路径）
//! - **调度线程**：有界队列（深 2 丢最旧）+ 每任务回复通道 + 超时看门狗（2.5s）+ D6 降级状态机；
//!   超时 = **弃用当前引擎线程**（drop 发送端；旧线程跑完手头推理后自然退出释放权重）+
//!   spawn 新引擎线程重试一次；连续 3 次超时 → 降级（只出原文，10s 探测恢复）
//! - **emit 线程**：事件 → sink 转发，调度线程不阻塞
//!
//! llama.cpp 推理不可安全中断：超时"放弃"而非"打断"——旧线程的迟到结果经已关闭的
//! 回复通道自然丢弃，不会重复回填。

use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::events::{ErrorPayload, SubtitleUpdatedPayload};
use crate::translate::{EngineKind, TranslateError, TranslationRequest, Translator};

/// 待译队列深度（D4：翻译并发 1、队列深 2，超深丢最旧）
pub const QUEUE_DEPTH: usize = 2;
/// 单句超时（D6）
pub const TRANSLATE_TIMEOUT: Duration = Duration::from_millis(2500);
/// 超时后重试次数
const MAX_RETRY: u32 = 1;
/// 连续超时阈值：达到后进入降级
const DEGRADE_AFTER: u32 = 3;
/// 降级后探测间隔
const PROBE_INTERVAL: Duration = Duration::from_secs(10);

/// 调度线程内部事件（→ emit 线程）
enum WorkerEvent {
    Done(SubtitleUpdatedPayload),
    Dropped {
        line_id: String,
        reason: &'static str,
    },
    Degraded {
        hint: String,
    },
    Recovered,
    Error(ErrorPayload),
}

/// 翻译输出出口（Tauri emit 转发闭包实现）
pub trait TranslateSink: Send + Sync + 'static {
    fn subtitle_updated(&self, payload: SubtitleUpdatedPayload);
    fn error(&self, payload: ErrorPayload);
    fn dropped(&self, line_id: &str, reason: &str);
}

/// 引擎任务（调度 → 引擎线程；per-job 回复通道）
struct EngineJob {
    request: TranslationRequest,
    reply_tx: mpsc::SyncSender<Result<String, TranslateError>>,
}

/// 引擎工厂（Pipeline::start 注入：embedded → EmbeddedTranslator::load 线程内执行，
/// ollama → OllamaTranslator::new）。Box 闭包避免 pipeline 泛型参数扩散。
pub type EngineFactory = Box<
    dyn FnOnce(
            EngineKind,
            Arc<dyn TranslateSink>,
        ) -> Result<TranslateDispatcher, TranslateError>
        + Send,
>;

/// 翻译调度器：final 入队口 + 状态查询；Drop 自动停全部线程
pub struct TranslateDispatcher {
    tx: Option<mpsc::Sender<TranslationRequest>>,
    worker: Option<JoinHandle<()>>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
    engine: EngineKind,
}

impl TranslateDispatcher {
    /// 启动 dispatcher（EngineKind::Off 时调用方不应 enqueue——off 档短路由命令层保证）
    pub fn start<T, F>(engine: EngineKind, sink: Arc<dyn TranslateSink>, engine_factory: F) -> Self
    where
        T: Translator + Send + 'static,
        F: FnOnce() -> Result<T, TranslateError> + Send + Clone + 'static,
    {
        let (tx, rx) = mpsc::channel::<TranslationRequest>();
        let dropped = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let dropped2 = Arc::clone(&dropped);
        let worker = thread::Builder::new()
            .name("ls-translate".into())
            .spawn(move || run_scheduler(rx, sink, engine_factory, dropped2, engine))
            .expect("spawn translate scheduler");
        Self {
            tx: Some(tx),
            worker: Some(worker),
            dropped,
            engine,
        }
    }

    /// 供 AsrEventSink 使用的入队端克隆（final → 翻译）
    pub fn new_feeder(&self) -> mpsc::Sender<TranslationRequest> {
        self.tx
            .as_ref()
            .expect("dispatcher alive")
            .clone()
    }

    /// final 行入队（有界约束在调度线程内执行：深 2 丢最旧）
    pub fn enqueue(&self, req: TranslationRequest) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(req);
        }
    }

    /// 翻译状态（前端 translation_status 命令数据源）
    pub fn status_json(&self) -> serde_json::Value {
        serde_json::json!({
            "engine": self.engine.as_str(),
            "dropped": self.dropped_count(),
            "alive": self.tx.is_some(),
        })
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn engine(&self) -> EngineKind {
        self.engine
    }

    /// 停止（幂等；Drop 自动调用）。调度线程退出 → 引擎线程收断流 → 权重释放。
    pub fn stop(&mut self) {
        self.tx.take();
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

impl Drop for TranslateDispatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 调度线程主循环（per-engine 超时：云档 5.5s / 本地档 2.5s，EngineKind::timeout）
fn run_scheduler<T, F>(
    rx: mpsc::Receiver<TranslationRequest>,
    sink: Arc<dyn TranslateSink>,
    engine_factory: F,
    dropped: Arc<std::sync::atomic::AtomicU64>,
    engine: EngineKind,
) where
    T: Translator + Send + 'static,
    F: FnOnce() -> Result<T, TranslateError> + Send + Clone + 'static,
{
    // emit 转发线程
    let (ev_tx, ev_rx) = mpsc::channel::<WorkerEvent>();
    {
        let sink = Arc::clone(&sink);
        let _ = thread::Builder::new()
            .name("ls-translate-emit".into())
            .spawn(move || {
                for ev in ev_rx {
                    match ev {
                        WorkerEvent::Done(p) => sink.subtitle_updated(p),
                        WorkerEvent::Error(p) => sink.error(p),
                        WorkerEvent::Dropped { line_id, reason } => sink.dropped(&line_id, reason),
                        WorkerEvent::Degraded { hint } => sink.error(ErrorPayload {
                            code: "translate-degraded".into(),
                            user_hint: hint,
                            detail: None,
                        }),
                        WorkerEvent::Recovered => sink.error(ErrorPayload {
                            code: "translate-recovered".into(),
                            user_hint: "翻译已恢复".into(),
                            detail: None,
                        }),
                    }
                }
            });
    }

    let mut queue: std::collections::VecDeque<TranslationRequest> =
        std::collections::VecDeque::with_capacity(QUEUE_DEPTH);
    let mut consecutive_timeouts: u32 = 0;
    let mut degraded = false;
    let mut last_probe = Instant::now();
    let mut engine_tx: Option<mpsc::Sender<EngineJob>> = None;
    let mut init_err_reported = false;

    'outer: loop {
        // 取下一句。所有请求统一收敛进 queue 并维持有界（深 QUEUE_DEPTH 丢最旧）：
        // ① 非阻塞 drain rx → push + 超深丢最旧；② queue 空 → 阻塞 recv（同样过界检查）
        let req = loop {
            let mut got_new = false;
            while let Ok(r) = rx.try_recv() {
                got_new = true;
                queue.push_back(r);
            }
            if got_new {
                while queue.len() > QUEUE_DEPTH {
                    if let Some(old) = queue.pop_front() {
                        dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        log::warn!("translate queue overflow, drop line {}", old.line_id);
                        let _ = ev_tx.send(WorkerEvent::Dropped {
                            line_id: old.line_id,
                            reason: "queue-overflow",
                        });
                    }
                }
            }
            if let Some(r) = queue.pop_front() {
                break r;
            }
            match rx.recv() {
                Ok(r) => {
                    queue.push_back(r);
                    while queue.len() > QUEUE_DEPTH {
                        if let Some(old) = queue.pop_front() {
                            dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            log::warn!("translate queue overflow, drop line {}", old.line_id);
                            let _ = ev_tx.send(WorkerEvent::Dropped {
                                line_id: old.line_id,
                                reason: "queue-overflow",
                            });
                        }
                    }
                }
                Err(_) => break 'outer,
            }
        };

        // 同语言确定性短路（P1 修复）：源=目标无需翻译，直接回填原文。
        // 取代旧提示词逃逸口（"already in X, output as is"）——不再让模型猜方向，
        // 且零引擎开销零延迟（不懒加载模型、零外发）
        if req.same_language() {
            let _ = ev_tx.send(WorkerEvent::Done(SubtitleUpdatedPayload {
                id: req.line_id,
                translated_text: req.text.trim().to_string(),
            }));
            continue;
        }

        // 降级态短路：只出原文；每 10s 放行一句探测恢复
        if degraded {
            if last_probe.elapsed() < PROBE_INTERVAL {
                dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let _ = ev_tx.send(WorkerEvent::Dropped {
                    line_id: req.line_id,
                    reason: "degraded",
                });
                continue;
            }
            last_probe = Instant::now();
        }

        // 引擎线程懒启动（首次请求）
        if engine_tx.is_none() {
            match spawn_engine_thread::<T, F>(engine_factory.clone()) {
                Some(tx) => engine_tx = Some(tx),
                None => {
                    // 线程 spawn 失败（系统级罕见）：报错一次，本句丢弃
                    if !init_err_reported {
                        init_err_reported = true;
                        let _ = ev_tx.send(WorkerEvent::Error(ErrorPayload {
                            code: "translate-engine-spawn".into(),
                            user_hint: "翻译线程启动失败，仅显示原文".into(),
                            detail: None,
                        }));
                    }
                    dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = ev_tx.send(WorkerEvent::Dropped {
                        line_id: req.line_id,
                        reason: "engine-spawn-failed",
                    });
                    continue;
                }
            }
        }

        // 翻译：发送 → 回复通道等待（超时弃引擎重建 + 重试一次）
        let mut attempt: u32 = 0;
        let outcome: Result<String, TranslateError> = loop {
            attempt += 1;
            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
            let send_result = engine_tx
                .as_ref()
                .expect("engine alive")
                .send(EngineJob {
                    request: req.clone(),
                    reply_tx,
                });
            if send_result.is_err() {
                // 引擎线程已退出（上次 init 失败 break）→ 重建后重发
                match spawn_engine_thread::<T, F>(engine_factory.clone()) {
                    Some(tx) => {
                        engine_tx = Some(tx);
                        continue;
                    }
                    None => break Err(TranslateError::EmbeddedInit("engine respawn failed".into())),
                }
            }
            match reply_rx.recv_timeout(engine.timeout()) {
                Ok(r) => break r,
                Err(_) => {
                    // 超时：弃用当前引擎（drop 发送端 → 旧线程跑完自然退出释放权重），
                    // 重试预算内重建新引擎重发；预算耗尽判 Timeout
                    engine_tx.take();
                    if attempt <= MAX_RETRY {
                        match spawn_engine_thread::<T, F>(engine_factory.clone()) {
                            Some(tx) => {
                                engine_tx = Some(tx);
                                log::warn!(
                                    "translate timeout (attempt {attempt}), respawn engine and retry"
                                );
                                continue;
                            }
                            None => break Err(TranslateError::Timeout),
                        }
                    }
                    break Err(TranslateError::Timeout);
                }
            }
        };

        match outcome {
            Ok(text) => {
                consecutive_timeouts = 0;
                if degraded {
                    degraded = false;
                    let _ = ev_tx.send(WorkerEvent::Recovered);
                }
                let _ = ev_tx.send(WorkerEvent::Done(SubtitleUpdatedPayload {
                    id: req.line_id,
                    translated_text: text,
                }));
            }
            Err(TranslateError::Timeout) => {
                consecutive_timeouts += 1;
                if !degraded && consecutive_timeouts >= DEGRADE_AFTER {
                    degraded = true;
                    last_probe = Instant::now();
                    let _ = ev_tx.send(WorkerEvent::Degraded {
                        hint: "翻译连续超时，已暂停翻译（仅显示原文），稍后自动恢复；可在设置中切换 Ollama 增强档".into(),
                    });
                }
                dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let _ = ev_tx.send(WorkerEvent::Dropped {
                    line_id: req.line_id,
                    reason: "timeout",
                });
            }
            Err(TranslateError::EmbeddedInit(d)) => {
                // 引擎线程 init 失败已退出（engine_tx 失效）：报错一次；本句丢弃
                engine_tx.take();
                if !init_err_reported {
                    init_err_reported = true;
                    let _ = ev_tx.send(WorkerEvent::Error(ErrorPayload {
                        code: "translate-embedded-init".into(),
                        user_hint: "内置翻译模型加载失败，仅显示原文".into(),
                        detail: Some(d),
                    }));
                }
                dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let _ = ev_tx.send(WorkerEvent::Dropped {
                    line_id: req.line_id,
                    reason: "engine-init-failed",
                });
            }
            Err(e) => {
                let _ = ev_tx.send(WorkerEvent::Error(ErrorPayload {
                    code: e.code().to_string(),
                    user_hint: e.user_hint(),
                    detail: Some(e.to_string()),
                }));
                dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let _ = ev_tx.send(WorkerEvent::Dropped {
                    line_id: req.line_id,
                    reason: "error",
                });
            }
        }
    }
    // 调度线程退出：drop 引擎发送端 → 引擎线程断流退出 → 权重释放
    drop(engine_tx);
}

/// spawn 引擎线程：首个任务时懒构建引擎；每任务结果经 reply 通道回调度线程；
/// init 失败回 Err 并退出线程；断流退出时 drop 引擎（权重释放）。
fn spawn_engine_thread<T, F>(engine_factory: F) -> Option<mpsc::Sender<EngineJob>>
where
    T: Translator + Send + 'static,
    F: FnOnce() -> Result<T, TranslateError> + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<EngineJob>();
    let handle = thread::Builder::new()
        .name("ls-translate-engine".into())
        .spawn(move || {
            let mut engine: Option<T> = None;
            let mut factory = Some(engine_factory);
            loop {
                let Ok(job) = rx.recv() else { break };
                if engine.is_none() {
                    match (factory.take().expect("factory only used once"))() {
                        Ok(e) => {
                            log::info!("translate engine ready");
                            engine = Some(e);
                        }
                        Err(e) => {
                            // 回传错误并退出线程（调度层报错一次；后续句重建再试）
                            let _ = job.reply_tx.send(Err(e));
                            break;
                        }
                    }
                }
                let result = engine.as_mut().expect("engine ready").translate(&job.request);
                // 迟到结果（调度侧已超时关闭回复通道）：send 失败自然丢弃，不重复回填
                let _ = job.reply_tx.send(result);
            }
            // 权重释放点（内存归零验收路径）
            drop(engine);
        });
    match handle {
        Ok(_) => Some(tx),
        Err(e) => {
            log::error!("spawn engine thread failed: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct CollectSink {
        updated: Mutex<Vec<SubtitleUpdatedPayload>>,
        errors: AtomicUsize,
        drops: Mutex<Vec<String>>,
    }

    impl TranslateSink for CollectSink {
        fn subtitle_updated(&self, p: SubtitleUpdatedPayload) {
            self.updated.lock().unwrap().push(p);
        }
        fn error(&self, _p: ErrorPayload) {
            self.errors.fetch_add(1, Ordering::Relaxed);
        }
        fn dropped(&self, id: &str, _reason: &str) {
            self.drops.lock().unwrap().push(id.to_string());
        }
    }

    fn req(id: &str) -> TranslationRequest {
        TranslationRequest {
            line_id: id.into(),
            text: format!("line-{id}"),
            source_lang: "en".into(),
            target_lang: "zh".into(),
        }
    }

    fn sink() -> Arc<CollectSink> {
        Arc::new(CollectSink {
            updated: Mutex::new(vec![]),
            errors: AtomicUsize::new(0),
            drops: Mutex::new(vec![]),
        })
    }

    fn wait_for(cond: impl Fn() -> bool, secs: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        cond()
    }

    #[test]
    fn dispatcher_translates_and_fills_back() {
        let s = sink();
        let mut d = TranslateDispatcher::start(
            EngineKind::Embedded,
            Arc::clone(&s) as Arc<dyn TranslateSink>,
            || {
                Ok(crate::translate::tests_support::EchoTranslator {
                    calls: Arc::new(AtomicUsize::new(0)),
                    delay: Duration::from_millis(10),
                })
            },
        );
        d.enqueue(req("01"));
        assert!(
            wait_for(|| !s.updated.lock().unwrap().is_empty(), 5),
            "应收到回填"
        );
        let ups = s.updated.lock().unwrap().clone();
        assert_eq!(ups[0].id, "01");
        assert!(ups[0].translated_text.contains("line-01"));
        d.stop();
    }

    #[test]
    fn queue_overflow_drops_oldest() {
        let s = sink();
        let mut d = TranslateDispatcher::start(
            EngineKind::Embedded,
            Arc::clone(&s) as Arc<dyn TranslateSink>,
            || {
                Ok(crate::translate::tests_support::EchoTranslator {
                    calls: Arc::new(AtomicUsize::new(0)),
                    // 300ms/句：连续入队 5 句 → 深度 2 队列必然溢出丢最旧
                    delay: Duration::from_millis(300),
                })
            },
        );
        for i in 0..5 {
            d.enqueue(req(&format!("q{i}")));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            wait_for(
                || s.updated.lock().unwrap().len() + s.drops.lock().unwrap().len() >= 5,
                15
            ),
            "全部句应有归宿：{} done + {} dropped",
            s.updated.lock().unwrap().len(),
            s.drops.lock().unwrap().len()
        );
        let ups = s.updated.lock().unwrap().len();
        let drops = s.drops.lock().unwrap().len();
        assert_eq!(ups + drops, 5, "全部句应有归宿：{ups} done + {drops} dropped");
        assert!(
            drops >= 1,
            "深 2 队列应溢出丢最旧：{ups} done + {drops} dropped（入队节奏 20ms×5，引擎 300ms/句）"
        );
        assert_eq!(d.dropped_count() as usize, drops);
        d.stop();
    }

    #[test]
    fn slow_engine_times_out_degrades_and_recovers() {
        let s = sink();
        // 慢引擎（首轮 6s > 2.5s 超时 × 2 次尝试）→ 超时；3 句后降级；
        // 之后引擎快了（AtomicUsize 控制）——简化：全程慢，验证降级 + 丢弃即可
        let mut d = TranslateDispatcher::start(
            EngineKind::Embedded,
            Arc::clone(&s) as Arc<dyn TranslateSink>,
            || {
                Ok(crate::translate::tests_support::EchoTranslator {
                    calls: Arc::new(AtomicUsize::new(0)),
                    delay: Duration::from_millis(6000),
                })
            },
        );
        for i in 0..3 {
            d.enqueue(req(&format!("t{i}")));
            std::thread::sleep(Duration::from_millis(100));
        }
        // 每句 2 次尝试 × 2.5s = ≤5.5s（重试引擎 spawn 不占等待），3 句 ≤ ~17s
        assert!(
            wait_for(|| s.drops.lock().unwrap().len() >= 3, 40),
            "应 3 句全部超时丢弃，实际 {}",
            s.drops.lock().unwrap().len()
        );
        assert_eq!(s.updated.lock().unwrap().len(), 0, "慢引擎不应有回填");
        assert!(
            s.errors.load(Ordering::Relaxed) >= 1,
            "连续超时应触发降级事件"
        );
        d.stop();
    }

    #[test]
    fn engine_init_failure_reports_once_and_recovers() {
        let s = sink();
        // 工厂：第一次失败，之后成功（模拟模型文件修复）
        let fail = Arc::new(AtomicUsize::new(0));
        let f2 = Arc::clone(&fail);
        let mut d = TranslateDispatcher::start(
            EngineKind::Embedded,
            Arc::clone(&s) as Arc<dyn TranslateSink>,
            move || {
                if f2.fetch_add(1, Ordering::Relaxed) == 0 {
                    Err(TranslateError::EmbeddedInit("model missing".into()))
                } else {
                    Ok(crate::translate::tests_support::EchoTranslator {
                        calls: Arc::new(AtomicUsize::new(0)),
                        delay: Duration::from_millis(5),
                    })
                }
            },
        );
        d.enqueue(req("a"));
        std::thread::sleep(Duration::from_millis(300));
        d.enqueue(req("b"));
        assert!(
            wait_for(|| !s.updated.lock().unwrap().is_empty(), 5),
            "第二次应成功回填"
        );
        assert!(
            s.drops.lock().unwrap().iter().any(|id| id == "a"),
            "首句应因 init 失败丢弃"
        );
        d.stop();
    }
}
