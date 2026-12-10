//! 授权状态服务（Sight Folio 商业化基础设施）。
//!
//! 商业模式：微软商店免费下载 → 14 天试用全功能 → 过期锁高级功能 → 一次性买断解锁。
//! 试用起点与解锁状态持久化到数据目录的 `license.json`，跨重启保留。
//!
//! 分层位置：属 `application/`（应用服务），与 auth / work_version 同级。
//! MSIX 商店环境的真实购买/授权校验委托给 `windows_store`（仅 Windows 编译）；
//! 非 Windows 或侧载环境保留本地状态，便于开发与测试。
//!
//! 设计原则（沿用参考产品生产验证过的策略）：
//! - 启动同步「只加不减」：Store 说已购买 → 自动解锁；Store 说未购买 → 不撤销本地。
//!   Store 服务端 entitlement 同步偶发跨天且无 SLA，错杀真实付费用户的代价远大于
//!   本地状态被手工编辑的风险。
//! - 「先写盘成功再改内存」：避免磁盘满/权限不足时状态漂移；写入用 tmp + rename 原子替换。

use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tokio::sync::RwLock;

#[cfg(target_os = "windows")]
pub mod windows_store;

/// 试用期天数（仅 Windows 商店版；非 Windows 平台策略见 `compute_status`）。
#[cfg(target_os = "windows")]
pub const TRIAL_DAYS: i64 = 14;

/// Partner Center 注册的 Sight Folio Pro 一次性买断加载项 Store ID。
/// 已在 Partner Center 创建 Durable 类型加载项（内部 Product ID: SightFolioPro）。
pub const ADVANCE_PRODUCT_ID: &str = "9N2GDR12TR6Z";

/// 持久化到 `license.json` 的授权状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseState {
    /// 试用起点（ISO-8601）。None = 尚未初始化（首次启动）。
    pub trial_started_at: Option<String>,
    /// Pro 解锁时间（ISO-8601）。None = 仍在免费/试用期。
    pub pro_unlocked_at: Option<String>,
    /// Store 购买流程返回的订单标识，用于调试与恢复购买。
    pub store_order_id: Option<String>,
    /// 非商店分发渠道的许可证密钥（预留）。
    pub license_key: Option<String>,
}

impl Default for LicenseState {
    fn default() -> Self {
        LicenseState {
            trial_started_at: None,
            pro_unlocked_at: None,
            store_order_id: None,
            license_key: None,
        }
    }
}

/// 前端消费的授权状态快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseStatus {
    /// 当前档位：`trial` / `free` / `pro`。
    pub tier: String,
    pub is_pro: bool,
    pub is_trial: bool,
    pub is_expired: bool,
    pub trial_days_remaining: i64,
    pub trial_started_at: Option<String>,
    pub trial_expires_at: Option<String>,
    pub pro_unlocked_at: Option<String>,
    /// 当前档位成因，便于调试。
    pub reason: String,
}

pub struct LicensingService {
    state: Arc<RwLock<LicenseState>>,
    state_path: PathBuf,
}

/// 试用起点锚点（仅 Windows）：防「卸载重装 → 试用重置」。
#[cfg(target_os = "windows")]
mod trial_anchor;

