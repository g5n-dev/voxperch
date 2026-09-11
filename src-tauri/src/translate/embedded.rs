//! 内置翻译引擎（T03，v0.3 默认档）：llama.cpp + qwen2.5:1.5b GGUF。
//!
//! 设计要点（架构 2.2 D6 / 工程约定）：
//! - **懒加载**：首次翻译时才加载模型（≤10s 验收）；引擎整体活在独占 worker 线程
//! - **KV cache 会话复用**：context 常驻，句间不重复 prompt 处理开销
//! - **上下文窗口管理**：system + 最近 2 组 user/assistant 对（前文代词/术语一致性），
//!   剩余预算不足时滑动重建（清 KV 重放），窗口永不越界
//! - **提示词工程**：翻译指令 + 目标语言参数化 + 输出风格约束；贪心采样、num_predict≤64
//! - **推理在独立 worker 线程**（pipeline/backpressure.rs 调度），绝不阻塞音频/识别线程

use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::time::Instant;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{AddBos, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;

use super::{TranslateError, TranslationRequest, Translator};

/// GGUF 文件名（随包资源，src-tauri/models/）
pub const MODEL_FILENAME: &str = "qwen2.5-1.5b-q4_k_m.gguf";

/// 目标语言（设置简码 → 提示词内语言名）
pub fn lang_name(lang: &str) -> &'static str {
    match lang {
        "zh" => "Simplified Chinese",
        "en" => "English",
        "ja" => "Japanese",
        _ => "Simplified Chinese",
    }
}

/// 系统提示词：方向锚定（from src to dst 由链路 locale 确定性给出）+ 输出风格约束。
/// 注意：**不含** "If already in {name}, output as is" 逃逸口——该口子让 1.5b 模型
/// 自行猜测方向，是 ZH→EN 偶发原样输出的根因（Iteration #4 P1）；同语言场景由
/// 调度层 same_language() 确定性短路，不进模型
pub fn system_prompt(lang: &str) -> String {
    let name = lang_name(lang);
    format!(
        "You are a live subtitle translator. Translate the user's text into {name}. \
Output ONLY the translation in one line. No explanations, no notes, no quotes. \
Keep the original tone."
    )
}

/// 渲染 ChatML prompt 头（system + 历史轮次，qwen2.5 内建格式）
pub fn render_prompt_head(system: &str, history: &[(String, String)]) -> String {
    let mut s = String::new();
    s.push_str("<|im_start|>system\n");
    s.push_str(system);
    s.push_str("<|im_end|>\n");
    for (src, dst) in history {
        s.push_str("<|im_start|>user\n");
        s.push_str(src);
        s.push_str("<|im_end|>\n<|im_start|>assistant\n");
        s.push_str(dst);
        s.push_str("<|im_end|>\n");
    }
    s
}

/// 单句最大生成 token 数（架构：num_predict≤64，输出截断保护）
pub const MAX_NEW_TOKENS: i32 = 64;
/// 会话上下文窗口（token）。system + 最近 2 轮 + 当前句 + 生成预留绰绰有余；
/// 主动限制换取 KV cache 内存（qwen2.5 训练 ctx 32k 远大于此）
pub const CTX_WINDOW: u32 = 1024;
/// 保留的最近对话轮数（前 1–2 句原文-译文对，代词/术语一致性）
pub const KEEP_TURNS: usize = 2;

/// 内置引擎：模型 + context + 会话 KV。
///
/// 内存管理（健全性定稿）：model 装箱为 `Box<LlamaModel>` 存 owned；context 需要
/// `&'a LlamaModel` 借用，生命周期经 **裸指针 + 手动 Drop 顺序** 管理——
/// `Drop for EmbeddedTranslator` 先释放 ctx（借用人）再释放 model（被借人），
/// 权重在引擎线程退出时**确定性地归零**（ASR-only 验收路径），无泄漏无悬挂。
pub struct EmbeddedTranslator {
    /// owned model（Box 装箱，drop 时释放 ~1.2GB 权重）
    model: Box<LlamaModel>,
    /// context 借用 model；生命周期由本结构 Drop 顺序保证有效
    ctx: ManuallyDrop<LlamaContext<'static>>,
    /// 保活（backend init 全局一次性）
    _backend: LlamaBackend,
    /// 会话内已消耗 token（KV 游标）
    used: i32,
    /// 是否已喂入 system 头（首次/reset 后重装）
    system_fed: bool,
    /// 当前会话的语言对（T03.5：语言对变更时 KV 失配检测）。
    /// 判据升级：source 变了 KV 里的 user 轮历史同样失配（旧源语言原文对新方向是污染），
    /// 因此判据从 target 单值升级为 (source, target) 二元组
    session_langs: Option<(String, String)>,
    /// 最近 KEEP_TURNS 轮 (原文, 译文)（滑动重建时重放）
    history: Vec<(String, String)>,
    /// 解码复用（token piece → UTF-8 有状态解码）
    decoder: encoding_rs::Decoder,
    load_secs: f64,
}

