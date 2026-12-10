import { invoke } from './core';

// ─── 授权（Sight Folio 商业化基础设施）───
//
// 商业模式：微软商店免费下载 → 14 天试用全功能 → 过期锁高级功能 → 一次性买断解锁。
// 后端命令在 application/licensing + commands/licensing，此处只做 Tauri 调用封装。

/** 当前档位：trial 试用中 / free 试用结束未购买 / pro 已解锁。 */
export type LicenseTier = 'trial' | 'free' | 'pro';

export interface LicenseStatus {
  tier: LicenseTier;
  isPro: boolean;
  isTrial: boolean;
  isExpired: boolean;
  trialDaysRemaining: number;
  trialStartedAt: string | null;
  trialExpiresAt: string | null;
  proUnlockedAt: string | null;
  reason: string;
}

/** 需要解锁才能使用的高级功能标识。 */
export type ProFeature =
  | 'premium_export'   // 出版级导出 EPUB / DOCX / PDF
  | 'insight_report'   // 一致性体检 / 伏笔账本 / 出场矩阵
  | 'auto_backup'      // 自动版本化备份
  | 'deep_review';     // 全书上下文深度审阅（BYOK 基础对话保持免费）

export const licenseApi = {
  /** 读取当前授权状态。 */
  checkStatus: () => invoke<LicenseStatus>('check_license_status'),

  /** 触发微软商店购买弹窗（仅 Windows 商店版本可用）。 */
  purchase: () => invoke<LicenseStatus>('purchase_advance'),

  /** 从微软商店恢复购买。未找到记录时 reject。 */
  restore: () => invoke<LicenseStatus>('restore_license'),

  /** Advance 加载项 Product ID，用于商店深链。 */
  getProductId: () => invoke<string>('get_advance_product_id'),

  /** 仅 debug 构建可用：重置授权状态。 */
  reset: () => invoke<LicenseStatus>('reset_license'),

  /** 仅 debug 构建可用：延长试用天数。 */
  extendTrial: (days: number) => invoke<LicenseStatus>('extend_trial', { days }),
};
