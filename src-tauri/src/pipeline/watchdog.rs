//! watchdog 决策（T03.5 D8，Iteration #20 抽取）：
//! 原先判停+预算+恢复动作的决策内联在 commands.rs 的 watchdog_check 里
//! （私有 fn + AppHandle 依赖）——2h soak（stress_smoke）中 supervisor 线程
//! 根本不存在，watchdog 决策循环从未在故障场景下被任何测试执行过
//! （T03.5「故障注入 15s 内自动恢复」验收空洞，人工清单 E-3 一直挂账）。
//!
//! 本模块把决策抽成纯函数：输入（健康快照 / 预算余量 / 阈值参数）→
//! 输出动作（None / Restart / GiveUp），commands 层的 supervisor 只做
//! 动作执行（stop+start / 停管道发 error 事件）。语义与 v0.3.2 架构的
//! D8 判据完全一致（心跳停滞 AND 音频停滞双条件 + 启动宽限 + 重启预算），
//! 行为对齐原 watchdog_check（含宽限 20s / 预算档位语义）。

use std::time::Duration;

use super::{Health, Pipeline};

/// watchdog 动作（supervisor 每轮巡检的执行指令）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogAction {
    /// 无动作（未停摆 / 宽限期内 / 未运行）
    None,
    /// 消耗一档预算并 stop+start 重建管道（含识别器重启）
    Restart,
    /// 预算已耗尽：停管道转 error 态（不再风暴重启）
    GiveUp,
}

/// 巡检判停参数（生产用 WATCHDOG_STALL_AFTER / 宽限 20s；测试可压缩时序）
#[derive(Debug, Clone, Copy)]
pub struct WatchdogParams {
    /// 判停阈值：心跳与音频停滞都超过该时长才判停（双条件，D8）
    pub stall_after: Duration,
    /// 启动宽限：uptime 小于该值不判停（模型冷加载可达 10s+）
    pub grace: Duration,
}

impl WatchdogParams {
    /// 生产参数（与 commands 层原实现一致：15s 判停 / 20s 宽限）
    pub const PROD: Self = Self {
        stall_after: super::WATCHDOG_STALL_AFTER,
        grace: Duration::from_secs(20),
    };

    /// 测试参数（压缩时序：判停 3s / 宽限 1s）
    pub const TEST_FAST: Self = Self {
        stall_after: Duration::from_secs(3),
        grace: Duration::from_secs(1),
    };
}

impl Default for WatchdogParams {
    fn default() -> Self {
        Self::PROD
    }
}

/// 决策输入（从 Pipeline / AppState 读取的快照；纯函数不触达它们本身）
#[derive(Debug, Clone)]
pub struct WatchdogInput {
    /// 会话 Running 态（false = 用户已停止，不动作）
    pub running: bool,
    /// 管道 uptime
    pub uptime: Duration,
    /// 健康快照（last_heartbeat / last_audio）
    pub health: Health,
    /// 重启预算余量（0 = 已耗尽）
    pub restart_budget: u32,
}

/// watchdog 决策（纯函数）：supervisor 每轮巡检调用。
///
/// 判停口径（D8，v0.3.2）：心跳停滞 >stall_after **且** 音频帧停滞 >stall_after
/// ——双条件防静音场景误伤（静音时 tap 仍持续供帧，音频谓词恒 false）；
/// `last_audio=None`（从未收帧）同样不判停（交给启动宽限兜底）。
/// 判停后：预算>0 → Restart；预算=0 → GiveUp。
pub fn decide(input: &WatchdogInput, params: &WatchdogParams) -> WatchdogAction {
    if !input.running {
        return WatchdogAction::None;
    }
    if input.uptime < params.grace {
        return WatchdogAction::None;
    }
    let stalled = input.health.heartbeat_stalled(params.stall_after)
        && input.health.audio_stalled(params.stall_after);
    if !stalled {
        return WatchdogAction::None;
    }
    if input.restart_budget == 0 {
        WatchdogAction::GiveUp
    } else {
        WatchdogAction::Restart
    }
}

/// supervisor 一轮巡检（判停 → 执行动作）的高层封装：
/// Restart 走 `rebuild` 闭包返回新管道（commands 层传 stop+start_pipeline_locked
/// 组装；测试传测试源重建）。**预算跨重建继承**（Iteration #20 根因修复）：
/// 旧管道消费后的余量传给新管道——否则每次重建预算重置，GiveUp 分支成死码、
/// 持续故障下 watchdog 无限重启（重启风暴防护失效，违背 v0.3.2 D8 意图）。
///
/// 返回执行到的动作（None = 本轮无动作），供 supervisor 侧记录/断言。
pub fn patrol<F>(pipeline: &mut Pipeline, running: bool, params: &WatchdogParams, rebuild: F) -> WatchdogAction
where
    F: FnOnce(u32) -> Result<Pipeline, String>,
{
    let input = WatchdogInput {
        running,
        uptime: pipeline.uptime(),
        health: pipeline.health(),
        restart_budget: pipeline.restart_budget(),
    };
    let action = decide(&input, params);
    match action {
        WatchdogAction::None => {}
        WatchdogAction::Restart => {
            if !pipeline.consume_restart_budget() {
                // decide 判 Restart 但预算并发耗尽（decide 后被别处消费）——
                // 理论不可达，防御口径与 GiveUp 一致
                pipeline.stop();
                return WatchdogAction::GiveUp;
            }
            let inherited = pipeline.restart_budget();
            pipeline.stop();
            match rebuild(inherited) {
                Ok(new_p) => *pipeline = new_p,
                // 重建失败：与原 watchdog_check 同口径——上报后本巡检轮结束
                //（调用方以 error 事件告知用户；下一轮巡检健康恢复则 None）
                Err(_e) => {}
            }
        }
        WatchdogAction::GiveUp => {
            pipeline.stop();
        }
    }
    action
}