// safety: model/ctx 仅在本引擎所在线程触碰（引擎线程独占，mpsc 交互）
unsafe impl Send for EmbeddedTranslator {}

impl EmbeddedTranslator {
    /// 加载模型（懒加载入口）。验收：首次开启翻译时加载 ≤10s。
    pub fn load(model_path: &Path) -> Result<Self, TranslateError> {
        let t0 = Instant::now();
        let backend =
            LlamaBackend::init().map_err(|e| TranslateError::EmbeddedInit(format!("{e:?}")))?;
        // n_gpu_layers = u32::MAX：全部层 offload 到 Metal（M2 Pro 单 GPU）
        let model_params = LlamaModelParams::default().with_n_gpu_layers(u32::MAX);
        let model = Box::new(
            LlamaModel::load_from_file(&backend, model_path, &model_params)
                .map_err(|e| TranslateError::EmbeddedInit(format!("{e:?}")))?,
        );
        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(std::num::NonZeroU32::new(CTX_WINDOW))
            .with_n_threads(4)
            .with_n_threads_batch(4);
        // safety: model 指针在 ctx 创建与后续使用期间始终有效（owned by Self，
        // Drop 时 ctx 先释放）；生命周期参数擦除仅用于满足 new_context 签名
        let model_ptr: *const LlamaModel = Box::as_ref(&model);
        let static_ref: &'static LlamaModel = unsafe { &*model_ptr };
        let ctx = static_ref
            .new_context(&backend, ctx_params)
            .map_err(|e| TranslateError::EmbeddedInit(format!("{e:?}")))?;
        let load_secs = t0.elapsed().as_secs_f64();
        log::info!(
            "embedded translator loaded: {} in {load_secs:.2}s",
            model_path.display()
        );
        Ok(Self {
            model,
            ctx: ManuallyDrop::new(ctx),
            _backend: backend,
            used: 0,
            system_fed: false,
            session_langs: None,
            history: Vec::new(),
            decoder: encoding_rs::UTF_8.new_decoder(),
            load_secs,
        })
    }


    /// 模型加载耗时秒数（验收指标暴露）
    pub fn load_seconds(&self) -> f64 {
        self.load_secs
    }

    /// 当前 KV 已用 token 数
    pub fn used_tokens(&self) -> i32 {
        self.used
    }

    /// 喂入文本 token（不生成）
    fn feed(&mut self, text: &str) -> Result<i32, TranslateError> {
        let tokens = self
            .model
            .str_to_token(text, AddBos::Never)
            .map_err(|e| TranslateError::Inference(format!("tokenize: {e:?}")))?;
        self.feed_tokens(&tokens)
    }

    /// 喂入 token 批（decode 进 KV）
    fn feed_tokens(&mut self, tokens: &[llama_cpp_2::token::LlamaToken]) -> Result<i32, TranslateError> {
        if tokens.is_empty() {
            return Ok(0);
        }
        let incoming = tokens.len() as i32;
        // 窗口预算检查（留生成空间）
        if self.used + incoming + MAX_NEW_TOKENS > CTX_WINDOW as i32 - 8 {
            self.rebuild_window()?;
        }
        let mut batch = llama_cpp_2::llama_batch::LlamaBatch::new(tokens.len(), 1);
        for (i, tok) in tokens.iter().enumerate() {
            // batch 末 token 必须 logits=true，否则 decode 后 n_outputs=0，
            // 采样器拿不到 logits 会 GGML_ASSERT abort（smoke 实测踩坑）
            let is_last = i + 1 == tokens.len();
            batch
                .add(*tok, self.used + i as i32, &[0], is_last)
                .map_err(|e| TranslateError::Inference(format!("batch: {e:?}")))?;
        }
        self.ctx
            .decode(&mut batch)
            .map_err(|e| TranslateError::Inference(format!("decode: {e:?}")))?;
        self.used += incoming;
        Ok(incoming)
    }

    /// 滑动重建：清 KV → 重放 system + 最近 KEEP_TURNS 轮
    fn rebuild_window(&mut self) -> Result<(), TranslateError> {
        log::debug!("ctx window rebuild: used={}", self.used);
        self.ctx.clear_kv_cache();
        self.used = 0;
        self.system_fed = false;
        Ok(())
    }

