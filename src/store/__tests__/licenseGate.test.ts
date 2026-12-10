// Advance 功能门控的行为锁：
// 1. 试用中 / 已解锁 → 高级功能放行；
// 2. 试用结束未购买（free + expired）→ 高级功能锁定；
// 3. 状态尚未加载 → 放行（避免首屏闪锁，也不因后端不可用阻塞前端开发）。
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { useLicenseStore } from '../licenseStore';
import { guardAdvance } from '../../features/licensing';
import { useUpgradeDialogStore } from '../upgradeDialogStore';
import type { LicenseStatus } from '../../services/licensing';

function status(patch: Partial<LicenseStatus>): LicenseStatus {
  return {
    tier: 'free',
    isPro: false,
    isTrial: false,
    isExpired: true,
    trialDaysRemaining: 0,
    trialStartedAt: null,
    trialExpiresAt: null,
    proUnlockedAt: null,
    reason: 'test',
    ...patch,
  };
}

describe('licenseStore 高级功能门控', () => {
  beforeEach(() => {
    useLicenseStore.setState({ status: null });
    useUpgradeDialogStore.setState({ open: false, feature: null });
  });

  it('试用中放行，不弹升级', () => {
    useLicenseStore.setState({ status: status({ tier: 'trial', isTrial: true, isExpired: false, trialDaysRemaining: 3 }) });
    const action = vi.fn();
    guardAdvance('premium_export', action);
    expect(action).toHaveBeenCalledTimes(1);
    expect(useUpgradeDialogStore.getState().open).toBe(false);
  });

  it('已解锁放行，不弹升级', () => {
    useLicenseStore.setState({ status: status({ tier: 'pro', isPro: true, isExpired: false }) });
    const action = vi.fn();
    guardAdvance('auto_backup', action);
    expect(action).toHaveBeenCalledTimes(1);
    expect(useUpgradeDialogStore.getState().open).toBe(false);
  });

  it('试用结束未购买 → 锁功能、弹升级，且不执行动作', () => {
    useLicenseStore.setState({ status: status({}) });
    const action = vi.fn();
    guardAdvance('insight_report', action);
    expect(action).not.toHaveBeenCalled();
    expect(useUpgradeDialogStore.getState().open).toBe(true);
    expect(useUpgradeDialogStore.getState().feature).toBe('insight_report');
  });

  it('状态未加载 → 放行，避免首屏闪锁', () => {
    const action = vi.fn();
    guardAdvance('deep_review', action);
    expect(action).toHaveBeenCalledTimes(1);
    expect(useUpgradeDialogStore.getState().open).toBe(false);
  });
});
