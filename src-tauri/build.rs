//! 构建脚本：
//! 1. Swift 桥（swift/*.swift）→ object → libtool 静态库 → cargo 链接（T02.5）
//! 2. Swift Concurrency 链接搜索路径（T02/T02.5 根因修复）
//! 3. Info.plist 嵌入裸二进制（dev 场景 TCC 兜底；bundle 产物由 Tauri 合并 plist）
//! 4. Tauri 标准构建
//!
//! # Swift 桥编译链（T02.5 PoC /tmp/speech-poc 验证）
//! swiftc -emit-library 产出的是 dylib 不是静态库（Mach-O dynamically linked
//! shared library）——必须 `-emit-object` + `libtool -static` 重打包，否则
//! rustc 报 "Unsupported archive identifier"。
//! 链接时需要 -framework Speech -framework AVFoundation；Swift 运行时符号
//! （swift_allocObject 等）由系统 Swift 运行时 dylib 解析（macOS 26 起
//! /usr/lib/swiftCore.dylib 在 dyld shared cache）。
//!
//! # Swift Concurrency 根因（T02.5 定案）
//! cidre 0.26.2 swift/concurrency.rs 无条件写 `#[link(name="swift_Concurrency")]`。
//! SDK 其实自带 `usr/lib/swift/libswift_Concurrency.tbd`（install-name 指向
//! /usr/lib/swift/ 系统路径），但 rustc/cc 默认链接搜索路径只覆盖 `usr/lib`，
//! 不含 `usr/lib/swift` 子目录 → 找不到。修复：显式 link-search 到 SDK 的
//! `usr/lib/swift` 即可（/tmp/tbd-gen/t6 实测 LINK OK + 运行 exit=0）。
//! 早期 T02 的自制 stub dylib / T02.5 中期的 dyld_info 自制 .tbd 方案全部废弃。

use std::path::{Path, PathBuf};
use std::process::Command;

/// Swift 桥源文件（相对本 build.rs 所在 crate 根）
const SWIFT_SOURCES: &[&str] = &[
    "swift/SpeechAsrBridge.swift",
    "swift/SpeechPunctuation.swift",
    "swift/AppleTranslationBridge.swift",
    "swift/CaptionTransition.swift",
    "swift/CaptionEntities.swift",
    "swift/NotesBridge.swift",
    "swift/CalendarBridge.swift",
    "swift/PermissionGuide.swift",
    "swift/MicrophoneAccess.swift",
    "swift/AudioService.swift",
];

fn run_or_panic(cmd: &mut Command, what: &str) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("spawn {what}: {e}"));
    assert!(status.success(), "{what} failed: {status:?} (cmd={cmd:?})");
}

/// Swift Concurrency 链接修复（T02/T02.5 根因定案）：
/// cidre 0.26.2 无条件 `#[link(name="swift_Concurrency")]` + speech_bridge.o 的
/// autolink 指令都会触发 `-lswift_Concurrency`，而 ld 解析时：
/// ① cc 把全部 `-L` 排在 `-l` 之后，顺序语义不可依赖；
/// ② ld 默认搜索路径含 CLT 资源目录 usr/lib/swift-5.5/macosx，其
///   libswift_Concurrency.dylib 的 install_name=@rpath（release LTO 下还会缺
///   swift_task_* 符号）→ 裸二进制运行必崩；
/// ③ SDK `usr/lib/swift/libswift_Concurrency.tbd` 才是正确目标（install-name
///   为 /usr/lib/swift 绝对路径，dyld shared cache 解析）。
/// 修复：把 SDK tbd 复制进 OUT_DIR（rustc -L 搜索首位），无论 ld 何时解析
/// `-l` 都必然命中正版 tbd。实测链路：/tmp/tbd-gen/t6 + tauri build。
fn link_swift_sdk_dir(out_dir: &Path) {
    let out = Command::new("xcrun")
        .args(["--show-sdk-path"])
        .output()
        .expect("spawn xcrun --show-sdk-path");
    assert!(out.status.success(), "xcrun --show-sdk-path failed: {out:?}");
    let sdk = String::from_utf8(out.stdout).expect("sdk path utf8").trim().to_string();
    let swift_dir = PathBuf::from(&sdk).join("usr/lib/swift");
    let sdk_tbd = swift_dir.join("libswift_Concurrency.tbd");
    assert!(
        sdk_tbd.exists(),
        "SDK swift lib dir broken: {} missing (install Command Line Tools)",
        sdk_tbd.display()
    );
    // 复制进 OUT_DIR：-L 首位确定性命中（每次 build.rs 重跑 OUT_DIR hash 变化，
    // tbd 必须跟着重建，不能依赖手动 cp 的历史残留）
    let out_tbd = out_dir.join("libswift_Concurrency.tbd");
    std::fs::copy(&sdk_tbd, &out_tbd).unwrap_or_else(|e| {
        panic!("copy {} -> {}: {e}", sdk_tbd.display(), out_tbd.display())
    });
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-search=native={}", swift_dir.display());
}

