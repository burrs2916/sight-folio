//! 微软商店应用内购买（IAP）集成。
//!
//! 仅 Windows 平台编译，通过 `windows` crate (0.61) 的 `Windows.Services.Store` 绑定实现。
//!
//! 关键 API：
//! - `StoreContext::GetDefault` —— 当前用户/应用上下文。
//! - `StoreContext::GetStoreProductsAsync(kinds, ids)` —— 拉取加载项元数据（购买弹窗前提）。
//! - `StoreProduct::RequestPurchaseAsync` —— 触发 Store 购买弹窗。
//! - `StoreContext::GetAppLicenseAsync` —— 查询加载项 entitlement。
//!
//! 必要条件：
//! 1. 应用必须以 MSIX 包从微软商店安装运行；侧载/开发模式会得到
//!    `ERROR_NO_PACKAGE_IDENTITY (0x80073D54)`。
//! 2. AppxManifest 声明 `internetClient` capability（本项目已声明）。
//! 3. Advance 加载项已在 Partner Center 提交并通过认证。
//!
//! ## 为什么需要专用 UI 线程
//! `StoreContext::GetDefault()` 返回的 `IStoreContext` 在 WinRT 里是 UI-thread-bound：
//! 必须在 `RoInitialize(RO_INIT_SINGLETHREADED)` 初始化过的线程上调用，否则 `0x80070578`。
//! 生产验证过两条路都不通：`spawn_blocking` 里 `CoInitializeEx(STA)` ≠ UI thread；
//! 投递到 tao 主线程也没做 `RoInitialize`，仍报 `0x80070578`。
//! 当前方案：自建常驻 UI 线程，先 `CoInitializeEx(STA)` 再 `RoInitialize(单线程)`，
//! 跑 Win32 消息泵，所有 Store 调用经 mpsc 投递过去串行执行。
//!
//! ## 版本注意
//! 锁定 `windows = "0.61"` + `windows-collections = "0.2"`：
//! 0.62 会与 tauri 传递依赖的 0.61 形成 trait 冲突（`HSTRING: RuntimeType` not satisfied）。
//! IIterable 在 0.61 未 re-export 到 `Foundation::Collections`，须从独立 crate 导入。

use std::collections::HashSet;
use std::sync::{mpsc, OnceLock};
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Manager};

use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED};
use windows::Win32::UI::Shell::IInitializeWithWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
};
use windows_collections::IIterable;

use super::ADVANCE_PRODUCT_ID;

/// IAP 操作错误（前端以字符串收到）。
#[derive(Debug)]
pub enum StoreIapError {
    /// 进程无 Package Identity（侧载 / 开发模式）。
    NoPackageIdentity,
    /// 找不到指定 Store 产品（ID 错误或加载项未通过认证）。
    ProductNotFound,
    /// Store API 调用失败（未登录、配置异常等）。
    Api(String),
    /// 用户取消购买。
    UserCancelled,
    /// 网络错误。
    NetworkError(String),
    /// 购买流程返回异常状态。
    UnexpectedStatus(String),
    /// 任务投递到 UI 线程失败。
    UiThreadDispatch(String),
}

impl std::fmt::Display for StoreIapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreIapError::NoPackageIdentity => write!(
                f,
                "当前应用不是从微软商店安装的包，请从 Microsoft Store 安装后再购买。"
            ),
            StoreIapError::ProductNotFound => {
                write!(f, "未在微软商店找到 Advance 加载项，可能仍在认证中。")
            }
            StoreIapError::Api(msg) => write!(f, "商店接口错误：{}", msg),
            StoreIapError::UserCancelled => write!(f, "用户取消购买"),
            StoreIapError::NetworkError(msg) => write!(f, "网络错误：{}", msg),
            StoreIapError::UnexpectedStatus(s) => write!(f, "未知的购买状态：{}", s),
            StoreIapError::UiThreadDispatch(msg) => {
                write!(f, "商店调用投递到 UI 线程失败：{}", msg)
            }
        }
    }
}

impl std::error::Error for StoreIapError {}

impl StoreIapError {
    /// 面向前端的稳定错误码（不含语言）。前端按 code 走 i18n，
    /// `Display` 的中文文本只作为 detail / 后端日志，不再直接进 UI。
    pub fn code(&self) -> &'static str {
        match self {
            StoreIapError::NoPackageIdentity => "no_package_identity",
            StoreIapError::ProductNotFound => "product_not_found",
            StoreIapError::Api(_) => "api",
            StoreIapError::UserCancelled => "user_cancelled",
            StoreIapError::NetworkError(_) => "network",
            StoreIapError::UnexpectedStatus(_) => "unexpected_status",
            StoreIapError::UiThreadDispatch(_) => "ui_thread",
        }
    }
}

