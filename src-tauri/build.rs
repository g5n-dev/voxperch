//! Swift dylib 链接修复 + Tauri 资源构建。
//!
//! # 背景（T02 实测根因）
//! cidre 0.26.2 `swift/concurrency.rs` 的 `#[link(name = "swift_Concurrency")]`
//! 无条件写入链接指令（即使未启用 swift feature 且二进制零符号引用）。
//! CLT clang 在资源目录找到的 dylib 其 install_name 为
//! `@rpath/libswift_Concurrency.dylib`，rpath 无解析目标 → 运行时 dyld 报
//! Library not loaded。
//!
//! # 修复原理
//! 造一个空 stub dylib，install_name 直接指向系统绝对路径
//! `/usr/lib/swift/libswift_Concurrency.dylib`（dyld shared cache 内可解析，
//! `ls` 不可见但加载正常），放入本 crate 的链接搜索路径。链接器按
//! -lswift_Concurrency 搜索时优先拾取 stub，最终产物的 LC_LOAD_DYLIB
//! 即为系统绝对路径，零运行时环境变量、零后处理。
//! 已在 PoC（/tmp/tap-poc）验证：构建产物直接运行，tap PCM 正常。

use std::path::PathBuf;
use std::process::Command;

const SYSTEM_SWIFT_CONCURRENCY: &str = "/usr/lib/swift/libswift_Concurrency.dylib";

fn build_swift_concurrency_stub(out_dir: &PathBuf) -> PathBuf {
    let stub = out_dir.join("libswift_Concurrency.dylib");
    // stub 只依赖 OUT_DIR（cargo 每次构建路径稳定），存在即跳过重编
    if stub.exists() {
        return stub;
    }
    let src = out_dir.join("swift_stub.c");
    std::fs::write(&src, "// empty stub: only install_name matters\n").expect("write stub.c");

    let status = Command::new("cc")
        .arg("-dynamiclib")
        .arg(format!("-Wl,-install_name,{SYSTEM_SWIFT_CONCURRENCY}"))
        .arg("-o")
        .arg(&stub)
        .arg(&src)
        .status()
        .expect("spawn cc");
    assert!(status.success(), "swift_Concurrency stub dylib build failed");
    stub
}

fn main() {
    // 1. Swift Concurrency dylib stub（见模块注释；仅 macOS 且 cc 可用时生效）
    if cfg!(target_os = "macos") {
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        let stub = build_swift_concurrency_stub(&out_dir);
        let search_dir = stub
            .parent()
            .expect("stub parent dir")
            .to_string_lossy()
            .to_string();
        println!("cargo:rustc-link-search=native={search_dir}");
        // stub 内容不变不重编：探针指向不存在的文件保证 build.rs 不会被
        // 因 stub 变化而重跑（存在即跳过逻辑已处理幂等）
        println!("cargo:rerun-if-changed=build.rs");
        println!("cargo:rustc-link-arg=-Wl,-headerpad_max_install_names");
    }

    // 2. Tauri 标准构建
    tauri_build::build();
}