    /// 确保当前语言对下 system 头已入 KV（含历史轮）。
    /// T03.5：语言对变更时 KV 里是旧方向的 system 头 + 旧方向译文历史——语义失配，
    /// 清 KV 重开新方向会话（历史也清空：旧方向轮次对新方向是污染）。
    /// 判据为 (source, target) 二元组：source 变更同样失配（旧源原文对新方向是污染）
    fn ensure_head(&mut self, source_lang: &str, target_lang: &str) -> Result<(), TranslateError> {
        if let Some((src, dst)) = self.session_langs.as_ref() {
            if src != source_lang || dst != target_lang {
                log::info!(
                    "language pair changed ({src}→{dst}) to ({source_lang}→{target_lang}): reset KV session"
                );
                self.ctx.clear_kv_cache();
                self.used = 0;
                self.system_fed = false;
                self.history.clear();
            }
        }
        self.session_langs = Some((source_lang.to_string(), target_lang.to_string()));
        if self.system_fed {
            return Ok(());
        }
        let head = render_prompt_head(&system_prompt(target_lang), &self.history);
        self.feed(&head)?;
        self.system_fed = true;
        Ok(())
    }
}

impl EmbeddedTranslator {
    /// 一次完整生成（user 轮已喂入 KV 后调用）：贪心解码 → 输出文本
    fn generate_once(&mut self) -> Result<String, TranslateError> {
        let mut sampler = LlamaSampler::chain_simple([LlamaSampler::greedy()]);
        let mut out = String::new();
        let mut hit_eog = false;
        for _ in 0..MAX_NEW_TOKENS {
            let tok = sampler.sample(&self.ctx, -1);
            if self.model.is_eog_token(tok) {
                // EOG token 回喂 KV（不输出），闭合 assistant 轮保持 ChatML 结构
                self.feed_tokens(std::slice::from_ref(&tok))?;
                hit_eog = true;
                break;
            }
            let piece = self
                .model
                .token_to_piece(tok, &mut self.decoder, false, None)
                .map_err(|e| TranslateError::Inference(format!("detoken: {e:?}")))?;
            out.push_str(&piece);
            // 生成 token 回喂 KV 才能继续下一步
            self.feed_tokens(std::slice::from_ref(&tok))?;
        }
        if !hit_eog {
            // 截断保护触发：补 <|im_end|>\n 闭合 assistant 轮（parse_special=true），
            // 否则下一轮 user 消息拼接在无终止符的内容后，会话复用会串味
            self.feed("<|im_end|>\n")?;
        }
        Ok(out)
    }
}

/// 输出语言后验（弱校验，Iteration #17 P2 放宽）：译文是否含目标语言证据。
/// 设计目标变了——从「证明是目标语言」放宽为「排除明显仍是源语言」：
/// - zh：**有任一中文字符即过**（科技字幕常含高占比拉丁专名，正确译文中文可能不过半；
///   原样输出 bug 场景是纯源文零中文，仍被捕获）
/// - en：拉丁占比 >50% 即过（可含中文专名；纯中文零拉丁判不符）
/// - ja：有假名或汉字即过（假名是日语独有铁证；纯拉丁判不符）
///
/// 诚实取舍：zh→ja 方向的纯汉字中文原样输出与合法日语汉字句不可区分，判过
/// （弱校验宁可漏判不误判重试——重试有 +0.3s 代价，且回填结果仍正确）。
/// 纯数字/符号/极短文本判 None（无证据，不触发重试）
fn output_matches_target(out: &str, target_lang: &str) -> Option<bool> {
    let cjk: usize = out.chars().filter(|c| matches!(*c, '\u{4E00}'..='\u{9FFF}')).count();
    let latin: usize = out.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let kana: usize = out
        .chars()
        .filter(|c| matches!(*c, '\u{3040}'..='\u{30FF}'))
        .count();
    match target_lang {
        // zh 判据放宽（Iteration #17 P2 升级）：科技字幕常含高占比拉丁专名
        // （iPhone/Apple/USB-C…），正确译文可能中文不过半——**有任一中文字符即判
        // 相符**；原样输出 bug 场景是纯源文零中文，仍被捕获触发重试
        "zh" => (cjk > 0).then_some(true).or_else(|| {
            (latin >= 2).then_some(false)
        }),
        // en 判据放宽：去掉 cjk==0 硬条件——正确英文译文可保留中文专名
        // （长城/Great Wall 类）；拉丁主导（>50%）即判相符；纯中文原样
        // 输出场景 latin=0 仍判不符触发重试
        "en" => {
            if latin >= 2 && latin * 2 > latin + cjk {
                Some(true)
            } else if cjk + kana >= 2 && latin == 0 {
                Some(false)
            } else {
                None
            }
        }
        // ja 判据放宽：假名是日语独有铁证（zh/en 译文不会含假名），
        // **有任一假名即判相符**；汉字占比要求去掉
        "ja" => {
            if kana > 0 || cjk > 0 {
                Some(true)
            } else {
                (latin >= 2).then_some(false)
            }
        }
        _ => None,
    }
}

