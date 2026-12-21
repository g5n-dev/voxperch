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

use std::collections::VecDeque;
use std::sync::{mpsc, Arc, Condvar, Mutex, Weak};
use std::thread;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::events::{ErrorPayload, SubtitleUpdatedPayload};
use crate::translate::{EngineKind, TranslateError, TranslationRequest, Translator};

/// 待译队列深度（D4：翻译并发 1、队列深 2，超深丢最旧）
pub const QUEUE_DEPTH: usize = 2;
/// 单句超时（D6）
pub const TRANSLATE_TIMEOUT: Duration = Duration::from_millis(2500);
/// 新引擎**首任务**超时（Run #22 冷启动修复）：embedded 冷加载（GGUF 读盘 +
/// Metal pipeline 编译）实测 ~10.5s ≫ 2.5s 常规超时——懒加载时代首句必超时、
/// respawn 重付加载成本连锁丢弃（Iteration #5 压测 12/15 回填的 3 句丢失根因）。
/// 15s 覆盖冷加载（10.5s 实测 + 4.5s 余量），仅作用于新引擎线程的第一个任务。
pub const ENGINE_INIT_TIMEOUT: Duration = Duration::from_secs(15);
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

struct Pending {
    requests: VecDeque<TranslationRequest>,
    closed: bool,
}

/// 所有入口共用一份等待队列。调度器取走一条后才启动翻译，翻译期间不持锁。
struct Inbox {
    pending: Mutex<Pending>,
    wake: Condvar,
    events: mpsc::Sender<WorkerEvent>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
}

impl Inbox {
    fn next(&self) -> Option<TranslationRequest> {
        let guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let mut pending = self
            .wake
            .wait_while(guard, |p| !p.closed && p.requests.is_empty())
            .unwrap_or_else(|e| e.into_inner());
        // 已关闭时仍排空关闭前接受的任务。此后不会再有新任务。
        pending.requests.pop_front()
    }

    fn close(&self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .closed = true;
        self.wake.notify_one();
    }
}

/// 可克隆的入队端。旧订阅持有的句柄不延长调度器、事件线程和历史库的生命周期。
#[derive(Clone)]
pub struct TranslationSender(Weak<Inbox>);

impl TranslationSender {
    pub fn send(
        &self,
        request: TranslationRequest,
    ) -> Result<(), mpsc::SendError<TranslationRequest>> {
        let Some(inbox) = self.0.upgrade() else {
            return Err(mpsc::SendError(request));
        };
        let evicted = {
            let mut pending = inbox.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending.closed {
                return Err(mpsc::SendError(request));
            }
            let old = if pending.requests.len() == QUEUE_DEPTH {
                inbox
                    .dropped
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                pending.requests.pop_front()
            } else {
                None
            };
            pending.requests.push_back(request);
            old
        };
        inbox.wake.notify_one();
        // 出锁后仅递交事件，日志和所有外部回调均由 emit 线程执行。
        if let Some(old) = evicted {
            let _ = inbox.events.send(WorkerEvent::Dropped {
                line_id: old.line_id,
                reason: "queue-overflow",
            });
        }
        Ok(())
    }
}

