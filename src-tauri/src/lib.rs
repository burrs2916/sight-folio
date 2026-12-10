mod application;
mod commands;
mod domain;
mod error;
mod infrastructure;
mod parser;
mod plugins;

use application::licensing::LicensingService;
use application::{
    DeleteGroupUseCase, DeleteIconUseCase, GetAllGroupsUseCase, GetAllIconsUseCase,
    GetGroupUseCase, GetIconUseCase, GetIconsByGroupUseCase, SaveGroupUseCase, SaveIconUseCase,
};
use application::{
    DeletePresetConfigUseCase, GetConfigUseCase, GetPresetConfigUseCase, ResetConfigUseCase,
    SavePresetConfigUseCase, UpdateConfigUseCase,
};
use commands::{
    init_logger_state, AnalysisState, AuthState, ComponentPluginState, CorpusState,
    DatasourceState, FileWatcherState, IconsState, SettingsState, TerminalManager,
};
use infrastructure::database::{init_tables, migrate};
use infrastructure::{
    CorpusDatabase, Database, SqliteAnalysisRepository, SqliteAuthRepository,
    SqliteCorpusRepository, SqliteDatasourceRepository, SqliteIconRepository,
    SqliteProjectCallEdgeRepository, SqliteProjectChangeCouplingRepository,
    SqliteProjectCodeCloneRepository, SqliteProjectCodeIndexRepository,
    SqliteProjectDataFlowRepository, SqliteProjectDependencyRepository,
    SqliteProjectFileMetricRepository, SqliteProjectFileRepository,
    SqliteProjectGitChurnRepository, SqliteProjectLayerRepository, SqliteProjectModuleRepository,
    SqliteProjectSymbolRefRepository, SqliteProjectSymbolRepository,
    SqliteProjectTechDebtRepository, SqliteReviewFindingRepository, SqliteReviewRuleRepository,
    SqliteScanJobRepository, SqliteSettingsRepository, SqliteWorkVersionRepository,
    SqliteWritingRepository,
};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::webview::{PermissionKind, PermissionResponse};
use tauri::{Emitter, Manager};
use tauri::{WebviewUrl, WebviewWindowBuilder};