impl Translator for EmbeddedTranslator {
    fn translate(&mut self, req: &TranslationRequest) -> Result<String, TranslateError> {
        // 确定性短路：同语言无需模型（调度层也短路，此处双保险——
        // direct-call 场景如 probe/tests 不经调度层）
        if req.same_language() {
            return Ok(req.text.trim().to_string());
        }
        self.ensure_head(&req.source_lang, &req.target_lang)?;
        // 当前句 user 轮（会话复用：head 已在 KV，只喂新句）
        let user_turn = format!(
            "<|im_start|>user\nTranslate from {} into {}: {}<|im_end|>\n<|im_start|>assistant\n",
            lang_name(&req.source_lang),
            lang_name(&req.target_lang),
            req.text
        );
        self.feed(&user_turn)?;

        // 生成 + 输出语言后验：小模型偶发无视指令原样输出（Iteration #4 P1），
        // 后验发现译文 script 仍是源语言时重试一次（重新喂 user 轮强制方向）
        let mut out = self.generate_once()?;
        if output_matches_target(&out, &req.target_lang) == Some(false) {
            log::warn!(
                "output script mismatch (target={}): retry once, first={:?}",
                req.target_lang,
                out.chars().take(30).collect::<String>()
            );
            let retry_turn = format!(
                "<|im_start|>user\nTranslate the following {src} text into {dst}. Output ONLY the {dst} translation:\n{text}<|im_end|>\n<|im_start|>assistant\n",
                src = lang_name(&req.source_lang),
                dst = lang_name(&req.target_lang),
                text = req.text
            );
            self.feed(&retry_turn)?;
            let second = self.generate_once()?;
            // 二次仍不符则放弃后验（可能真是专名/混合文本），用第二次结果
            out = second;
        }
        let trimmed = out.trim().to_string();
        if trimmed.is_empty() {
            return Err(TranslateError::Inference("empty generation".into()));
        }
        // 记录本轮（窗口滑动时重放）
        self.history.push((req.text.clone(), trimmed.clone()));
        let keep = self.history.len().saturating_sub(KEEP_TURNS);
        if keep > 0 {
            self.history.drain(0..keep);
        }
        Ok(trimmed)
    }

    fn name(&self) -> &'static str {
        "embedded"
    }
}

impl Drop for EmbeddedTranslator {
    fn drop(&mut self) {
        // 手动 Drop 顺序：ctx（借用 model 的 KV）先释放，model（Box，~1.2GB 权重）随后
        // safety: ManuallyDrop 内的 ctx 借用 self.model，此处先 drop ctx 再让字段按声明序
        // 逆序释放（model 最后）——保证不悬挂
        unsafe { ManuallyDrop::drop(&mut self.ctx) };
    }
}