impl LicensingService {
    /// 用数据目录创建服务，状态落在 `data_dir/license.json`。
    pub fn new(data_dir: PathBuf) -> Self {
        let state_path = data_dir.join("license.json");
        let state = Self::load_state(&state_path).unwrap_or_else(|err| {
            eprintln!("[licensing] 读取授权状态失败 {:?}: {}", state_path, err);
            LicenseState::default()
        });

        // 首次启动初始化试用起点：必须先写盘成功再改内存，
        // 否则磁盘满时每次启动都重置起点 = 无限试用。
        #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
        let mut state = state;
        #[cfg(target_os = "windows")]
        {
            // 锚点恢复优先：license.json 丢了起点（典型 = MSIX 卸载重装，
            // LocalState 整目录被清）而 %PUBLIC% 锚点还在 → 按原起点继续计时。
            if state.trial_started_at.is_none() {
                match trial_anchor::read_started_at() {
                    Ok(Some(anchor_ts)) => {
                        let mut candidate = state.clone();
                        candidate.trial_started_at = Some(anchor_ts);
                        match Self::save_state(&state_path, &candidate) {
                            Ok(()) => {
                                state = candidate;
                                println!("[licensing] 从试用锚点恢复计时（卸载重装不重置）");
                            }
                            Err(err) => {
                                eprintln!(
                                    "[licensing] 锚点恢复写盘失败：{} — 本轮按免费档处理",
                                    err
                                );
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(err) => eprintln!("[licensing] 读取试用锚点失败：{}", err),
                }
            }

            // 首次启动初始化试用起点（原有口径不变）：先写盘成功再改内存。
            if state.trial_started_at.is_none() {
                let mut candidate = state.clone();
                candidate.trial_started_at = Some(Utc::now().to_rfc3339());
                match Self::save_state(&state_path, &candidate) {
                    Ok(()) => {
                        state = candidate;
                        println!("[licensing] 首次启动，试用计时开始");
                    }
                    Err(err) => {
                        // 写盘失败：保持 None，compute_status 会当作 free tier，
                        // 比错误地授予无限试用更安全。
                        eprintln!(
                            "[licensing] 初始化试用起点写盘失败：{} — 保持未初始化，按免费档处理",
                            err
                        );
                    }
                }
            }

            // 锚点同步：起点存在而锚点缺失（首次启动写完 / 锚点被清）→ 补写；
            // 已存在则不动（锚点只在 license.json 丢起点时作为恢复源）。
            if let Some(ts) = state.trial_started_at.clone() {
                trial_anchor::ensure_anchor(&ts);
            }
        }

        LicensingService {
            state: Arc::new(RwLock::new(state)),
            state_path,
        }
    }

    /// 启动后异步与微软商店同步 entitlement（仅 Windows 有意义，其他平台 no-op）。
    ///
    /// 策略「只加不减」：
    /// - Store 报告已购买但本地未解锁 → 自动解锁并 emit `license-changed` 事件；
    /// - Store 报告未购买但本地已解锁 → 不做任何撤销；
    /// - Store API 不可用（侧载 / 网络异常）→ 保留本地状态。
    pub async fn sync_with_store(&self, app_handle: &AppHandle) {
        #[cfg(not(target_os = "windows"))]
        {
            let _ = app_handle;
            return;
        }
        #[cfg(target_os = "windows")]
        {
            let owned = match windows_store::verify_advance_entitlement(app_handle).await {
                Ok(v) => v,
                Err(err) => {
                    println!("[licensing] 跳过商店同步（侧载或离线）：{}", err);
                    return;
                }
            };

            let mut state = self.state.write().await;
            let local_pro = state.pro_unlocked_at.is_some();
            if owned && !local_pro {
                let mut new_state = state.clone();
                new_state.pro_unlocked_at = Some(Utc::now().to_rfc3339());
                new_state.store_order_id = Some(format!(
                    "store-sync:{}:{}",
                    ADVANCE_PRODUCT_ID,
                    Utc::now().to_rfc3339()
                ));
                if let Err(e) = Self::save_state(&self.state_path, &new_state) {
                    // 红线：Store entitlement 已确认拥有 → 已购用户绝不能被锁死。
                    // 写盘失败只损失持久化，本轮会话仍解锁；下次启动重试写盘。
                    eprintln!("[licensing] 商店同步写盘失败（仍解锁本轮会话）：{}", e);
                }
                let new_status = Self::compute_status(&new_state);
                *state = new_state;
                drop(state);
                println!("[licensing] 商店同步：已从 Store entitlement 自动解锁 Advance");
                // 通知前端：网页买完 → 启动 MSIX 版时 UI 不能停留在试用期。
                use tauri::Emitter;
                if let Err(e) = app_handle.emit("license-changed", &new_status) {
                    eprintln!("[licensing] emit license-changed 失败：{}", e);
                }
            } else {
                eprintln!(
                    "[licensing] 商店同步无需自动解锁（owned={}, local_pro={}）",
                    owned, local_pro
                );
            }
        }
    }

    fn load_state(path: &PathBuf) -> Result<LicenseState, String> {
        let content = std::fs::read_to_string(path).map_err(|e| format!("读取授权状态: {}", e))?;
        serde_json::from_str(&content).map_err(|e| format!("解析授权状态: {}", e))
    }

    fn save_state(path: &PathBuf, state: &LicenseState) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建授权目录: {}", e))?;
        }
        let json =
            serde_json::to_string_pretty(state).map_err(|e| format!("序列化授权状态: {}", e))?;
        // tmp + rename 原子替换：写入中崩溃时目标文件保持完整。
        let tmp_path = path.with_extension("json.tmp");
        std::fs::write(&tmp_path, &json).map_err(|e| format!("写授权状态(tmp): {}", e))?;
        std::fs::rename(&tmp_path, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("重命名授权状态: {}", e)
        })?;
        Ok(())
    }