impl From<StoreIapError> for String {
    fn from(e: StoreIapError) -> Self {
        // 结构化错误协议：`sflic:<CODE>|<detail>`。
        // 前端只消费 CODE；detail 留给日志与未知错误的兜底。
        format!("sflic:{}|{}", e.code(), e)
    }
}

// ─── 专用 UI 线程基础设施 ───────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
enum UiThreadInit {
    Ok,
    CoInitFailed(u32),
    RoInitFailed(u32),
}

type UiTask = Box<dyn FnOnce() + Send + 'static>;

/// 持有 UI 线程 channel sender，首次访问时按需 spawn。
fn ui_thread_tx() -> &'static mpsc::SyncSender<UiTask> {
    static TX: OnceLock<mpsc::SyncSender<UiTask>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<UiTask>(32);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(0);
        thread::Builder::new()
            .name("store-ui-thread".to_string())
            .spawn(move || ui_thread_main(rx, ready_tx))
            .expect("failed to spawn store UI thread");
        // 等 UI 线程完成 COM + WinRT 初始化再返回，5 秒超时兜底。
        if ready_rx.recv_timeout(Duration::from_secs(5)).is_err() {
            eprintln!("[licensing] store-ui-thread 5 秒内未就绪");
        }
        tx
    })
}

/// 在专用 UI 线程同步执行 `f`，把结果拿回。
///
/// `timeout=None` 无限等待——用于弹购买/登录窗的调用（用户可能登录几十分钟，
/// 有限超时会在用户已付款后中断链路，造成"付了钱却显示失败"）。
/// `timeout=Some` 有限超时——用于纯查询，网络异常时尽快 fallback 保留本地状态。
///
/// 未打包 desktop app 关键：把主窗口 HWND 塞进闭包，闭包里对 StoreContext 调
/// `IInitializeWithWindow::Initialize(hwnd)`，Store 弹窗才有 owner。
fn run_on_ui_thread<F, T>(
    app: &AppHandle,
    timeout: Option<Duration>,
    f: F,
) -> Result<T, StoreIapError>
where
    F: FnOnce(HWND) -> Result<T, StoreIapError> + Send + 'static,
    T: Send + 'static,
{
    let caller_tid = thread::current().id();
    println!("[licensing] run_on_ui_thread 调用线程 {:?}", caller_tid);

    // HWND 内部是裸指针不 impl Send，跨线程用 isize 搬运，进去再包回。
    let hwnd_isize: isize = match app.get_webview_window("main") {
        Some(win) => match win.hwnd() {
            Ok(h) => {
                let v = h.0 as isize;
                println!("[licensing] 主窗口 HWND = 0x{:X}", v);
                v
            }
            Err(e) => {
                eprintln!("[licensing] 获取 HWND 失败：{}", e);
                return Err(StoreIapError::UiThreadDispatch(format!(
                    "获取 HWND 失败: {}",
                    e
                )));
            }
        },
        None => {
            eprintln!("[licensing] 未找到 main 窗口");
            return Err(StoreIapError::UiThreadDispatch(
                "未找到 main 窗口".to_string(),
            ));
        }
    };

    let (tx, rx) = mpsc::sync_channel::<Result<T, StoreIapError>>(1);
    let task: UiTask = Box::new(move || {
        let hwnd = HWND(hwnd_isize as *mut _);
        let result = f(hwnd);
        let _ = tx.send(result); // 接收方已 drop（调用方超时返回）时忽略。
    });

    let dispatcher = ui_thread_tx();
    dispatcher
        .send(task)
        .map_err(|e| StoreIapError::UiThreadDispatch(format!("send: {}", e)))?;

    match timeout {
        None => rx
            .recv()
            .map_err(|e| StoreIapError::UiThreadDispatch(format!("recv: {}", e)))?,
        Some(dur) => match rx.recv_timeout(dur) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                eprintln!("[licensing] store-ui-thread 任务 {:?} 内未返回", dur);
                Err(StoreIapError::UiThreadDispatch(format!(
                    "store-ui-thread {:?} 内未返回",
                    dur
                )))
            }
            Err(e) => Err(StoreIapError::UiThreadDispatch(format!("recv: {}", e))),
        },
    }
}

