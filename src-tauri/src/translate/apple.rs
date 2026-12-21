//! Apple Translation bridge. Swift owns the translation session and language download UI.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::time::Duration;

use super::{TranslateError, TranslationRequest, Translator};

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);

type Callback = extern "C" fn(*mut c_void, i32, *const c_char);
type Reply = (i32, Option<String>);

extern "C" {
    fn ls_apple_translate(
        source: *const c_char,
        target: *const c_char,
        text: *const c_char,
        context: *mut c_void,
        callback: Callback,
    );
    fn ls_apple_translation_status(
        source: *const c_char,
        target: *const c_char,
        context: *mut c_void,
        callback: Callback,
    );
    fn ls_apple_prepare_translation(
        source: *const c_char,
        target: *const c_char,
        context: *mut c_void,
        callback: Callback,
    );
}

extern "C" fn receive_reply(context: *mut c_void, status: i32, message: *const c_char) {
    // Swift calls back exactly once. It owns the message until this callback returns.
    let sender = unsafe { Box::from_raw(context.cast::<SyncSender<Reply>>()) };
    let message = if message.is_null() {
        None
    } else {
        Some(
            unsafe { CStr::from_ptr(message) }
                .to_string_lossy()
                .into_owned(),
        )
    };
    let _ = sender.send((status, message));
}

fn input(value: &str) -> Result<CString, TranslateError> {
    CString::new(value).map_err(|_| TranslateError::Inference("文本包含空字符".into()))
}

fn invoke(
    start: impl FnOnce(*mut c_void, Callback),
    timeout: Option<Duration>,
) -> Result<Reply, TranslateError> {
    let (sender, receiver) = sync_channel::<Reply>(1);
    // Swift keeps this sender until it invokes the callback, even if Rust times out first.
    let context = Box::into_raw(Box::new(sender)).cast();
    start(context, receive_reply);
    match timeout {
        Some(timeout) => receiver.recv_timeout(timeout).map_err(|e| match e {
            RecvTimeoutError::Timeout => TranslateError::Timeout,
            RecvTimeoutError::Disconnected => TranslateError::Cancelled,
        }),
        None => receiver.recv().map_err(|_| TranslateError::Cancelled),
    }
}

fn unavailable(status: i32, detail: Option<String>) -> TranslateError {
    TranslateError::AppleUnavailable(match status {
        1 => "系统翻译语言包尚未下载，请在设置中下载".into(),
        2 => "系统翻译不支持当前语言组合".into(),
        4 => "系统翻译需要 macOS 26 或更新版本".into(),
        _ => detail.unwrap_or_else(|| "系统翻译暂不可用".into()),
    })
}

pub fn status(source: &str, target: &str) -> Result<&'static str, TranslateError> {
    let source = input(source)?;
    let target = input(target)?;
    let (code, _) = invoke(
        |context, callback| unsafe {
            ls_apple_translation_status(source.as_ptr(), target.as_ptr(), context, callback);
        },
        Some(RESPONSE_TIMEOUT),
    )?;
    Ok(match code {
        0 => "installed",
        1 => "supported",
        2 => "unsupported",
        _ => "unavailable",
    })
}

pub fn prepare(source: &str, target: &str) -> Result<(), TranslateError> {
    let source = input(source)?;
    let target = input(target)?;
    let (code, detail) = invoke(
        |context, callback| unsafe {
            ls_apple_prepare_translation(source.as_ptr(), target.as_ptr(), context, callback);
        },
        None,
    )?;
    if code == 0 {
        Ok(())
    } else {
        Err(unavailable(code, detail))
    }
}

pub struct AppleTranslator;

impl Translator for AppleTranslator {
    fn translate(&mut self, request: &TranslationRequest) -> Result<String, TranslateError> {
        let source = input(&request.source_lang)?;
        let target = input(&request.target_lang)?;
        let text = input(&request.text)?;
        let (code, message) = invoke(
            |context, callback| unsafe {
                ls_apple_translate(
                    source.as_ptr(),
                    target.as_ptr(),
                    text.as_ptr(),
                    context,
                    callback,
                );
            },
            Some(RESPONSE_TIMEOUT),
        )?;
        if code != 0 {
            return Err(unavailable(code, message));
        }
        message
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| TranslateError::Inference("系统翻译返回空文本".into()))
    }

    fn name(&self) -> &'static str {
        "apple"
    }
}
