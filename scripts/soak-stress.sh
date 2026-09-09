#!/usr/bin/env bash
# T03.5 长跑压测一键封装（2h soak / 任意时长）：
#   ./scripts/soak-stress.sh [minutes] [audio-mode]
#     minutes     默认 120（T03.5 验收 2h）；30 = 30min 中档；10 = 快检
#     audio-mode  silent（默认，无人值守零外放）/ sfx（人工在场）/ none
#
# 做的事：
#   1. caffeinate -i 包住 cargo test 进程树（防系统空闲睡眠；进程退出自动解除）
#   2. cd src-tauri（.cargo/config.toml 的 CXXFLAGS 绕过仅 cwd 在 src-tauri 内生效）
#   3. STRESS_SECS/STRESS_AUDIO 透传给 stress_smoke（参数语义见 tests/stress_smoke.rs 头注释）
#   4. 日志 tee 到 ../live-subtitles-plan/artifacts/soak-{ts}-{min}m-{mode}.log
#   5. 结束提取 PASS/FAIL 摘要（心跳/音频/翻译/RSS 关键行）
#
# 退出码：0 = 压测断言全过；1 = 参数/编译/断言失败

set -euo pipefail

REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
PLAN_ARTIFACTS="${REPO_DIR}/../live-subtitles-plan/artifacts"

MINUTES="${1:-120}"
AUDIO_MODE="${2:-silent}"

if ! [[ "$MINUTES" =~ ^[0-9]+$ ]] || [ "$MINUTES" -lt 1 ] || [ "$MINUTES" -gt 240 ]; then
    echo "ERROR: minutes 需为 1-240 整数，收到 '$MINUTES'" >&2
    exit 1
fi
SECS=$((MINUTES * 60))

if ! mkdir -p "$PLAN_ARTIFACTS" 2>/dev/null; then
    echo "WARN: 日志目录不可写（$PLAN_ARTIFACTS），日志仅输出到终端" >&2
    LOG="/dev/null"
else
    TS="$(date +%Y%m%d-%H%M%S)"
    LOG="$PLAN_ARTIFACTS/soak-${TS}-${MINUTES}m-${AUDIO_MODE}.log"
fi

echo "== soak-stress: ${MINUTES}min audio=${AUDIO_MODE} =="
echo "== log: ${LOG} =="

cd "$REPO_DIR/src-tauri"

# caffeinate 作父进程直接包住 cargo（env 透传；cargo 退出即解除防睡）
STRESS_SECS="$SECS" STRESS_AUDIO="$AUDIO_MODE" caffeinate -i \
    cargo test --test stress_smoke -- --ignored --nocapture 2>&1 | tee "$LOG"
TEST_RC="${PIPESTATUS[0]}"

echo
echo "== 摘要（${LOG}）=="
grep -E "压测结果|心跳: |音频累计|翻译回填|RSS: |STRESS SLICE|error\[|panicked" "$LOG" || true

exit "$TEST_RC"