/// Swift 桥静态库：swiftc -emit-object → libtool -static（T02.5 PoC 验证链路）
fn build_speech_bridge(out_dir: &Path, crate_dir: &Path) -> PathBuf {
    let lib = out_dir.join("libvp_speech_bridge.a");
    // 源码不变则跳过重编（swiftc 全量编译 ~1s，libtool 打包 <0.1s）
    let newest_src = SWIFT_SOURCES
        .iter()
        .copied()
        .chain(std::iter::once("build.rs"))
        .map(|s| {
            let p = crate_dir.join(s);
            (
                p.clone(),
                std::fs::metadata(&p)
                    .and_then(|m| m.modified())
                    .ok(),
            )
        })
        .max_by_key(|(_, m)| *m);
    let need_rebuild = match (newest_src, lib.metadata().and_then(|m| m.modified()).ok()) {
        (Some((_, Some(src_m))), Some(lib_m)) => src_m > lib_m,
        _ => true,
    };
    if !need_rebuild {
        return lib;
    }

    let obj = out_dir.join("speech_bridge.o");
    let mut swiftc = Command::new("swiftc");
    swiftc
        .args(["-O", "-whole-module-optimization", "-parse-as-library", "-emit-object"])
        .arg("-target")
        .arg("arm64-apple-macos14.2") // 架构最低版本线（Process Tap 同线）
        .arg("-o")
        .arg(&obj);
    for s in SWIFT_SOURCES {
        swiftc.arg(crate_dir.join(s));
    }
    run_or_panic(&mut swiftc, "swiftc bridges");

    run_or_panic(
        Command::new("libtool")
            .args(["-static", "-o"])
            .arg(&lib)
            .arg(&obj),
        "libtool repackage speech bridge",
    );
    lib
}

fn main() {
    let crate_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));

    if cfg!(target_os = "macos") {
        // 1. Swift Concurrency 链接搜索路径（T02/T02.5 根因修复）
        link_swift_sdk_dir(&out_dir);

        // 2. Swift 桥静态库 + 框架链接（T02.5）
        let bridge = build_speech_bridge(&out_dir, &crate_dir);
        println!(
            "cargo:rustc-link-search=native={}",
            bridge.parent().expect("bridge parent").display()
        );
        println!("cargo:rustc-link-lib=static=vp_speech_bridge");
        println!("cargo:rustc-link-lib=framework=Speech");
        println!("cargo:rustc-link-lib=framework=NaturalLanguage");
        println!("cargo:rustc-link-lib=dylib=swiftNaturalLanguage");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=WebKit");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
        println!("cargo:rustc-link-lib=framework=EventKit");
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,FoundationModels");
        println!("cargo:rustc-link-lib=framework=SwiftUI");
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,Translation");
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,_Translation_SwiftUI");
        // Swift 运行时（macOS 26 shared cache；显式声明让链接器保留符号）。
        // swift_Concurrency 必须显式声明：仅靠 speech_bridge.o 的 autolink 指令时，
        // ld 会拾取 CLT 资源目录 usr/lib/swift-5.5/macosx 的 install_name=@rpath
        // dylib → 裸二进制无 LC_RPATH 运行必崩。显式 -l 走 SDK tbd（绝对路径）。
        println!("cargo:rustc-link-lib=dylib=swift_Concurrency");
        println!("cargo:rustc-link-lib=dylib=swiftCore");
        println!("cargo:rustc-link-lib=dylib=swiftFoundation");
        println!("cargo:rustc-link-lib=dylib=swiftDispatch");
        println!("cargo:rustc-link-lib=dylib=swiftObjectiveC");
        println!("cargo:rustc-link-lib=dylib=swiftCoreFoundation");
        println!("cargo:rustc-link-lib=dylib=swiftAVFoundation");
        // 兜底 rpath：任何 @rpath 形态的 swift 运行时引用都解析到系统
        // /usr/lib/swift（dyld shared cache，全 macOS 可用）
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");

        // 3. Info.plist 嵌入裸二进制（dev TCC 兜底；bundle 由 Tauri 合并 src-tauri/Info.plist）
        let plist = crate_dir.join("Info.plist");
        if plist.exists() {
            println!(
                "cargo:rustc-link-arg=-Wl,-sectcreate,__INFO_PLIST,__info_plist,{}",
                plist.display()
            );
        }

        println!("cargo:rerun-if-changed=build.rs");
        for source in SWIFT_SOURCES {
            println!("cargo:rerun-if-changed={source}");
        }
        println!("cargo:rerun-if-changed=Info.plist");
        println!("cargo:rustc-link-arg=-Wl,-headerpad_max_install_names");
    }

    // 4. Tauri 标准构建
    tauri_build::build();
}