/// 翻译调度器：final 入队口 + 状态查询；Drop 自动停全部线程
pub struct TranslateDispatcher {
    tx: Option<TranslationSender>,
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
        let (events, ev_rx) = mpsc::channel();
        let dropped = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let inbox = Arc::new(Inbox {
            pending: Mutex::new(Pending {
                requests: VecDeque::with_capacity(QUEUE_DEPTH),
                closed: false,
            }),
            wake: Condvar::new(),
            events,
            dropped: Arc::clone(&dropped),
        });
        let tx = TranslationSender(Arc::downgrade(&inbox));
        let worker = thread::Builder::new()
            .name("ls-translate".into())
            .spawn(move || run_scheduler(inbox, ev_rx, sink, engine_factory, engine))
            .expect("spawn translate scheduler");
        Self {
            tx: Some(tx),
            worker: Some(worker),
            dropped,
            engine,
        }
    }

    /// 供 AsrEventSink 使用的入队端克隆（final → 翻译）
    pub fn new_feeder(&self) -> TranslationSender {
        self.tx.as_ref().expect("dispatcher alive").clone()
    }

    /// final 行入队。入口满时立即丢弃最旧的等待句，保留正在翻译的句子。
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
        if let Some(inbox) = self.tx.take().and_then(|tx| tx.0.upgrade()) {
            inbox.close();
        }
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
    inbox: Arc<Inbox>,
    ev_rx: mpsc::Receiver<WorkerEvent>,
    sink: Arc<dyn TranslateSink>,
    engine_factory: F,
    engine: EngineKind,
) where
    T: Translator + Send + 'static,
    F: FnOnce() -> Result<T, TranslateError> + Send + Clone + 'static,
{
    // emit 转发线程
    let ev_tx = &inbox.events;
    let dropped = &inbox.dropped;
    {
        let sink = Arc::clone(&sink);
        let _ = thread::Builder::new()
            .name("ls-translate-emit".into())
            .spawn(move || {
                for ev in ev_rx {
                    match ev {
                        WorkerEvent::Done(p) => sink.subtitle_updated(p),
                        WorkerEvent::Error(p) => sink.error(p),
                        WorkerEvent::Dropped { line_id, reason } => {
                            if reason == "queue-overflow" {
                                log::warn!("translate queue overflow, drop line {line_id}");
                            }
                            sink.dropped(&line_id, reason);
                        }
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

    let mut consecutive_timeouts: u32 = 0;
    let mut degraded = false;
    let mut last_probe = Instant::now();
    let mut engine_tx: Option<mpsc::Sender<EngineJob>> = None;
    let mut engine_init_rx: Option<mpsc::Receiver<EngineInitEvent>> = None;
    // Run #22 冷启动修复：引擎线程启动即急切构建（eager init）——GGUF 加载/Metal
    // 编译在 dispatcher 构造后立刻开始，不等首句；首个任务仍可能撞上未完成的
    // init（表为 init_pending，用 ENGINE_INIT_TIMEOUT 宽限超时）。
    let mut init_pending = true;
    let mut init_err_reported = false;

    // 急切启动引擎线程。初始化失败通过首个需要翻译的任务报告，下句重建。
    if let Some((tx, init_rx)) = spawn_engine_thread::<T, F>(engine_factory.clone()) {
        engine_tx = Some(tx);
        engine_init_rx = Some(init_rx);
    }

    while let Some(req) = inbox.next() {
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

        // 引擎线程懒启动（兜底：急切启动失败/历史路径——首任务时再试）
        if engine_tx.is_none() {
            match spawn_engine_thread::<T, F>(engine_factory.clone()) {
                Some((tx, init_rx)) => {
                    engine_tx = Some(tx);
                    engine_init_rx = Some(init_rx);
                    init_pending = true;
                }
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

        // 翻译：发送 → 回复通道等待（超时弃引擎重建 + 重试一次）。
        // Run #22 冷启动语义：ENGINE_INIT_TIMEOUT 宽限**只覆盖 init 阶段**——
        // init Ready 事件一旦到达（或本任务完成），后续等待立即回归常规超时。
        let mut attempt: u32 = 0;
        let outcome: Result<String, TranslateError> = 'attempts: loop {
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
                // 异常断连也遵守重试上限，避免在故障中反复创建线程。
                if attempt > MAX_RETRY {
                    break 'attempts Err(TranslateError::EmbeddedInit("engine disconnected".into()));
                }
                match spawn_engine_thread::<T, F>(engine_factory.clone()) {
                    Some((tx, init_rx)) => {
                        engine_tx = Some(tx);
                        engine_init_rx = Some(init_rx);
                        init_pending = true;
                        continue;
                    }
                    None => break 'attempts Err(TranslateError::EmbeddedInit("engine respawn failed".into())),
                }
            }
            // 分段等待：init 未决 → 200ms 粒度轮询（收 reply 或收 init 事件）；
            // init Ready 后 → 常规超时一次性等 reply。
            let init_deadline = Instant::now() + ENGINE_INIT_TIMEOUT;
            loop {
                let wait = if init_pending {
                    init_deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(200))
                } else {
                    engine.timeout()
                };
                match reply_rx.recv_timeout(wait) {
                    Ok(r) => {
                        // 任务完成 = 引擎必然已就绪；后续句回归常规超时
                        init_pending = false;
                        break 'attempts r;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if !init_pending {
                            // 常规超时（引擎已 ready，本句就是慢）
                            break;
                        }
                        match engine_init_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
                            Some(EngineInitEvent::Ready) => {
                                // init 完成：本任务可能仍在跑，给常规超时收尾
                                init_pending = false;
                            }
                            Some(EngineInitEvent::Failed(d)) => {
                                engine_tx.take();
                                engine_init_rx.take();
                                break 'attempts Err(TranslateError::EmbeddedInit(d));
                            }
                            None if Instant::now() >= init_deadline => break,
                            None => {} // init 仍未决：继续短轮询
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            // 超时/断连：弃用当前引擎（drop 发送端 → 旧线程跑完自然退出释放权重），
            // 重试预算内重建新引擎重发；预算耗尽判 Timeout
            engine_tx.take();
            engine_init_rx.take();
            if attempt <= MAX_RETRY {
                match spawn_engine_thread::<T, F>(engine_factory.clone()) {
                    Some((tx, init_rx)) => {
                        engine_tx = Some(tx);
                        engine_init_rx = Some(init_rx);
                        init_pending = true;
                        log::warn!(
                            "translate timeout (attempt {attempt}), respawn engine and retry"
                        );
                        continue;
                    }
                    None => break 'attempts Err(TranslateError::Timeout),
                }
            }
            break 'attempts Err(TranslateError::Timeout);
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
                // 引擎线程 init 失败已退出（engine_tx 失效）：报错一次；本句丢弃；
                // 下句检测到 engine_tx 为空后重建引擎。
                engine_tx.take();
                engine_init_rx.take();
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

/// 引擎 init 结果事件（eager init 异步回报给调度线程）
enum EngineInitEvent {
    Ready,
    Failed(String),
}

/// spawn 引擎线程：**启动即急切构建引擎**（Run #22：冷加载前置，不等首任务；
/// GGUF+Metal 编译 ~10.5s 与字幕流解耦）；init 结果经 init 通道异步回报；
/// init 失败时向首个任务返回错误，或在调度器关闭时退出。
fn spawn_engine_thread<T, F>(
    engine_factory: F,
) -> Option<(mpsc::Sender<EngineJob>, mpsc::Receiver<EngineInitEvent>)>
where
    T: Translator + Send + 'static,
    F: FnOnce() -> Result<T, TranslateError> + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<EngineJob>();
    let (init_tx, init_rx) = mpsc::channel::<EngineInitEvent>();
    let handle = thread::Builder::new()
        .name("ls-translate-engine".into())
        .spawn(move || {
            // eager init：线程启动立刻构建（若构建完成前任务已到，任务在引擎线程
            // 排队等构建完成——调度层以 ENGINE_INIT_TIMEOUT 宽限覆盖）
            let mut engine: T = match (engine_factory)() {
                Ok(e) => {
                    let _ = init_tx.send(EngineInitEvent::Ready);
                    log::info!("translate engine ready (eager)");
                    e
                }
                Err(err) => {
                    let _ = init_tx.send(EngineInitEvent::Failed(err.to_string()));
                    // 调度器每次只发一条。提前加载可能先于首句失败，若此时用
                    // try_recv 会让首句随机走断连重试，吞掉错误。等待首句或发送端关闭。
                    if let Ok(job) = rx.recv() {
                        let _ = job.reply_tx.send(Err(TranslateError::EmbeddedInit(
                            err.to_string(),
                        )));
                    }
                    return;
                }
            };
            loop {
                let Ok(job) = rx.recv() else { break };
                let result = engine.translate(&job.request);
                // 迟到结果（调度侧已超时关闭回复通道）：send 失败自然丢弃，不重复回填
                let _ = job.reply_tx.send(result);
            }
            // 权重释放点（内存归零验收路径）
            drop(engine);
        });
    match handle {
        Ok(_) => Some((tx, init_rx)),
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

    struct FrozenFirst {
        started: mpsc::Sender<String>,
        resume: Arc<Mutex<mpsc::Receiver<()>>>,
    }

    impl Translator for FrozenFirst {
        fn translate(&mut self, req: &TranslationRequest) -> Result<String, TranslateError> {
            self.started.send(req.line_id.clone()).unwrap();
            if req.line_id == "running" {
                self.resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
            }
            Ok(req.text.clone())
        }

        fn name(&self) -> &'static str {
            "frozen-first"
        }
    }

    #[test]
    fn ingress_keeps_only_latest_two_while_engine_is_frozen() {
        let s = sink();
        let (started, calls) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let gate = Arc::new(Mutex::new(gate));
        let mut d = TranslateDispatcher::start(EngineKind::Embedded, s.clone(), move || {
            Ok(FrozenFirst {
                started,
                resume: gate,
            })
        });
        let tx = d.new_feeder();
        tx.send(req("running")).unwrap();
        assert_eq!(
            calls.recv_timeout(Duration::from_secs(2)).unwrap(),
            "running"
        );
        // 两种入口共享同一个等待队列。翻译尚未返回时，溢出计数就必须可见。
        for n in 0..64 {
            let r = req(&n.to_string());
            if n % 2 == 0 {
                d.enqueue(r);
            } else {
                tx.send(r).unwrap();
            }
        }
        assert_eq!(d.dropped_count(), 62);
        assert_eq!(calls.try_recv(), Err(mpsc::TryRecvError::Empty));
        let inbox = tx.0.upgrade().unwrap();
        {
            let pending = inbox.pending.lock().unwrap();
            assert_eq!(pending.requests.len(), QUEUE_DEPTH);
            assert_eq!(pending.requests[0].line_id, "62");
            assert_eq!(pending.requests[1].line_id, "63");
        }

        // 冻结首句时请求关闭。入口关闭后立即拒绝旧发送端，已接受的三句仍要完成。
        let (done, ended) = mpsc::channel();
        let shutdown = thread::spawn(move || {
            d.stop();
            let _ = done.send(d.dropped_count());
        });
        {
            let (pending, _) = inbox
                .wake
                .wait_timeout_while(inbox.pending.lock().unwrap(), Duration::from_secs(1), |p| {
                    !p.closed
                })
                .unwrap();
            assert!(pending.closed);
        }
        assert!(tx.send(req("late")).is_err());
        assert_eq!(ended.try_recv(), Err(mpsc::TryRecvError::Empty));
        resume.send(()).unwrap();
        assert_eq!(ended.recv_timeout(Duration::from_secs(2)).unwrap(), 62);
        shutdown.join().unwrap();
        drop(inbox);
        assert!(tx.0.upgrade().is_none());
        assert_eq!(calls.try_iter().collect::<Vec<_>>(), ["62", "63"]);
        assert!(wait_for(|| s.updated.lock().unwrap().len() == 3, 2));
        assert_eq!(
            s.updated
                .lock()
                .unwrap()
                .iter()
                .map(|p| p.id.clone())
                .collect::<Vec<_>>(),
            ["running", "62", "63"]
        );
        assert_eq!(
            *s.drops.lock().unwrap(),
            (0..62).map(|i| i.to_string()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn ingress_stop_does_not_depend_on_dropping_old_feeders() {
        let s = sink();
        let mut d = TranslateDispatcher::start(EngineKind::Embedded, s.clone(), || {
            Ok(crate::translate::tests_support::EchoTranslator {
                calls: Arc::new(AtomicUsize::new(0)),
                delay: Duration::ZERO,
            })
        });
        let old = d.new_feeder();
        let other = old.clone();
        let (done, ended) = mpsc::channel();
        let shutdown = thread::spawn(move || {
            d.stop();
            d.stop();
            let _ = done.send(d.status_json());
        });
        let status = ended
            .recv_timeout(Duration::from_secs(2))
            .expect("旧发送端不应阻塞关闭");
        assert_eq!(status["alive"], false);
        shutdown.join().unwrap();
        assert_eq!(old.send(req("late")).unwrap_err().0.line_id, "late");
        assert!(other.send(req("also-late")).is_err());
        assert!(
            wait_for(|| Arc::strong_count(&s) == 1, 2),
            "旧发送端不应持有订阅"
        );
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
    fn cold_init_grace_and_slow_translate_times_out() {
        // Run #22 冷启动语义双面验证：
        // 面 1（init 慢、翻译快——真实冷加载形态）：工厂 sleep 6s 模拟 GGUF 读盘 +
        //   Metal 编译；旧懒加载代码首句 2.5s 必超时；新语义 deadline = init 完成
        //   时刻 + 常规超时 → 首句 ~6s 成功回填
        let s = sink();
        let mut d = TranslateDispatcher::start(
            EngineKind::Embedded,
            Arc::clone(&s) as Arc<dyn TranslateSink>,
            || {
                std::thread::sleep(Duration::from_millis(6000)); // 模拟冷加载
                Ok(crate::translate::tests_support::EchoTranslator {
                    calls: Arc::new(AtomicUsize::new(0)),
                    delay: Duration::from_millis(5),
                })
            },
        );
        d.enqueue(req("cold-0"));
        d.enqueue(req("cold-1"));
        assert!(
            wait_for(|| s.updated.lock().unwrap().len() >= 2, 20),
            "冷加载 6s 后两句都应回填（init 宽限救回首句）：{}",
            s.updated.lock().unwrap().len()
        );
        assert!(
            s.drops.lock().unwrap().is_empty(),
            "冷启动不应丢句：{:?}",
            s.drops.lock().unwrap()
        );
        d.stop();

        // 面 2（init 快、翻译慢——真慢引擎）：6s/句 > 2.5s，首句也不该被 init 宽限
        //   掩盖（宽限只覆盖 init 阶段）；3 句超时 → 降级事件
        let s2 = sink();
        let mut d2 = TranslateDispatcher::start(
            EngineKind::Embedded,
            Arc::clone(&s2) as Arc<dyn TranslateSink>,
            || {
                Ok(crate::translate::tests_support::EchoTranslator {
                    calls: Arc::new(AtomicUsize::new(0)),
                    delay: Duration::from_millis(6000),
                })
            },
        );
        for i in 0..3 {
            d2.enqueue(req(&format!("t{i}")));
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            wait_for(|| s2.drops.lock().unwrap().len() >= 3, 60),
            "真慢引擎应全部超时丢弃：drops={}",
            s2.drops.lock().unwrap().len()
        );
        assert_eq!(s2.updated.lock().unwrap().len(), 0, "慢引擎不应有回填");
        assert!(
            s2.errors.load(Ordering::Relaxed) >= 1,
            "连续超时应触发降级事件"
        );
        d2.stop();
    }

    #[test]
    fn eager_failure_before_first_request_is_not_a_disconnect() {
        let (tx, init) = spawn_engine_thread::<crate::translate::tests_support::EchoTranslator, _>(
            || Err(TranslateError::EmbeddedInit("missing model".into())),
        )
        .unwrap();
        // Enforce the failing interleaving explicitly, without relying on a scheduler delay.
        assert!(matches!(
            init.recv_timeout(Duration::from_secs(2)),
            Ok(EngineInitEvent::Failed(_))
        ));
        let (reply_tx, reply) = mpsc::sync_channel(1);
        tx.send(EngineJob {
            request: req("first"),
            reply_tx,
        })
        .unwrap();
        assert!(matches!(
            reply.recv_timeout(Duration::from_secs(2)),
            Ok(Err(TranslateError::EmbeddedInit(detail))) if detail.contains("missing model")
        ));
    }

    #[test]
    fn engine_init_failure_reports_once_and_recovers() {
        let s = sink();
        // 工厂：第一次失败（eager init 在 dispatcher 启动时就烧掉这次失败），
        // 之后成功（模拟模型文件修复）。首句撞上 init 失败 → EmbeddedInit 路径
        // 报错一次 + 丢弃；下句 respawn 重建成功回填。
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
        assert!(wait_for(|| !s.drops.lock().unwrap().is_empty(), 5));
        d.enqueue(req("b"));
        assert!(
            wait_for(|| s.updated.lock().unwrap().iter().any(|line| line.id == "b"), 5),
            "第二次应成功回填"
        );
        assert!(
            s.drops.lock().unwrap().iter().any(|id| id == "a"),
            "首句应因 init 失败丢弃"
        );
        assert!(
            s.errors.load(Ordering::Relaxed) >= 1,
            "init 失败应报错（translate-embedded-init）"
        );
        d.stop();
    }
}
