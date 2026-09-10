#!/usr/bin/env bash
# T03.5 长跑压测一键封装（2h soak / 任意时长）：
#   ./scripts/soak-stress.sh [minutes] [audio-mode] [--bg]
#     minutes     默认 120（T03.5 验收 2h）；30 = 30min 中档；10 = 快检
#     audio-mode  silent（默认，无人值守零外放）/ sfx（人工在场）/ none
#     --bg        守护模式：脱离当前 shell 会话（setsid 新会话 + nohup + disown），
#                 日志/状态落盘，适合无人值守长跑（进程不再随自动化会话回收被杀）
#
# 做的事：
#   1. caffeinate -i 包住 cargo test 进程树（防系统空闲睡眠；进程退出自动解除）
#   2. cd src-tauri（.cargo/config.toml 的 CXXFLAGS 绕过仅 cwd 在 src-tauri 内生效）
#   3. STRESS_SECS/STRESS_AUDIO 透传给 stress_smoke（参数语义见 tests/stress_smoke.rs 头注释）
#   4. 日志 tee 到 ../live-subtitles-plan/artifacts/soak-{ts}-{min}m-{mode}.log
#   5. 结束提取 PASS/FAIL 摘要（心跳/音频/翻译/RSS 关键行）
#   6. 状态文件 soak-{ts}.status：RUNNING → PASS/FAIL/KILLED（供无人值守轮询判活）
#
# 守护化背景（2026-09-10，iteration-log #13）：09-10 凌晨 120m soak 在 87.5min 处
# 被外部杀死——173 个数据点全部健康、无 panic/无崩溃报告/系统未重启，根因是发起
# soak 的自动化会话被回收时连带清理了进程树（进程未脱离会话进程组）。
#
# 退出码：0 = 压测断言全过；1 = 参数/编译/断言失败；2 = 已有 soak 在跑（幂等拒绝）

set -euo pipefail

REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
PLAN_ARTIFACTS="${REPO_DIR}/../live-subtitles-plan/artifacts"

MINUTES="${1:-120}"
AUDIO_MODE="${2:-silent}"
BG_FLAG="${3:-}"

if ! [[ "$MINUTES" =~ ^[0-9]+$ ]] || [ "$MINUTES" -lt 1 ] || [ "$MINUTES" -gt 240 ]; then
    echo "ERROR: minutes 需为 1-240 整数，收到 '$MINUTES'" >&2
    exit 1
fi
SECS=$((MINUTES * 60))

if ! mkdir -p "$PLAN_ARTIFACTS" 2>/dev/null; then
    echo "WARN: 日志目录不可写（$PLAN_ARTIFACTS），日志仅输出到终端" >&2
    LOG="/dev/null"
    STATUS_FILE=""
else
    TS="$(date +%Y%m%d-%H%M%S)"
    LOG="$PLAN_ARTIFACTS/soak-${TS}-${MINUTES}m-${AUDIO_MODE}.log"
    STATUS_FILE="$PLAN_ARTIFACTS/soak-${TS}.status"
fi

# ---------- 幂等保护：同批 artifacts 下已有 RUNNING soak 则拒绝启动 ----------
if [ -n "$STATUS_FILE" ] && [ -f "$STATUS_FILE" ]; then
    echo "ERROR: 状态文件已存在：$STATUS_FILE（避免双跑，先处理后再启动）" >&2
    exit 2
fi
for st in "$PLAN_ARTIFACTS"/soak-*.status; do
    [ -e "$st" ] || continue
    if grep -q "RUNNING" "$st" 2>/dev/null; then
        PID_LINE="$(grep -oE 'pid=[0-9]+' "$st" | head -1)"
        PID="${PID_LINE#pid=}"
        if [ -n "${PID:-}" ] && kill -0 "$PID" 2>/dev/null; then
            echo "ERROR: 已有 soak 在跑（$st, $PID_LINE 存活），拒绝双跑" >&2
            exit 2
        fi
        # RUNNING 但进程已死：标记 KILLED 后放行（上次中断的场景）
        echo "KILLED pid=$PID ended=$(date +%Y-%m-%dT%H:%M:%S) reason=process-vanished" >> "$st"
        echo "WARN: 发现僵死状态 ${st}（pid ${PID} 已不存在），已标记 KILLED" >&2
    fi
done

echo "== soak-stress: ${MINUTES}min audio=${AUDIO_MODE} bg=${BG_FLAG:--} =="

# ---------- 守护模式：脱离会话后由子 shell 完成全部工作 ----------
if [ "$BG_FLAG" = "--bg" ]; then
    # python3 setsid：POSIX 标准 API 创建新会话（macOS 无 setsid(1) 命令）
    # nohup：忽略 SIGHUP；shell 退出后立即 disown —— 三重防护脱离父会话
    RUNNER="$PLAN_ARTIFACTS/soak-${TS}.runner.sh"
    cat > "$RUNNER" <<EOF
#!/usr/bin/env bash
cd "$REPO_DIR"
exec "$0" "$MINUTES" "$AUDIO_MODE" "__bg_child__"
EOF
    chmod +x "$RUNNER"
    nohup /usr/bin/python3 -c "
import os, sys
os.setsid()
os.execv('/bin/bash', ['/bin/bash', '$RUNNER'])
" > /dev/null 2>&1 &
    RUNNER_PID=$!
    disown "$RUNNER_PID" 2>/dev/null || true
    echo "== soak-stress: 守护启动 pid=$RUNNER_PID log=$LOG =="
    echo "== soak-stress: 状态查询: ls $PLAN_ARTIFACTS/soak-*.status ; tail -f $LOG =="
    exit 0
fi

# ---------- 前台/守护子进程共用主逻辑 ----------
cd "$REPO_DIR/src-tauri"

write_status() { # $1 = 终态（PASS/FAIL/KILLED）；RUNNING 由启动时写入
    [ -n "$STATUS_FILE" ] || return 0
    echo "state=$1 pid=$$ ended=$(date +%Y-%m-%dT%H:%M:%S)" >> "$STATUS_FILE"
}
if [ -n "$STATUS_FILE" ]; then
    echo "state=RUNNING pid=$$ started=$(date +%Y-%m-%dT%H:%M:%S) minutes=$MINUTES audio=$AUDIO_MODE" > "$STATUS_FILE"
    trap 'write_status KILLED' INT TERM HUP
fi
trap 'write_status FAIL' EXIT

echo "== log: ${LOG} =="

# caffeinate 作父进程直接包住 cargo（env 透传；cargo 退出即解除防睡）
# 输出直写日志文件（不走 tee 管道）：杜绝第三方子进程（afplay 等）持有
# 管道写端导致脚本收尾被拖住（2026-09-10 快检实测卡 RUNNING 3min 的根因）
STRESS_SECS="$SECS" STRESS_AUDIO="$AUDIO_MODE" caffeinate -i \
    cargo test --test stress_smoke -- --ignored --nocapture > "$LOG" 2>&1
TEST_RC=$?

echo
echo "== 摘要（${LOG}）=="
grep -E "压测结果|心跳: |音频累计|翻译回填|RSS: |STRESS SLICE|error\[|panicked" "$LOG" || true

# 终态判定以日志断言行为准（"✅ STRESS SLICE PASS" 仅在全部 assert 通过后打印）：
# stress_smoke 末尾 libc::_exit(0) 跳过 libtest harness 报告路径，cargo 退出码不可靠
if grep -q "STRESS SLICE PASS" "$LOG"; then
    write_status PASS
    trap - EXIT
    exit 0
else
    write_status FAIL
    trap - EXIT
    exit "${TEST_RC:-1}"
fi