/// UI 线程主循环：COM STA → WinRT 初始化 → 消息泵 + 串行任务。
fn ui_thread_main(rx: mpsc::Receiver<UiTask>, ready_tx: mpsc::SyncSender<()>) {
    // 顺序不能颠倒：COM STA 必须先于 WinRT，否则 RPC_E_CHANGED_MODE。
    let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let com_code = com_hr.0 as u32;
    let com_result = if com_hr.is_ok() {
        println!("[licensing] CoInitializeEx(STA) ok (hr=0x{:08X})", com_code);
        UiThreadInit::Ok
    } else if com_code == 0x80010106 {
        eprintln!("[licensing] CoInitializeEx 返回 RPC_E_CHANGED_MODE，继续");
        UiThreadInit::CoInitFailed(com_code)
    } else {
        eprintln!("[licensing] CoInitializeEx 失败 0x{:08X}", com_code);
        UiThreadInit::CoInitFailed(com_code)
    };

    let ro_result = match unsafe { RoInitialize(RO_INIT_SINGLETHREADED) } {
        Ok(()) => {
            println!("[licensing] RoInitialize(STA) ok");
            UiThreadInit::Ok
        }
        Err(e) => {
            eprintln!(
                "[licensing] RoInitialize 失败 0x{:08X}: {}",
                e.code().0 as u32,
                e.message()
            );
            UiThreadInit::RoInitFailed(e.code().0 as u32)
        }
    };

    let _ = ready_tx.send(());
    drop(ready_tx);

    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(task) => {
                pump_pending_messages();
                if matches!(com_result, UiThreadInit::Ok) && matches!(ro_result, UiThreadInit::Ok) {
                    task();
                } else {
                    eprintln!(
                        "[licensing] 丢弃任务：初始化失败 com={:?} ro={:?}",
                        com_result, ro_result
                    );
                }
                pump_pending_messages();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => pump_pending_messages(),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                println!("[licensing] store-ui-thread dispatcher 断开，退出");
                break;
            }
        }
    }

    unsafe {
        RoUninitialize();
        if matches!(com_result, UiThreadInit::Ok) {
            CoUninitialize();
        }
    }
}

/// Pump 当前线程消息队列——IAsyncOperation 完成回调经 PostThreadMessage 派发，
/// 不 pump 会堆积，最终 `get()` 永不返回。
fn pump_pending_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
}

// ─── Store API 入口 ─────────────────────────────────────────────────

fn hstring_iterable(values: &[&str]) -> IIterable<HSTRING> {
    let vec: Vec<HSTRING> = values.iter().map(|v| HSTRING::from(*v)).collect();
    IIterable::<HSTRING>::from(vec)
}

/// 触发微软商店购买弹窗，阻塞等用户完成。返回订单标识写入本地缓存。
pub async fn request_purchase_advance(app: &AppHandle) -> Result<String, StoreIapError> {
    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || {
        run_on_ui_thread(&app_clone, None, |hwnd| -> Result<String, StoreIapError> {
            println!("[licensing] purchase: StoreContext::GetDefault start");
            let ctx =
                windows::Services::Store::StoreContext::GetDefault().map_err(classify_error)?;
            associate_with_window(&ctx, hwnd)?;

            let kinds = hstring_iterable(&["Durable"]);
            let ids = hstring_iterable(&[ADVANCE_PRODUCT_ID]);
            let query_op = ctx
                .GetStoreProductsAsync(&kinds, &ids)
                .map_err(classify_error)?;
            let query_result = query_op.get().map_err(classify_error)?;
            let products = query_result.Products().map_err(classify_error)?;
            let product = products
                .Lookup(&HSTRING::from(ADVANCE_PRODUCT_ID))
                .map_err(|_| StoreIapError::ProductNotFound)?;

            let purchase_op = product.RequestPurchaseAsync().map_err(classify_error)?;
            let result = purchase_op.get().map_err(classify_error)?;
            let status = result.Status().map_err(classify_error)?;

            match status {
                windows::Services::Store::StorePurchaseStatus::Succeeded
                | windows::Services::Store::StorePurchaseStatus::AlreadyPurchased => Ok(format!(
                    "store:{}:{}",
                    ADVANCE_PRODUCT_ID,
                    chrono::Utc::now().to_rfc3339()
                )),
                windows::Services::Store::StorePurchaseStatus::NotPurchased => {
                    Err(StoreIapError::UserCancelled)
                }
                windows::Services::Store::StorePurchaseStatus::NetworkError => {
                    Err(StoreIapError::NetworkError("无法连接微软商店".to_string()))
                }
                windows::Services::Store::StorePurchaseStatus::ServerError => {
                    Err(StoreIapError::Api("微软商店服务器错误".to_string()))
                }
                other => Err(StoreIapError::UnexpectedStatus(format!("{:?}", other))),
            }
        })
    })
    .await
    .map_err(|e| StoreIapError::Api(format!("blocking task panicked: {}", e)))?
}

