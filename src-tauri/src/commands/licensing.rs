/// 授权命令层（薄，只做转发与平台分支）。
///
/// 对应应用服务 `application::licensing`。前端经这 6 个命令读状态、购买、恢复购买，
/// 以及调试用的重置/延长试用（仅 debug 构建暴露）。
use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::application::licensing::{LicenseStatus, LicensingService, ADVANCE_PRODUCT_ID};

/// 当前授权状态（trial / free / pro）。
#[tauri::command]
pub async fn check_license_status(
    service: State<'_, Arc<LicensingService>>,
) -> Result<LicenseStatus, String> {
    Ok(service.status().await)
}

/// 触发真实微软商店购买流程。
///
/// 购买成功后 `RequestPurchaseAsync` 已原子确认 entitlement，直接写本地缓存；
/// 不立即 verify —— Store 后台同步有 5~30 秒延迟，立即查必然 false 会误报失败。
/// 复核交给启动时的 `sync_with_store`。
#[tauri::command]
pub async fn purchase_advance(
    service: State<'_, Arc<LicensingService>>,
    app_handle: AppHandle,
) -> Result<LicenseStatus, String> {
    #[cfg(target_os = "windows")]
    {
        use crate::application::licensing::windows_store;
        let order_id = windows_store::request_purchase_advance(&app_handle)
            .await
            .map_err(String::from)?;
        service.unlock_advance(Some(order_id), None).await
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (service, app_handle);
        Err("sflic:not_windows_store_build|应用内购买仅在 Windows 微软商店版本可用。".to_string())
    }
}

/// 从微软商店恢复购买：查询当前账号 entitlement，拥有则解锁本地状态。
/// 未找到购买记录时返回错误，不清空本地已有的解锁缓存。
#[tauri::command]
pub async fn restore_license(
    service: State<'_, Arc<LicensingService>>,
    app_handle: AppHandle,
) -> Result<LicenseStatus, String> {
    #[cfg(target_os = "windows")]
    {
        use crate::application::licensing::windows_store;
        let owned = windows_store::verify_advance_entitlement(&app_handle)
            .await
            .map_err(String::from)?;
        if owned {
            let order_id = format!(
                "store-restore:{}:{}",
                ADVANCE_PRODUCT_ID,
                chrono::Utc::now().to_rfc3339()
            );
            service.unlock_advance(Some(order_id), None).await
        } else {
            Err(
                "sflic:no_purchase_record|当前 Microsoft 账号未找到有效的 Advance 购买记录。"
                    .to_string(),
            )
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (service, app_handle);
        Err("sflic:not_windows_store_build|恢复购买仅在 Windows 微软商店版本可用。".to_string())
    }
}

/// 重置授权状态 —— 仅 debug 构建暴露，生产直接返回错误。
#[tauri::command]
pub async fn reset_license(
    service: State<'_, Arc<LicensingService>>,
) -> Result<LicenseStatus, String> {
    #[cfg(debug_assertions)]
    {
        service.reset().await
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = service;
        Err("reset_license 在生产构建中不可用。".to_string())
    }
}

/// 延长试用天数 —— 仅 debug 构建暴露。
#[tauri::command]
pub async fn extend_trial(
    days: i64,
    service: State<'_, Arc<LicensingService>>,
) -> Result<LicenseStatus, String> {
    #[cfg(debug_assertions)]
    {
        service.extend_trial(days).await
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (days, service);
        Err("extend_trial 在生产构建中不可用。".to_string())
    }
}

/// Advance 加载项 Product ID —— 前端用于商店深链跳转。
#[tauri::command]
pub fn get_advance_product_id() -> String {
    ADVANCE_PRODUCT_ID.to_string()
}
