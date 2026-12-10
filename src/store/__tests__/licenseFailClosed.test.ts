// 授权保守拒绝行为锁：后端持续故障时，不能让 Pro 功能永久免费开放。
// 对齐参考产品生产实现：首次加载乐观放行（防首屏闪锁），但一旦确认
// 加载失败（refreshAttempted=true）且无 status，则一律锁定。
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { licenseApi, type LicenseStatus } from '../../services/licensing';

vi.mock('../../services/licensing', () => ({
  licenseApi: {
    checkStatus: vi.fn(),
    purchase: vi.fn(),
    restore: vi.fn(),
    getProductId: vi.fn(),
    reset: vi.fn(),
    extendTrial: vi.fn(),
  },
}));

describe('授权加载失败 → 保守拒绝', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    // 每次测试用全新模块实例，隔离模块级 refreshAttempted。
    vi.resetModules();
  });

  it('Tauri 环境后端查询失败 → status 为空，canUse 拒绝', async () => {
    // 模拟 Tauri webview 环境（有 __TAURI_INTERNALS__）
    (window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {};
    vi.mocked(licenseApi.checkStatus).mockRejectedValueOnce(new Error('backend down'));

    const { useLicenseStore } = await import('../licenseStore');
    await useLicenseStore.getState().initialize();

    expect(useLicenseStore.getState().status).toBeNull();
    expect(useLicenseStore.getState().canUse('premium_export')).toBe(false);
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  });

  it('纯浏览器环境（vite dev）→ 放行全部功能', async () => {
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    const { useLicenseStore } = await import('../licenseStore');
    await useLicenseStore.getState().initialize();
    expect(useLicenseStore.getState().status?.isPro).toBe(true);
    expect(useLicenseStore.getState().canUse('deep_review')).toBe(true);
  });

  it('恢复购买进行中 → restoring=true，且后台 refresh 不覆盖状态', async () => {
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    const { useLicenseStore } = await import('../licenseStore');
    const proStatus: LicenseStatus = {
      tier: 'pro',
      isPro: true,
      isTrial: false,
      isExpired: false,
      trialDaysRemaining: 0,
      trialStartedAt: null,
      trialExpiresAt: null,
      proUnlockedAt: 'test',
      reason: 'test',
    };
    let resolveRestore!: (value: LicenseStatus) => void;
    vi.mocked(licenseApi.restore).mockImplementationOnce(
      () => new Promise<LicenseStatus>((resolve) => { resolveRestore = resolve; }),
    );

    const pending = useLicenseStore.getState().restore();
    expect(useLicenseStore.getState().restoring).toBe(true);

    await useLicenseStore.getState().refresh();
    expect(vi.mocked(licenseApi.checkStatus)).not.toHaveBeenCalled();

    resolveRestore(proStatus);
    await pending;
    expect(useLicenseStore.getState().restoring).toBe(false);
    expect(useLicenseStore.getState().status?.isPro).toBe(true);
  });

  it('启动首查抖动 → 重试成功后放行（付费红线）', async () => {
    (window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {};
    const proStatus: LicenseStatus = {
      tier: 'pro',
      isPro: true,
      isTrial: false,
      isExpired: false,
      trialDaysRemaining: 0,
      trialStartedAt: null,
      trialExpiresAt: null,
      proUnlockedAt: 'test',
      reason: 'test',
    };
    vi.mocked(licenseApi.checkStatus)
      .mockRejectedValueOnce(new Error('flaky 1'))
      .mockRejectedValueOnce(new Error('flaky 2'))
      .mockResolvedValueOnce(proStatus);

    const { useLicenseStore } = await import('../licenseStore');
    await useLicenseStore.getState().initialize();

    expect(useLicenseStore.getState().status?.isPro).toBe(true);
    expect(useLicenseStore.getState().canUse('premium_export')).toBe(true);
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  });

  it('refresh 失败不清空已有 pro 状态（已购用户不被误锁）', async () => {
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    const proStatus: LicenseStatus = {
      tier: 'pro',
      isPro: true,
      isTrial: false,
      isExpired: false,
      trialDaysRemaining: 0,
      trialStartedAt: null,
      trialExpiresAt: null,
      proUnlockedAt: 'test',
      reason: 'test',
    };
    vi.mocked(licenseApi.checkStatus)
      .mockResolvedValueOnce(proStatus)
      .mockRejectedValueOnce(new Error('refresh flaky'));

    const { useLicenseStore } = await import('../licenseStore');
    await useLicenseStore.getState().initialize();
    expect(useLicenseStore.getState().status?.isPro).toBe(true);

    await useLicenseStore.getState().refresh();
    expect(useLicenseStore.getState().status?.isPro).toBe(true);
    expect(useLicenseStore.getState().canUse('deep_review')).toBe(true);
  });
});