impl Pipeline {
    /// 重启预算余量（watchdog 决策输入；patrol 内部经 consume_restart_budget 消费）
    pub fn restart_budget(&self) -> u32 {
        self.restart_budget
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 决策矩阵：running/宽限/双停滞/预算 四维全枚举
    #[test]
    fn decision_matrix() {
        let p = WatchdogParams::TEST_FAST;
        let stalled_ago = Instant64Ago::new(4.0); // > stall_after 3s

        // 未运行 → None
        assert_eq!(
            decide(
                &WatchdogInput {
                    running: false,
                    uptime: Duration::from_secs(60),
                    health: Health {
                        last_heartbeat: Some(*stalled_ago.get()),
                        last_audio: Some(*stalled_ago.get()),
                        ..Default::default()
                    },
                    restart_budget: 3,
                },
                &p
            ),
            WatchdogAction::None
        );

        // 宽限期内（uptime < grace 1s）→ None
        assert_eq!(
            decide(
                &WatchdogInput {
                    running: true,
                    uptime: Duration::from_millis(500),
                    health: Health {
                        last_heartbeat: Some(*stalled_ago.get()),
                        last_audio: Some(*stalled_ago.get()),
                        ..Default::default()
                    },
                    restart_budget: 3,
                },
                &p
            ),
            WatchdogAction::None
        );

        // 心跳停但音频在 → 不判停（静音场景 tap 供帧，双条件之一不满足）
        assert_eq!(
            decide(
                &WatchdogInput {
                    running: true,
                    uptime: Duration::from_secs(60),
                    health: Health {
                        last_heartbeat: Some(*stalled_ago.get()),
                        last_audio: Some(std::time::Instant::now()),
                        ..Default::default()
                    },
                    restart_budget: 3,
                },
                &p
            ),
            WatchdogAction::None
        );

        // 音频停但心跳在 → 不判停
        assert_eq!(
            decide(
                &WatchdogInput {
                    running: true,
                    uptime: Duration::from_secs(60),
                    health: Health {
                        last_heartbeat: Some(std::time::Instant::now()),
                        last_audio: Some(*stalled_ago.get()),
                        ..Default::default()
                    },
                    restart_budget: 3,
                },
                &p
            ),
            WatchdogAction::None
        );

        // 双停滞 + 预算>0 → Restart
        assert_eq!(
            decide(
                &WatchdogInput {
                    running: true,
                    uptime: Duration::from_secs(60),
                    health: Health {
                        last_heartbeat: Some(*stalled_ago.get()),
                        last_audio: Some(*stalled_ago.get()),
                        ..Default::default()
                    },
                    restart_budget: 1,
                },
                &p
            ),
            WatchdogAction::Restart
        );

        // 双停滞 + 预算=0 → GiveUp
        assert_eq!(
            decide(
                &WatchdogInput {
                    running: true,
                    uptime: Duration::from_secs(60),
                    health: Health {
                        last_heartbeat: Some(*stalled_ago.get()),
                        last_audio: Some(*stalled_ago.get()),
                        ..Default::default()
                    },
                    restart_budget: 0,
                },
                &p
            ),
            WatchdogAction::GiveUp
        );

        // 从未收帧（None）→ 不判停（宽限兜底；与 Health 谓词语义一致）
        assert_eq!(
            decide(
                &WatchdogInput {
                    running: true,
                    uptime: Duration::from_secs(60),
                    health: Health::default(),
                    restart_budget: 3,
                },
                &p
            ),
            WatchdogAction::None
        );
    }

    /// PROD 参数语义锁：15s 判停 / 20s 宽限（防止参数被无意改动）
    #[test]
    fn prod_params_lock() {
        assert_eq!(WatchdogParams::PROD.stall_after, Duration::from_secs(15));
        assert_eq!(WatchdogParams::PROD.grace, Duration::from_secs(20));
    }

    /// 固定"过去时刻"持有（测试构造用，避免每行重复 now()-）
    struct Instant64Ago(std::time::Instant);
    impl Instant64Ago {
        fn new(secs: f64) -> Self {
            Self(std::time::Instant::now() - Duration::from_secs_f64(secs))
        }
        fn get(&self) -> &std::time::Instant {
            &self.0
        }
    }
}