/// 查询当前用户拥有的加载项 entitlement（恢复购买 / 启动同步用）。
pub async fn get_user_owned_addons(app: &AppHandle) -> Result<HashSet<String>, StoreIapError> {
    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || {
        run_on_ui_thread(
            &app_clone,
            Some(Duration::from_secs(60)),
            |hwnd| -> Result<HashSet<String>, StoreIapError> {
                println!("[licensing] entitlement: StoreContext::GetDefault start");
                let ctx =
                    windows::Services::Store::StoreContext::GetDefault().map_err(classify_error)?;
                associate_with_window(&ctx, hwnd)?;

                let app_license_op = ctx.GetAppLicenseAsync().map_err(classify_error)?;
                let app_license = app_license_op.get().map_err(classify_error)?;

                let mut owned = HashSet::new();
                let addon_licenses = app_license.AddOnLicenses().map_err(classify_error)?;
                let iter = addon_licenses.First().map_err(classify_error)?;
                loop {
                    if !iter.HasCurrent().map_err(classify_error)? {
                        break;
                    }
                    let kvp = iter.Current().map_err(classify_error)?;
                    let key = kvp.Key().map_err(classify_error)?.to_string();
                    let license = kvp.Value().map_err(classify_error)?;
                    if license.IsActive().map_err(classify_error)? {
                        if !key.is_empty() {
                            owned.insert(key);
                        }
                        // Store 返回的 key 可能是 SkuStoreId / InAppOfferToken 等多种格式，
                        // 一并收集，避免精确字符串匹配失败。
                        if let Ok(token) = license.InAppOfferToken() {
                            let s = token.to_string();
                            if !s.is_empty() {
                                owned.insert(s);
                            }
                        }
                        if let Ok(sku) = license.SkuStoreId() {
                            let s = sku.to_string();
                            if !s.is_empty() {
                                owned.insert(s);
                            }
                        }
                    }
                    iter.MoveNext().map_err(classify_error)?;
                }
                Ok(owned)
            },
        )
    })
    .await
    .map_err(|e| StoreIapError::Api(format!("blocking task panicked: {}", e)))?
}

/// 复核用户是否拥有 Advance 加载项 entitlement。
/// Ok(true)=已购买 / Ok(false)=未购买 / Err=无法获取（侧载、网络异常，调用方保留本地状态）。
///
/// 当前只卖一个加载项，任何 active add-on 都视为有效 Advance；
/// 精确匹配优先，防御将来引入第二个加载项。
pub async fn verify_advance_entitlement(app: &AppHandle) -> Result<bool, StoreIapError> {
    let owned = get_user_owned_addons(app).await?;
    if owned.is_empty() {
        return Ok(false);
    }
    if owned.contains(ADVANCE_PRODUCT_ID) {
        return Ok(true);
    }
    println!(
        "[licensing] 发现 active add-on 但 key 与 ADVANCE_PRODUCT_ID 不匹配，因当前仅售一个加载项仍视为已购买。owned keys: {:?}",
        owned
    );
    Ok(true)
}

/// 把 StoreContext 关联到主窗口。
/// 未打包 app 里 StoreContext 需 `IInitializeWithWindow` 关联 owner HWND，否则
/// broker 找不到宿主窗口返回 `0x80070578`（此处真实含义是"缺 initializer window"）。
/// MSIX 运行时 Windows 自动关联，Initialize 是无害 no-op，两种情况都调。
fn associate_with_window(
    ctx: &windows::Services::Store::StoreContext,
    hwnd: HWND,
) -> Result<(), StoreIapError> {
    let init: IInitializeWithWindow = ctx.cast().map_err(classify_error)?;
    unsafe { init.Initialize(hwnd) }.map_err(|e| {
        eprintln!(
            "[licensing] IInitializeWithWindow::Initialize 失败 0x{:08X}: {}",
            e.code().0 as u32,
            e.message()
        );
        classify_error(e)
    })?;
    Ok(())
}

/// windows::core::Error → 友好错误。
fn classify_error(err: windows::core::Error) -> StoreIapError {
    let code = err.code().0 as u32;
    if code == 0x80073D54 {
        return StoreIapError::NoPackageIdentity;
    }
    if code == 0x80070578 {
        eprintln!(
            "[licensing] 0x80070578 (RPC_E_NO_UI_THREAD) — store-ui-thread 应按 WinRT UI 线程初始化，检查 CoInitializeEx / RoInitialize 日志。"
        );
    }
    StoreIapError::Api(format!("HRESULT 0x{:08X}: {}", code, err.message()))
}