    pub async fn status(&self) -> LicenseStatus {
        let state = self.state.read().await.clone();
        Self::compute_status(&state)
    }

    fn compute_status(state: &LicenseState) -> LicenseStatus {
        #[cfg(not(target_os = "windows"))]
        {
            // 非 Windows 无商店付费渠道：默认全功能开放，与参考产品口径一致。
            let _ = state;
            return LicenseStatus {
                tier: "pro".to_string(),
                is_pro: true,
                is_trial: false,
                is_expired: false,
                trial_days_remaining: 0,
                trial_started_at: None,
                trial_expires_at: None,
                pro_unlocked_at: None,
                reason: "非 Windows 平台默认开放高级功能".to_string(),
            };
        }
        #[cfg(target_os = "windows")]
        {
            Self::compute_status_windows(state)
        }
    }

    #[cfg(target_os = "windows")]
    fn compute_status_windows(state: &LicenseState) -> LicenseStatus {
        // 已解锁优先于试用期状态。
        if let Some(unlocked_at) = &state.pro_unlocked_at {
            return LicenseStatus {
                tier: "pro".to_string(),
                is_pro: true,
                is_trial: false,
                is_expired: false,
                trial_days_remaining: 0,
                trial_started_at: state.trial_started_at.clone(),
                trial_expires_at: Self::trial_expires_at(state),
                pro_unlocked_at: Some(unlocked_at.clone()),
                reason: "Advance 已解锁".to_string(),
            };
        }

        let Some(started_at_str) = &state.trial_started_at else {
            return LicenseStatus {
                tier: "free".to_string(),
                is_pro: false,
                is_trial: false,
                is_expired: false,
                trial_days_remaining: 0,
                trial_started_at: None,
                trial_expires_at: None,
                pro_unlocked_at: None,
                reason: "试用尚未开始".to_string(),
            };
        };

        let started_at = match DateTime::parse_from_rfc3339(started_at_str) {
            Ok(dt) => dt.with_timezone(&Utc),
            Err(_) => {
                return LicenseStatus {
                    tier: "free".to_string(),
                    is_pro: false,
                    is_trial: false,
                    is_expired: true,
                    trial_days_remaining: 0,
                    trial_started_at: state.trial_started_at.clone(),
                    trial_expires_at: None,
                    pro_unlocked_at: None,
                    reason: "试用起点时间戳无效".to_string(),
                };
            }
        };

        let now = Utc::now();
        let expires_at = started_at + chrono::Duration::days(TRIAL_DAYS);
        // ceil：剩 8 小时也显示 1 天，避免最后一天出现 "0d" 的诡异 UI。
        let remaining_secs = (expires_at - now).num_seconds();
        let remaining = if remaining_secs <= 0 {
            0
        } else {
            ((remaining_secs as f64) / 86400.0).ceil() as i64
        };

        if now < expires_at {
            LicenseStatus {
                tier: "trial".to_string(),
                is_pro: false,
                is_trial: true,
                is_expired: false,
                trial_days_remaining: remaining.max(0),
                trial_started_at: Some(started_at.to_rfc3339()),
                trial_expires_at: Some(expires_at.to_rfc3339()),
                pro_unlocked_at: None,
                reason: format!("试用中，剩余 {} 天", remaining.max(0)),
            }
        } else {
            LicenseStatus {
                tier: "free".to_string(),
                is_pro: false,
                is_trial: false,
                is_expired: true,
                trial_days_remaining: 0,
                trial_started_at: Some(started_at.to_rfc3339()),
                trial_expires_at: Some(expires_at.to_rfc3339()),
                pro_unlocked_at: None,
                reason: "试用已结束".to_string(),
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn trial_expires_at(state: &LicenseState) -> Option<String> {
        let started = state.trial_started_at.as_ref()?;
        let started_at = DateTime::parse_from_rfc3339(started).ok()?;
        Some((started_at.with_timezone(&Utc) + chrono::Duration::days(TRIAL_DAYS)).to_rfc3339())
    }

    /// 解锁 Advance。购买成功或手动激活时调用。
    ///
    /// 红线语义：调用前提是 Store 已确认扣款（Succeeded / AlreadyPurchased / entitlement 拥有），
    /// 因此**解锁必须必达**——写盘失败只损失持久化，本轮会话照样解锁；
    /// 下次启动 `sync_with_store` 会用 Store entitlement 再补盘。
    /// 不允许因本地磁盘问题把已付费用户挡在功能之外。
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub async fn unlock_advance(
        &self,
        store_order_id: Option<String>,
        license_key: Option<String>,
    ) -> Result<LicenseStatus, String> {
        let mut state = self.state.write().await;
        let mut new_state = state.clone();
        new_state.pro_unlocked_at = Some(Utc::now().to_rfc3339());
        new_state.store_order_id = store_order_id;
        new_state.license_key = license_key;
        if Self::save_state(&self.state_path, &new_state).is_err() {
            // 瞬时失败重试一次（杀软 / 文件锁常见）。
            if let Err(e) = Self::save_state(&self.state_path, &new_state) {
                eprintln!(
                    "[licensing] 解锁写盘失败（仍解锁本轮会话，重启后由商店同步补盘）：{}",
                    e
                );
            }
        }
        let status = Self::compute_status(&new_state);
        *state = new_state;
        drop(state);
        println!("[licensing] Advance 已解锁");
        Ok(status)
    }

    /// 重置授权状态（开发/测试用）。
    pub async fn reset(&self) -> Result<LicenseStatus, String> {
        let mut state = self.state.write().await;
        let new_state = LicenseState {
            trial_started_at: Some(Utc::now().to_rfc3339()),
            pro_unlocked_at: None,
            store_order_id: None,
            license_key: None,
        };
        Self::save_state(&self.state_path, &new_state)?;
        let status = Self::compute_status(&new_state);
        *state = new_state;
        drop(state);
        println!("[licensing] 授权状态已重置");
        Ok(status)
    }

    /// 延长试用天数（促销 / 客服补偿，仅 debug 暴露）。
    pub async fn extend_trial(&self, days: i64) -> Result<LicenseStatus, String> {
        if days <= 0 {
            return Err("延长天数必须为正数".to_string());
        }
        let mut state = self.state.write().await;
        let now = Utc::now();
        let base = state
            .trial_started_at
            .as_ref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or(now);
        let mut new_state = state.clone();
        new_state.trial_started_at = Some((base + chrono::Duration::days(days)).to_rfc3339());
        Self::save_state(&self.state_path, &new_state)?;
        let status = Self::compute_status(&new_state);
        *state = new_state;
        drop(state);
        println!("[licensing] 试用延长 {} 天", days);
        Ok(status)
    }
}
