// 授权状态（Sight Folio）：试用 / 解锁 / 高级功能门控。
//
// 单一真源在后端 license.json；本 store 是它的前端镜像，启动时由 App 显式调用
// initialize() 拉一次，购买/恢复后由 action 就地更新。不在 effect 里 setState——
// 初始化是命令式调用，不是渲染期副作用。
//
// 安全口径（对齐参考产品生产实现）：
// - 首次加载期间（status=null 且尚未尝试）乐观放行，避免 trial/pro 用户首屏闪锁；
// - 一旦尝试过加载仍无 status（后端持续故障）→ 保守拒绝，防止 Pro 功能被永久白嫖；
// - 纯浏览器环境（vite dev，无 Tauri 后端）按 Pro 放行，不阻塞前端开发。
import { create } from 'zustand';
import { licenseApi, type LicenseStatus, type ProFeature } from '../services/licensing';

/** 是否已尝试过拉取授权状态（模块级，参考产品同款：加载失败后不再乐观放行）。 */
let refreshAttempted = false;
/** 购买流程进行中：此时后台 refresh 不得用旧状态覆盖刚写入的 Pro。 */
let purchaseInProgress = false;
/** 恢复购买流程进行中：同样禁止后台 refresh 用旧状态覆盖刚恢复的 Pro。 */
let restoreInProgress = false;
/** 正在进行的 refresh，复用同一 Promise 避免并发竞态。 */
let refreshInFlight: Promise<void> | null = null;

function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

/** 纯浏览器环境的前端-only 状态：放行全部功能，仅用于 vite dev。 */
const FRONTEND_ONLY_STATUS: LicenseStatus = {
  tier: 'pro',
  isPro: true,
  isTrial: false,
  isExpired: false,
  trialDaysRemaining: 0,
  trialStartedAt: null,
  trialExpiresAt: null,
  proUnlockedAt: null,
  reason: 'frontend-only',
};

/** 后端响应合法性：垃圾/畸形响应一律视为失败，绝不能覆盖进 store。 */
function isValidLicenseStatus(s: unknown): s is LicenseStatus {
  return (
    !!s &&
    typeof (s as LicenseStatus).isPro === 'boolean' &&
    typeof (s as LicenseStatus).isTrial === 'boolean'
  );
}

interface LicenseState {
  status: LicenseStatus | null;
  /** 初始化是否已发起（成功失败都置 true，避免重复拉取）。 */
  initialized: boolean;
  /** 正在弹商店购买窗——前端据此显示 loading，避免重复点击。 */
  purchasing: boolean;
  /** 正在查询商店 entitlement——前端据此禁用恢复按钮，避免重复点击。 */
  restoring: boolean;
  error: string | null;

  initialize: () => Promise<void>;
  refresh: () => Promise<void>;
  purchase: () => Promise<boolean>;
  restore: () => Promise<boolean>;
  /** 高级功能是否可用：试用中或已解锁放行；加载失败后保守拒绝。 */
  canUse: (feature: ProFeature) => boolean;
  setExternalStatus: (status: LicenseStatus) => void;
}

export const useLicenseStore = create<LicenseState>((set, get) => ({
  status: null,
  initialized: false,
  purchasing: false,
  restoring: false,
  error: null,

  initialize: async () => {
    if (get().initialized) return;
    if (!isTauri()) {
      // 纯浏览器（vite dev）：无后端，全部放行，不阻塞开发。
      set({ status: FRONTEND_ONLY_STATUS, initialized: true });
      refreshAttempted = true;
      return;
    }
    // 付费红线：启动首查失败不能直接 fail-closed——已购用户会被锁死。
    // 自动重试 2 次（400ms / 1.2s 退避）扛启动抖动；仍失败才保守拒绝（防白嫖语义不变）。
    const retryDelaysMs = [0, 400, 1200];
    for (const delay of retryDelaysMs) {
      if (delay > 0) {
        await new Promise((resolve) => setTimeout(resolve, delay));
      }
      try {
        const status = await licenseApi.checkStatus();
        if (!isValidLicenseStatus(status)) {
          throw new Error('malformed license status');
        }
        set({ status, initialized: true });
        refreshAttempted = true;
        return;
      } catch {
        // 继续重试；最后一次失败走下面的保守拒绝。
      }
    }
    // 全部重试失败：保持 status=null，canUse 走保守拒绝。
    // 不伪造 pro 状态——否则后端故障时 Pro 功能永久免费开放。
    set({ initialized: true });
    refreshAttempted = true;
  },

  refresh: async () => {
    // 购买/恢复进行中跳过 refresh，避免用旧状态覆盖刚写入的 Pro。
    if (purchaseInProgress || restoreInProgress) return;
    // 已有 refresh 在进行中，复用同一个 Promise。
    if (refreshInFlight) return refreshInFlight;
    const run = async () => {
      try {
        const status = await licenseApi.checkStatus();
        if (!isValidLicenseStatus(status)) {
          // 付费红线：畸形响应不能用垃圾数据覆盖已有 status（可能覆盖掉 pro）。
          throw new Error('malformed license status');
        }
        set({ status });
      } catch (e) {
        // 后台刷新失败不清空 status，也不写 error（error 是购买操作专用）。
        console.warn('[license] refresh failed:', e);
      } finally {
        refreshAttempted = true;
      }
    };
    refreshInFlight = run().finally(() => {
      refreshInFlight = null;
    });
    return refreshInFlight;
  },

  purchase: async () => {
    purchaseInProgress = true;
    set({ purchasing: true, error: null });
    try {
      const status = await licenseApi.purchase();
      set({ status, purchasing: false });
      return true;
    } catch (e) {
      set({
        purchasing: false,
        error: e instanceof Error ? e.message : String(e),
      });
      return false;
    } finally {
      purchaseInProgress = false;
    }
  },

  restore: async () => {
    restoreInProgress = true;
    set({ restoring: true, error: null });
    try {
      const status = await licenseApi.restore();
      set({ status });
      return true;
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e) });
      return false;
    } finally {
      restoreInProgress = false;
      set({ restoring: false });
    }
  },

  canUse: (_feature: ProFeature) => {
    const status = get().status;
    if (!status) {
      // 首次加载期间乐观放行；一旦确认加载失败则保守拒绝。
      return !refreshAttempted;
    }
    return status.isPro || status.isTrial;
  },

  setExternalStatus: (status: LicenseStatus) => set({ status }),
}));

/** 非组件环境调用：拉取授权状态。 */
export function initializeLicense(): Promise<void> {
  return useLicenseStore.getState().initialize();
}

/** 高级功能是否可用（非组件环境）。 */
export function canUsePro(feature: ProFeature): boolean {
  return useLicenseStore.getState().canUse(feature);
}
