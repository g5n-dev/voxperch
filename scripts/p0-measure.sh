#!/usr/bin/env bash
# P0 验收自测量一键封装（Run #15）：M1 核心指标首次 .app 内自动化测量。
#   ./scripts/p0-measure.sh
#
# 做的事：
#   1. 校验 .app 产物存在且不落后 HEAD（.app 滞后是复发性风险，Run #11/#14）
#   2. open --env LS_SMOKE_MEASURE=1 启动 .app（LaunchServices 路径 = 真实 TCC 上下文）
#      --stdout/--stderr 捕获 harness 日志（tap/ASR/翻译事件直读）
#   3. 轮询等 p0-measure-*.json 报告落盘（harness 完成后 _exit(0) 自退）
#   4. 提取关键指标摘要（partial 首字/final 定稿/译文回填/方向校验/判定）
#
# 覆盖人工清单 P0 路径：C-1 授权检查 + C-2 <1s partial + D-1 译文回填。
# 结果语义：PASS = 全指标达标；WAIT_USER = TCC 未授权（需人工点一次授权弹窗）；
#           FAIL = 指标未达标或链路错误（failReason 有详情）。
#
# 注意：测量期间会外放 ~4s 中文语音（say Tingting 合成），请勿静音模式运行。
# Run #16 起：若未授权，运行中会自动弹系统授权窗口——请点击「允许」，
# 之后脚本自动继续完成全部测量，无需其他操作。
#
# 退出码：0 = PASS 或 WAIT_USER（均属正常语义）；1 = FAIL/产物问题/超时

set -euo pipefail

REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP="${REPO_DIR}/src-tauri/target/release/bundle/macos/Live Subtitles.app"
PLAN_ARTIFACTS="${REPO_DIR}/../live-subtitles-plan/artifacts"
BIN_IN_APP="Contents/MacOS/live-subtitles"

# ---------- 前置校验 ----------
if [ ! -d "$APP" ]; then
    echo "ERROR: .app 产物不存在，先跑 pnpm tauri build" >&2
    exit 1
fi

# .app 新鲜度：bundle 二进制 mtime 不得早于最近一次 git commit（容差 5min）
BIN_PATH="${APP}/${BIN_IN_APP}"
if [ -f "$BIN_PATH" ]; then
    BIN_TS="$(stat -f %m "$BIN_PATH")"
    HEAD_TS="$(cd "$REPO_DIR" && git log -1 --format=%ct)"
    if [ "$BIN_TS" -lt $((HEAD_TS - 300)) ]; then
        echo "WARN: .app 二进制（$(date -r "$BIN_TS" '+%m-%d %H:%M')）落后 HEAD commit" \
             "（$(date -r "$HEAD_TS" '+%m-%d %H:%M')）—— 建议先 pnpm tauri build 重建" >&2
        echo "      （本次继续执行；若指标异常优先怀疑产物滞后）" >&2
    fi
else
    echo "ERROR: bundle 二进制缺失：$BIN_PATH" >&2
    exit 1
fi

mkdir -p "$PLAN_ARTIFACTS"
TS="$(date +%Y%m%d-%H%M%S)"
RUN_LOG="$PLAN_ARTIFACTS/p0-measure-${TS}.log"

# 已有报告在同秒落盘的极端情况：清理本轮起始前的旧报告引用（不删文件）
REPORT_JSON=""

# 杀掉已有同模式进程（幂等：上次 WAIT_USER 后 .app 常驻托盘是正常行为——
# harness 路径 _exit(0) 已退出，此处只防僵尸）
if pgrep -f "LS_SMOKE_MEASURE" >/dev/null 2>&1; then
    echo "WARN: 检测到残留测量进程，先清理" >&2
    pkill -f "LS_SMOKE_MEASURE" 2>/dev/null || true
    sleep 1
fi

echo "== P0 自测量（${TS}）=="
echo "app: ${APP}"
echo "log: ${RUN_LOG}"

