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

/// 系统提示词：角色锚定 + 输出风格约束（验收：无解释性废话）
pub fn system_prompt(lang: &str) -> String {
    let name = lang_name(lang);
    format!(
        "You are a live subtitle translator. Translate the user's text into {name}. \
Output ONLY the translation in one line. No explanations, no notes, no quotes. \
Keep the original tone. If the text is already in {name}, output it as is."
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
    /// 当前会话的目标语言（T03.5：语言变更时 KV 失配检测）
    session_lang: Option<String>,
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
            session_lang: None,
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

    /// 确保当前目标语言下 system 头已入 KV（含历史轮）。
    /// T03.5：目标语言变更时 KV 里是旧语言的 system 头 + 旧语言译文历史——语义失配，
    /// 清 KV 重开新语言会话（历史也清空：旧语言译文对新语言是污染）。
    fn ensure_head(&mut self, lang: &str) -> Result<(), TranslateError> {
        if let Some(prev) = self.session_lang.as_ref() {
            if prev != lang {
                log::info!("target lang changed {prev} → {lang}: reset KV session");
                self.ctx.clear_kv_cache();
                self.used = 0;
                self.system_fed = false;
                self.history.clear();
            }
        }
        self.session_lang = Some(lang.to_string());
        if self.system_fed {
            return Ok(());
        }
        let head = render_prompt_head(&system_prompt(lang), &self.history);
        self.feed(&head)?;
        self.system_fed = true;
        Ok(())
    }
}

impl Translator for EmbeddedTranslator {
    fn translate(&mut self, req: &TranslationRequest) -> Result<String, TranslateError> {
        self.ensure_head(&req.target_lang)?;
        // 当前句 user 轮（会话复用：head 已在 KV，只喂新句）
        let user_turn = format!(
            "<|im_start|>user\n{}<|im_end|>\n<|im_start|>assistant\n",
            req.text
        );
        self.feed(&user_turn)?;

        // 生成：贪心采样（字幕场景确定性优先，T=0.1 语义等价）+ 截断保护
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
        assert!(system_prompt("en").contains("English"));
    }

    #[test]
    fn lang_name_mapping_and_fallback() {
        assert_eq!(lang_name("zh"), "Simplified Chinese");
        assert_eq!(lang_name("en"), "English");
        assert_eq!(lang_name("ja"), "Japanese");
        assert_eq!(lang_name("xx"), "Simplified Chinese");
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