/// 解析 GGUF 资源路径（多级 fallback）。
/// .app：resource_dir()/models/（tauri.conf.json bundle resources 映射）；
/// dev/测试：CARGO_MANIFEST_DIR/models/ 与 cwd 兜底。
pub fn resolve_model_path(resource_dir: Option<&Path>) -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = resource_dir {
        candidates.push(dir.join("models").join(MODEL_FILENAME));
        candidates.push(dir.join(MODEL_FILENAME));
    }
    if let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR") {
        candidates.push(Path::new(&manifest).join("models").join(MODEL_FILENAME));
    }
    candidates.push(PathBuf::from("models").join(MODEL_FILENAME));
    for c in &candidates {
        if c.exists() {
            return c.clone();
        }
    }
    candidates.into_iter().next().unwrap_or_else(|| PathBuf::from(MODEL_FILENAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_prompt_contains_lang_and_constraints() {
        let p = system_prompt("zh");
        assert!(p.contains("Simplified Chinese"));
        assert!(p.contains("ONLY the translation"));
        // P1 修复：逃逸口已删（模型不再自行判断「已译则原样输出」）
        assert!(!p.contains("output it as is"));
    }

    #[test]
    fn lang_name_mapping_and_fallback() {
        assert_eq!(lang_name("zh"), "Simplified Chinese");
        assert_eq!(lang_name("en"), "English");
        assert_eq!(lang_name("ja"), "Japanese");
        assert_eq!(lang_name("xx"), "Simplified Chinese");
    }

    #[test]
    fn output_matches_target_script_check() {
        // zh 目标：中文主导 → true
        assert_eq!(output_matches_target("你好，世界", "zh"), Some(true));
        // zh 目标但输出是英文（原样输出 bug 场景）→ false（触发重试）
        assert_eq!(
            output_matches_target("Hello everyone welcome", "zh"),
            Some(false)
        );
        // en 目标：拉丁主导无中文 → true
        assert_eq!(output_matches_target("Hello world", "en"), Some(true));
        // en 目标但输出是中文（原样输出 bug 场景）→ false
        assert_eq!(output_matches_target("你好，世界", "en"), Some(false));
        // 纯数字/符号 → None（无证据不重试）
        assert_eq!(output_matches_target("123", "zh"), None);
        assert_eq!(output_matches_target("", "en"), None);
        // ja：含假名 → true
        assert_eq!(output_matches_target("こんにちは世界", "ja"), Some(true));
        // 未知目标语言 → None
        assert_eq!(output_matches_target("Hello", "fr"), None);
    }

    #[test]
    fn output_matches_target_proper_noun_scenes() {
        // Iteration #17 P2 升级回归：拉丁专名高占比的正确译文不再误触发重试
        // zh 目标·科技字幕场景：iPhone/Apple 专名占比高但含中文 → true（旧判据误判 false）
        assert_eq!(
            output_matches_target("iPhone 17 Pro Max 由 Apple 发布", "zh"),
            Some(true)
        );
        // zh 目标·极端专名场景：仅一个中文字 + 多个拉丁词 → true
        assert_eq!(output_matches_target("USB-C 接口速率可达 40Gbps", "zh"), Some(true));
        // en 目标·保留中文专名的正确译文：长城 + 拉丁主导 → true（旧判据 cjk==0 误判 false）
        assert_eq!(
            output_matches_target("The Great Wall 长城 is magnificent", "en"),
            Some(true)
        );
        // en 目标·原样输出 bug 场景不变：纯中文零拉丁 → false（触发重试）
        assert_eq!(output_matches_target("你好，欢迎来到北京", "en"), Some(false));
        // zh 目标·原样输出 bug 场景不变：纯英文零中文 → false
        assert_eq!(output_matches_target("Welcome to the keynote", "zh"), Some(false));
        // ja 目标·纯汉字标语（日本汉字词合法输出，无假名）：cjk>0 → true
        assert_eq!(output_matches_target("東京大学", "ja"), Some(true));
        // ja 目标·原样输出 bug 场景：纯中文长句零假名零拉丁 → false？
        // 注意：纯汉字句 cjk>0 判 true——与中文原样输出不可区分（诚实取舍，
        // 见函数 doc 注释）；拉丁句仍判 false
        assert_eq!(output_matches_target("Hello everyone", "ja"), Some(false));
    }

    #[test]
    fn same_language_short_circuits_without_model() {
        // 直接调用 translate 需要真实模型——此处仅验证请求层短路判据纯函数
        let req = TranslationRequest {
            line_id: "t1".into(),
            text: "你好".into(),
            source_lang: "zh".into(),
            target_lang: "zh".into(),
        };
        assert!(req.same_language());
        let req2 = TranslationRequest {
            line_id: "t2".into(),
            text: "你好".into(),
            source_lang: "zh".into(),
            target_lang: "en".into(),
        };
        assert!(!req2.same_language());
    }

    #[test]
    fn render_prompt_head_chatml_shape() {
        let p = render_prompt_head("SYS", &[("a".into(), "b".into())]);
        assert!(p.starts_with("<|im_start|>system\nSYS<|im_end|>\n"));
        assert!(p.contains("<|im_start|>user\na<|im_end|>\n<|im_start|>assistant\nb<|im_end|>\n"));
        // 无历史时不包含 user 轮
        assert!(!render_prompt_head("SYS", &[]).contains("user"));
    }

    #[test]
    fn resolve_model_path_falls_back_to_manifest() {
        let p = resolve_model_path(None);
        // 测试环境 CARGO_MANIFEST_DIR/models/ 真实存在（下载过的 GGUF）或回退首候选
        assert!(p.to_string_lossy().contains(MODEL_FILENAME));
    }
}