/// 拉起独立原生「代码工作台」窗口。
///
/// - 若 `code-workbench` 窗口已存在：聚焦它并 emit 打开事件（携带文件/行/分析），
///   前端监听后 openWorkbenchTab —— 避免重复创建、复用单例（IDE 风格）。
/// - 否则用 WebviewWindowBuilder 创建新系统窗口，初始 URL 带 `workbench=1` query
///   （前端 App 顶层据此渲染 CodeWorkbenchStandalone 而非主布局），并附带
///   fileId / line / analysisId 供新窗口自举加载项目与定位焦点文件。
#[tauri::command]
async fn spawn_code_workbench(
    app: tauri::AppHandle,
    file_id: String,
    line: Option<u32>,
    analysis_id: Option<String>,
) -> Result<(), String> {
    const LABEL: &str = "code-workbench";
    if let Some(win) = app.get_webview_window(LABEL) {
        let _ = win.emit(
            "code-workbench-open",
            serde_json::json!({
                "fileId": file_id,
                "line": line,
                "analysisId": analysis_id,
            }),
        );
        let _ = win.set_focus();
        return Ok(());
    }
    let query = format!(
        "workbench=1&fileId={}&line={}&analysisId={}",
        file_id,
        line.unwrap_or(0),
        analysis_id.unwrap_or_default()
    );
    let url = if let Some(dev) = app.config().build.dev_url.clone() {
        let base = dev.to_string().trim_end_matches('/').to_string();
        WebviewUrl::External(
            url::Url::parse(&format!("{}/?{}", base, query)).map_err(|e| e.to_string())?,
        )
    } else {
        WebviewUrl::App(PathBuf::from(format!("index.html?{}", query)))
    };
    WebviewWindowBuilder::new(&app, LABEL, url)
        .title("Sight Folio — 创作工作台")
        .inner_size(1280.0, 860.0)
        .min_inner_size(820.0, 600.0)
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// macOS：dev 模式（非 .app bundle）下 Dock 无应用图标。
///
/// 根因：macOS 的 Dock 图标由 `.app` bundle 内 Info.plist（`CFBundleIconFile`）
/// 指向的 icon.icns 提供；`tauri dev` 直接运行裸二进制、不生成 bundle，
/// 因此 Dock/程序坞显示通用二进制图标。而 `Window::set_icon` 在 macOS 是
/// no-op（底层 tao 0.37 未实现该方法，仅 Linux 有实现）。
///
/// 唯一可靠的运行时路径是给 `NSApplication` 调用 `setApplicationIconImage:`：
/// 这里把 `tauri.conf.json bundle.icon` 同源的 PNG 编译期嵌入，启动时构造
/// NSImage 设为 Dock 图标。打包版（.app）由 bundle 机制提供图标，本调用仅在
/// debug（dev）构建下执行，互不干扰。
#[cfg(target_os = "macos")]
fn apply_dev_dock_icon() {
    use objc2::AnyThread;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    // setup 钩子运行在主线程；拿不到 marker 时直接返回，图标问题不阻塞启动。
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let ns_app = NSApplication::sharedApplication(mtm);

    // 与 bundle.icon 同源的 512×512 PNG（icons/icon.png），编译期嵌入，
    // 运行时不依赖任何路径，dev 与打包环境均可用。
    let png: &[u8] = include_bytes!("../icons/icon.png");
    let data = NSData::with_bytes(png);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        // setApplicationIconImage: 为 AppKit 消息发送，objc2 绑定标注 unsafe
        unsafe {
            ns_app.setApplicationIconImage(Some(&*image));
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // ─── debug.log 诊断日志（商城发布兼容性准备）───
    // 尽早初始化（Builder 之前）：panic hook 必须在应用逻辑运行前就位，
    // 否则启动阶段的 panic（DB schema 升级失败等）只打到 stderr——打包版
    // （windows_subsystem = "windows"）没有控制台，panic 就彻底无痕了。
    // 路径优先级：exe 同级（本地测试主位置）→ 系统数据目录（安装版兜底）→ cwd。
    let debug_paths = infrastructure::logging::debug_log::resolve_default_paths();
    infrastructure::logging::debug_log::init_paths(debug_paths);
    infrastructure::logging::debug_log::install_panic_hook();
    infrastructure::logging::debug_log::boot_banner();
    infrastructure::logging::debug_log::info(
        "boot",
        &format!(
            "logs: {:?}",
            infrastructure::logging::debug_log::resolve_default_paths()
        ),
    );

    tauri::Builder::default()
        // ─── WebView 权限处理器（tauri 2.12+）───
        // 默认情况下（tauri 2.11 及以前）宿主不注册 WebView 的权限请求事件，
        // Windows WebView2 / macOS WKWebView 会对 getUserMedia（麦克风/摄像头）等
        // 请求直接"默认拒绝"，表现为点击语音后报错而不弹授权窗。
        // 这里对媒体权限返回 Default，交给内核继续走默认授权流程：
        //   - Windows: WebView2 弹默认权限提示 UI
        //   - macOS:   WKWebView 经系统弹麦克风/摄像头授权窗
        //   - Linux:   Default 等价 Deny（见 PermissionResponse 文档）
        .on_permission_request(|_, kind| match kind {
            PermissionKind::Microphone | PermissionKind::Camera => PermissionResponse::Default,
            _ => PermissionResponse::Deny,
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let db = match Database::new(app.handle()) {
                Ok(db) => db,
                Err(e) => {
                    // 启动失败是打包版最难排查的场景（无控制台可看），必须留痕 debug.log。
                    infrastructure::logging::debug_log::error(
                        "boot",
                        &format!("database init failed: {e}"),
                    );
                    return Err(e.into());
                }
            };

            {
                let conn = db.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                init_tables(&conn)?;
                migrate(&conn)?;
            }

            let db_arc = Arc::new(db);

            let auth_repo = SqliteAuthRepository::new(db_arc.clone());
            let settings_repo = SqliteSettingsRepository::new(db_arc.clone());
            let icon_repo = SqliteIconRepository::new(db_arc.clone());
            let datasource_repo = SqliteDatasourceRepository::new(db_arc.clone());
            let analysis_repo = Arc::new(SqliteAnalysisRepository::new(db_arc.clone()));

            // ─── sight-folio 7 个核心 repository ───
            let project_file_repo = Arc::new(SqliteProjectFileRepository::new(db_arc.clone()));
            let project_module_repo = Arc::new(SqliteProjectModuleRepository::new(db_arc.clone()));
            let project_dependency_repo =
                Arc::new(SqliteProjectDependencyRepository::new(db_arc.clone()));
            let project_layer_repo = Arc::new(SqliteProjectLayerRepository::new(db_arc.clone()));
            let review_rule_repo = Arc::new(SqliteReviewRuleRepository::new(db_arc.clone()));
            let review_finding_repo = Arc::new(SqliteReviewFindingRepository::new(db_arc.clone()));
            let scan_job_repo = Arc::new(SqliteScanJobRepository::new(db_arc.clone()));
            let project_symbol_repo = Arc::new(SqliteProjectSymbolRepository::new(db_arc.clone()));
            let project_symbol_ref_repo =
                Arc::new(SqliteProjectSymbolRefRepository::new(db_arc.clone()));
            let project_file_metric_repo =
                Arc::new(SqliteProjectFileMetricRepository::new(db_arc.clone()));
            let project_tech_debt_repo =
                Arc::new(SqliteProjectTechDebtRepository::new(db_arc.clone()));
            let project_code_index_repo =
                Arc::new(SqliteProjectCodeIndexRepository::new(db_arc.clone()));
            let project_git_churn_repo =
                Arc::new(SqliteProjectGitChurnRepository::new(db_arc.clone()));
            let project_call_edge_repo =
                Arc::new(SqliteProjectCallEdgeRepository::new(db_arc.clone()));
            let project_code_clone_repo =
                Arc::new(SqliteProjectCodeCloneRepository::new(db_arc.clone()));
            let project_change_coupling_repo =
                Arc::new(SqliteProjectChangeCouplingRepository::new(db_arc.clone()));
            let project_data_flow_repo =
                Arc::new(SqliteProjectDataFlowRepository::new(db_arc.clone()));
            // ─── 写作域 repository（Sight Folio）───
            let writing_repo = Arc::new(SqliteWritingRepository::new(db_arc.clone()));
            // 成稿版本（完结作品重设计 B1）：版本头/内容副本/导出产物三表的仓储
            let work_version_repo = Arc::new(SqliteWorkVersionRepository::new(db_arc.clone()));

            // ─── 导出任务队列（B4）：先把上次进程残留的 queued/running 改判 failed
            //（§5.2-4，顺序不能反：先清污再开工，否则僵尸任务会被领起来再自杀），
            // 再拉起轮询线程（并发上限 2，Q5 默认；只读快照渲染，绝不回生活章节）。
            {
                use crate::application::work_version::export_jobs;
                match export_jobs::fail_interrupted_exports(&work_version_repo) {
                    Ok(0) => {}
                    Ok(n) => eprintln!(
                        "[sight-folio] 启动：{n} 个残留导出任务已改判失败（上次导出被中断）"
                    ),
                    Err(e) => eprintln!("[sight-folio] 启动清理残留导出任务失败：{e}"),
                }
                let settings_for_queue = Arc::new(SqliteSettingsRepository::new(db_arc.clone()));
                let versions_for_queue = work_version_repo.clone();
                let writing_for_queue = writing_repo.clone();
                std::thread::spawn(move || {
                    export_jobs::run_queue_loop(
                        versions_for_queue,
                        writing_for_queue,
                        settings_for_queue,
                    );
                });
            }

            // ─── 语料库（独立 corpus.db，与业务库隔离）───
            // B2 降级：语料库是可选功能，初始化失败**不得** abort 整个应用——
            // 记录原因并注册 unavailable 状态，corpus 命令统一返回明确错误，
            // 前端经 corpus_status 探测后显示「语料库不可用」。
            // （历史教训：这里的 `.expect()` 曾因 schema 升级失败让应用启动即 SIGABRT。）
            let corpus_state = match CorpusDatabase::new() {
                Ok(corpus_db) => {
                    let repo = Arc::new(SqliteCorpusRepository::new(Arc::new(corpus_db)));
                    CorpusState::ready(repo)
                }
                Err(e) => {
                    eprintln!("[sight-folio] corpus database unavailable, degrading: {e}");
                    infrastructure::logging::debug_log::warn(
                        "corpus",
                        &format!("corpus database unavailable, degrading: {e}"),
                    );
                    CorpusState::unavailable(e.to_string())
                }
            };

            let auth_state = AuthState {
                get_config_use_case: GetConfigUseCase::new(auth_repo.clone()),
                update_config_use_case: UpdateConfigUseCase::new(auth_repo.clone()),
                reset_config_use_case: ResetConfigUseCase::new(auth_repo.clone()),
                get_preset_config_use_case: GetPresetConfigUseCase::new(auth_repo.clone()),
                save_preset_config_use_case: SavePresetConfigUseCase::new(auth_repo.clone()),
                delete_preset_config_use_case: DeletePresetConfigUseCase::new(auth_repo),
            };

            let settings_state = SettingsState {
                repository: settings_repo,
            };

            let icons_state = IconsState {
                get_all_groups_use_case: GetAllGroupsUseCase::new(icon_repo.clone()),
                get_group_use_case: GetGroupUseCase::new(icon_repo.clone()),
                save_group_use_case: SaveGroupUseCase::new(icon_repo.clone()),
                delete_group_use_case: DeleteGroupUseCase::new(icon_repo.clone()),
                get_all_icons_use_case: GetAllIconsUseCase::new(icon_repo.clone()),
                get_icons_by_group_use_case: GetIconsByGroupUseCase::new(icon_repo.clone()),
                get_icon_use_case: GetIconUseCase::new(icon_repo.clone()),
                save_icon_use_case: SaveIconUseCase::new(icon_repo.clone()),
                delete_icon_use_case: DeleteIconUseCase::new(icon_repo),
            };

            let datasource_state = DatasourceState {
                repository: datasource_repo,
            };

            let analysis_state = AnalysisState {
                repository: (*analysis_repo).clone(),
            };

            let component_plugin_state = ComponentPluginState { db: db_arc.clone() };

            let logger_state = init_logger_state();

            app.manage(auth_state);
            app.manage(settings_state);
            app.manage(icons_state);
            app.manage(datasource_state);
            app.manage(analysis_state);
            app.manage(component_plugin_state);
            // AI Agent 命令（save_provider / list_providers / save_agent …）依赖 State<'_, Arc<Database>>，必须注册
            app.manage(db_arc.clone());
            app.manage(logger_state);
            app.manage(crate::commands::project_scan::AnalysisCancelState::default());
            // 文件内容读一次共享缓存（消除各分析阶段重复 read_to_string 的磁盘 I/O）
            app.manage(crate::commands::project_scan::ScanContentCache::new());

            // sight-folio 核心 repository
            app.manage(project_file_repo);
            app.manage(project_module_repo);
            app.manage(project_dependency_repo);
            app.manage(project_layer_repo);
            app.manage(review_rule_repo);
            app.manage(review_finding_repo);
            app.manage(scan_job_repo);
            app.manage(project_symbol_repo);
            app.manage(project_symbol_ref_repo);
            app.manage(project_file_metric_repo);
            app.manage(project_tech_debt_repo);
            app.manage(project_code_index_repo);
            app.manage(project_git_churn_repo);
            app.manage(project_call_edge_repo);
            app.manage(project_code_clone_repo);
            app.manage(project_change_coupling_repo);
            app.manage(project_data_flow_repo);
            app.manage(analysis_repo.clone());
            app.manage(writing_repo);
            app.manage(work_version_repo);
            app.manage(corpus_state);

            // 文件监视器状态
            app.manage(FileWatcherState::new());

            // 代码工作台集成终端会话表
            app.manage(TerminalManager::new());

            // 授权服务（试用 / 解锁）：状态落在应用数据目录 license.json。
            // 用 app_data_dir 而非 db 路径——授权状态与业务数据库解耦。
            let licensing_service = Arc::new(LicensingService::new(
                app.path()
                    .app_data_dir()
                    .unwrap_or_else(|_| PathBuf::from(".")),
            ));
            // 启动后异步与微软商店同步 entitlement（仅 Windows 有意义）。
            // 主窗口已在 setup 阶段存在，Store API 需要其 HWND 关联。
            {
                let licensing_for_sync = licensing_service.clone();
                let app_handle_for_sync = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    licensing_for_sync
                        .sync_with_store(&app_handle_for_sync)
                        .await;
                });
            }
            app.manage(licensing_service);

            // 主窗口必须在 setup 阶段存在；标题用 tauri.conf.json 的默认值（"Sight Folio"），
            // 不在用户可见的标题栏注入构建/版本信息。
            let _main_window = app
                .get_webview_window("main")
                .expect("main webview window must exist in setup");

            // macOS dev 模式 Dock 图标（debug 构建才需要；打包版由 .app bundle 提供）
            #[cfg(target_os = "macos")]
            if cfg!(debug_assertions) {
                apply_dev_dock_icon();
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_auth_config,
            commands::update_auth_config,
            commands::reset_auth_config,
            commands::get_preset_config,
            commands::save_preset_config,
            commands::delete_preset_config,
            commands::get_setting,
            commands::set_setting,
            commands::delete_setting,
            commands::get_database_status,
            commands::get_all_groups,
            commands::get_group,
            commands::save_group,
            commands::delete_group,
            commands::get_all_icons,
            commands::get_icons_by_group,
            commands::get_icon,
            commands::save_icon,
            commands::delete_icon,
            commands::upload_icon,
            commands::get_icon_file_url,
            commands::get_icon_file_urls,
            commands::get_all_datasources,
            commands::get_datasource,
            commands::save_datasource,
            commands::delete_datasource,
            commands::db_test_connection,
            commands::db_execute_query,
            commands::get_all_analyses,
            commands::get_analysis,
            commands::get_analyses_by_category,
            commands::create_analysis,
            commands::update_analysis,
            commands::delete_analysis,
            commands::get_all_analysis_categories,
            commands::get_analysis_category,
            commands::save_analysis_category,
            commands::delete_analysis_category,
            commands::write_log_entry,
            commands::write_log_batch,
            commands::append_debug_log,
            commands::get_log_dir_path,
            commands::read_file_as_data_url,
            commands::save_background_asset,
            commands::get_project_assets_dir,
            commands::list_assets,
            commands::save_asset,
            commands::delete_asset,
            commands::get_asset_thumbnail,
            commands::rename_asset,
            commands::get_all_component_plugins,
            commands::get_enabled_component_plugins,
            commands::get_component_plugin_by_type,
            commands::create_component_plugin,
            commands::update_component_plugin,
            commands::delete_component_plugin,
            commands::toggle_component_plugin,
            commands::get_component_categories,
            commands::create_component_category,
            commands::update_component_category,
            commands::delete_component_category,
            commands::move_plugin_to_category,
            commands::save_thumbnail,
            commands::check_thumbnails_exist,
            commands::read_file_bytes,
            commands::resolve_asset_ref,
            // ─── sight-folio 扫描与审查 ───
            commands::scan_project,
            commands::check_scan_freshness,
            commands::check_gitignore,
            commands::save_scan_excludes,
            commands::cancel_scan_job,
            commands::cancel_analysis,
            commands::reset_analysis_cancel,
            commands::get_latest_scan_job,
            commands::get_scan_delta,
            commands::list_project_files,
            commands::list_project_modules,
            commands::list_project_dependencies,
            commands::list_project_layers,
            commands::list_review_rules,
            commands::list_review_findings,
            commands::count_findings_by_severity,
            // 审查执行 + 依赖检测
            commands::run_review_rules,
            commands::sync_analyzer_rules,
            commands::detect_dependencies,
            // 解析器能力查询（R45 前后端能力联动）
            commands::list_parser_capabilities,
            commands::parser_capability_for,
            // 代码写回（R46 P1：AI 改代码的前提）
            commands::write_file,
            // AI 改动评审台账（R47 P2-A：先落盘、再评审，逐条可撤销）
            commands::list_code_changes,
            commands::count_pending_code_changes,
            commands::keep_code_change,
            commands::revert_code_change,
            commands::revert_code_changes_by_conversation,
            // 架构分层 CRUD
            commands::save_project_layer,
            commands::delete_project_layer,
            commands::sync_files_to_canvas,
            // 目录与 Git 工具命令
            commands::read_directory,
            commands::get_git_repo_info,
            // 文件变更监视
            commands::start_watching,
            commands::stop_watching,
            commands::get_watch_status,
            // ─── 代码结构索引与设计模式 ───
            commands::analyze_code_structure,
            commands::list_project_symbols,
            commands::count_symbols_by_kind,
            commands::list_design_patterns,
            commands::redetect_design_patterns,
            // ─── 符号级引用分析 + 符号索引搜索 ───
            commands::analyze_symbol_references,
            commands::list_symbol_refs,
            commands::search_project_symbols,
            // ─── 文件度量分析（复杂度热力图）───
            commands::analyze_file_metrics,
            commands::list_file_metrics,
            // ─── 技术债扫描（TODO/FIXME/HACK 等）───
            commands::scan_tech_debt,
            commands::list_tech_debt,
            // ─── 代码全文索引（search_code_content）───
            commands::index_code_content,
            commands::search_code_content,
            commands::count_code_index,
            // ─── 死代码检测（零引用符号）───
            commands::detect_dead_symbols,
            commands::list_dead_symbols,
            // ─── Git 变更热点（churn vs complexity）───
            commands::is_git_repo,
            commands::analyze_git_history,
            commands::list_git_churn,
            // ─── 函数调用图（影响面分析）───
            commands::analyze_call_graph,
            commands::list_call_edges,
            commands::query_call_reachability,
            // ─── 源码查看（画布实体 → 代码行的最后一跳）───
            commands::read_source_file,
            // ─── 代码克隆检测（重复率，winnowing 指纹）───
            commands::detect_code_clones,
            commands::list_code_clones,
            // ─── 变更耦合（时间维度：总是一起改的文件对 / 隐性架构耦合）───
            commands::analyze_change_coupling,
            commands::list_change_coupling,
            commands::analyze_data_flow,
            commands::list_data_flow,
            // ─── AI Agent 系统 ───
            commands::list_providers,
            commands::save_provider,
            commands::delete_provider,
            commands::list_endpoints,
            commands::list_endpoints_by_provider,
            commands::save_endpoint,
            commands::delete_endpoint,
            commands::list_models,
            commands::list_models_by_endpoint,
            commands::scan_ollama,
            commands::import_ollama_models,
            commands::save_model,
            commands::delete_model,
            commands::test_endpoint_connection,
            commands::test_model_chat,
            commands::list_agents,
            commands::save_agent,
            commands::delete_agent,
            commands::list_conversations,
            commands::create_conversation,
            commands::delete_conversation,
            commands::list_messages,
            commands::save_message,
            commands::delete_messages,
            commands::run_agent,
            commands::cancel_agent_run,
            commands::resolve_tool_approval,
            // ─── AI 上下文包持久化 ───
            commands::save_ai_context_pack,
            // 分节级增量：只重写变化的分节 + 轻量取戳（无正文）用于水合
            commands::save_ai_context_sections,
            commands::list_ai_context_section_stamps,
            commands::list_ai_context_packs,
            commands::get_ai_context_pack,
            commands::get_ai_context_section,
            commands::delete_ai_context_pack,
            commands::save_ai_insight,
            commands::list_ai_insights,
            commands::resolve_ai_insight,
            commands::verify_diagnosis_insights,
            // ─── 自动分析编排（上下文更新后自动交给用户选定的 Agent）───
            commands::list_ai_auto_analysis_rules,
            commands::save_ai_auto_analysis_rule,
            commands::delete_ai_auto_analysis_rule,
            commands::mark_ai_auto_analysis_run,
            commands::record_ai_auto_analysis_run,
            commands::list_ai_auto_analysis_runs,
            commands::list_ai_analysis_coverage,
            commands::finish_ai_auto_analysis_run,
            commands::list_ai_auto_analysis_latest_per_rule,
            commands::reap_stale_analysis_runs,
            // ─── 焦点目标巡查派单（轮转在「补维度」之外也「补文件」）───
            commands::record_ai_focus_assignments,
            commands::list_ai_focus_assignments,
            commands::settle_ai_focus_assignments,
            // ─── 指标快照基线（模块无关：后端只存取，指标由模块自己算）───
            commands::record_ai_metric_snapshot,
            commands::list_ai_metric_snapshots,
            // ─── 实体回归基线（总量之外再答「哪个文件在变坏」）───
            commands::record_ai_entity_snapshot,
            commands::list_ai_entity_snapshots,
            spawn_code_workbench,
            // ─── 代码工作台集成终端（IDE 标准可交互 shell）───
            commands::spawn_terminal,
            commands::terminal_write,
            commands::terminal_resize,
            commands::terminal_kill,
            commands::terminal_replay,
            // ─── 操作系统级辅助命令（Reveal in File Manager 等）───
            commands::reveal_in_file_manager,
            // ─── macOS 语音识别权限主动请求（Web Speech API 依赖）───
            commands::request_speech_authorization,
            // ─── ACP Host WebSocket 桥（P0.1）：外部 ACP Agent 经 ws 驱动本工作台 ───
            commands::start_acp_ws_server,
            commands::send_acp_ws,
            commands::stop_acp_ws_server,
            // ─── 写作域（Sight Folio）：书籍与章节 CRUD ───
            commands::list_writing_books,
            commands::save_writing_book,
            commands::delete_writing_book,
            // ─── 成稿版本（完结作品重设计 B1）：锁定版本 / 正稿唯一 / 快照读取 ───
            commands::lock_work_version,
            commands::list_work_versions,
            commands::get_version_snapshot,
            commands::set_final_version,
            commands::delete_work_version,
            // ─── 作品库根（B3）：读取即建目录 / 换根（创建失败如实抛错，无静默降级）───
            commands::get_works_library_root,
            commands::set_works_library_root,
            // ─── 导出任务队列（B4）：快照渲染 / 排队可见 / 原地重试（§5.2）───
            commands::enqueue_export,
            commands::list_export_jobs,
            commands::retry_export_job,
            commands::dismiss_export_job,
            commands::list_export_artifacts,
            commands::reveal_artifact,
            commands::copy_artifact_to,
            // 写作台徽标计数（B6）：命令名沿用，实现改按 export_artifacts（§6）
            commands::query_completed_work_count,
            commands::list_writing_chapters,
            commands::get_writing_chapter,
            commands::save_writing_chapter,
            commands::rename_writing_chapter,
            commands::save_writing_chapter_content,
            // 章→剧情线挂线/解绑：后端早已实现，此处曾漏注册（调用必失败）。
            commands::set_writing_chapter_storyline,
            commands::save_writing_chapter_snapshot,
            commands::list_writing_chapter_snapshots,
            commands::rename_writing_chapter_snapshot,
            commands::list_writing_setting_revisions,
            commands::restore_writing_setting_revision,
            commands::delete_writing_chapter,
            commands::list_corpus_books,
            commands::import_corpus_file,
            commands::delete_corpus_book,
            commands::update_corpus_book,
            commands::set_corpus_book_tags,
            commands::search_corpus_books_by_tag,
            commands::rename_corpus_tag,
            commands::merge_corpus_tags,
            commands::delete_corpus_tag,
            commands::list_corpus_tag_counts,
            commands::search_corpus,
            commands::corpus_status,
            commands::corpus_maintenance_status,
            commands::rebuild_corpus_index,
            commands::check_corpus_duplicate,
            commands::scan_corpus_duplicates,
            commands::optimize_corpus_storage,
            // ─── 写作域 P1：创作设定库（人设卡/世界观）+ 导出写盘 ───
            commands::list_writing_settings,
            commands::save_writing_setting,
            commands::delete_writing_setting,
            commands::save_text_file,
            // ─── 写作域 P4：写作统计 ───
            commands::list_writing_daily_stats,
            // ─── 写作域 P5：大纲 + EPUB 导出 ───
            commands::list_writing_outlines,
            commands::save_writing_outline,
            commands::delete_writing_outline,
            commands::list_writing_timeline_events,
            commands::save_writing_timeline_event,
            commands::delete_writing_timeline_event,
            commands::list_writing_storylines,
            commands::save_writing_storyline,
            commands::delete_writing_storyline,
            commands::list_writing_foreshadowings,
            commands::save_writing_foreshadowing,
            commands::delete_writing_foreshadowing,
            commands::list_writing_annotations,
            commands::save_writing_annotation,
            commands::delete_writing_annotation,
            // 按设定卡反查正文批注（人物卡「正文批注引用」）：后端早已实现，此处曾漏注册。
            commands::list_writing_annotations_by_setting,
            commands::list_writing_notes,
            commands::save_writing_note,
            commands::delete_writing_note,
            commands::save_writing_epub,
            commands::save_writing_docx,
            commands::save_writing_pdf,
            commands::backup_writing_book,
            commands::restore_writing_book,
            commands::scan_writing_book,
            commands::import_writing_book,
            // ─── 写作域 Phase 1：外部素材采集（图片/文字/记事本/链接 → 素材库） ───
            commands::list_external_captures,
            commands::save_external_capture,
            commands::delete_external_capture,
            // ─── 授权（试用 / 购买 / 恢复）───
            commands::check_license_status,
            commands::purchase_advance,
            commands::restore_license,
            commands::reset_license,
            commands::extend_trial,
            commands::get_advance_product_id,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