# ---------- 启动 .app 进 harness（stdout/stderr 直写日志文件）----------
/usr/bin/open -n \
    --env LS_SMOKE_MEASURE=1 \
    --env LS_SMOKE_REPORT_DIR="$PLAN_ARTIFACTS" \
    --stdout "$RUN_LOG" \
    --stderr "$RUN_LOG" \
    "$APP"

# ---------- 等报告（Run #16 起授权弹窗自动触发：NotDetermined 时 harness 最多等
# 180s 用户点击 + 预热 45s + 测量 30s + 余量 → deadline 300s）----------
# 报告发现机制：启动前快照既有报告集合，轮询 diff 出新增文件。
# （-newer mtime 方案废弃：同秒落盘 + stat 粒度不足会漏检，Run #15 实测）
BEFORE="$(ls "$PLAN_ARTIFACTS" 2>/dev/null | grep -E '^p0-measure-.*\.json$' | sort || true)"
REPORT_JSON=""
DEADLINE=$((SECONDS + 300))
while [ $SECONDS -lt $DEADLINE ]; do
    NOW="$(ls "$PLAN_ARTIFACTS" 2>/dev/null | grep -E '^p0-measure-.*\.json$' | sort || true)"
    NEW="$(comm -13 <(printf '%s\n' "$BEFORE") <(printf '%s\n' "$NOW") | head -1)"
    if [ -n "$NEW" ] && [ -s "$PLAN_ARTIFACTS/$NEW" ]; then
        REPORT_JSON="$PLAN_ARTIFACTS/$NEW"
        break
    fi
    sleep 2
done

if [ -z "$REPORT_JSON" ] || [ ! -s "$REPORT_JSON" ]; then
    echo "FAIL: ${TS} 窗口内未产出报告（harness 超时）；日志尾部：" >&2
    tail -20 "$RUN_LOG" >&2 || true
    exit 1
fi

# ---------- 摘要提取 ----------
RESULT="$(/usr/bin/python3 -c "import json,sys; print(json.load(open('$REPORT_JSON'))['result'])")"
echo ""
echo "== P0 测量结果：${RESULT} =="
/usr/bin/python3 - "$REPORT_JSON" <<'PYEOF'
import json, sys
r = json.load(open(sys.argv[1]))
m = r.get("metrics", {})
print(f"  auth: {r.get('authStatus')}  zh-CN on-device: {r.get('zhOnDevice')}")
print(f"  speech onset seen: {m.get('speech_onset_seen')}")
print(f"  partial 首字:   {m.get('partial_first_ms')} ms   (P0 ≤1000)")
print(f"  final 定稿:     {m.get('final_first_ms')} ms   (P0 ≤3000)")
print(f"  译文回填:       {m.get('translation_backfill_ms')} ms   (P0 ≤1000)")
print(f"  方向校验(en):   {m.get('translation_direction_ok')}")
print(f"  预热: {r.get('warmupTranslated')}/2 in {r.get('warmupSecs', 0):.1f}s")
ev = r.get("events", {})
print(f"  events: levels={ev.get('levels')} partials={ev.get('partials')} finals={ev.get('finals')} errors={ev.get('errors')}")
if r.get("finalTexts"):
    print(f"  final 文本: {r['finalTexts']}")
if r.get("translations"):
    print(f"  译文样本: {r['translations'][:3]}")
if r.get("result") != "PASS":
    print(f"  原因: {r.get('failReason') or r.get('waitReason')}")
print(f"\n报告: {sys.argv[1]}")
PYEOF

if [ "$RESULT" = "PASS" ]; then
    exit 0
elif [ "$RESULT" = "WAIT_USER" ]; then
    echo ""
    echo "等待人工：请在弹出的系统授权窗口点击「允许」后重跑本脚本"
    echo "（若无弹窗：系统设置 → 隐私与安全性 → 语音识别 检查 Live Subtitles 状态）"
    exit 0  # WAIT_USER 属正常语义不算失败
else
    exit 1
fi
