import { useEffect } from 'react';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useLicenseStore } from '../../store/licenseStore';
import type { LicenseStatus } from '../../services/licensing';
import { useUpgradeDialogStore } from '../../store/upgradeDialogStore';
import { UpgradeDialog } from './UpgradeDialog';

/// 授权宿主：全局挂一次，负责
/// ① 启动时拉取授权状态；
/// ② 窗口重新聚焦时再拉一次（Store 弹窗是系统窗口，回来的瞬间要刷新）；
/// ③ 监听后端 license-changed（Store 同步自动解锁时即时刷新）；
/// ④ 渲染唯一一份 Sight Folio Pro 升级弹窗。
/// 放在 AppLayout 内即可覆盖主窗口与写作台独立窗口。
export function LicenseHost() {
  const initialize = useLicenseStore((s) => s.initialize);
  const refresh = useLicenseStore((s) => s.refresh);
  const setExternalStatus = useLicenseStore((s) => s.setExternalStatus);
  const open = useUpgradeDialogStore((s) => s.open);
  const feature = useUpgradeDialogStore((s) => s.feature);
  const close = useUpgradeDialogStore((s) => s.close);

  useEffect(() => {
    void initialize().catch(() => {
      /* initialize 内部已吞错，这里只兜底防止未处理 rejection */
    });
    let cancelled = false;
    let unlistenEvent: (() => void) | null = null;
    let unlistenFocus: (() => void) | null = null;

    // Store 后台同步 / 内部状态变化时会 emit。
    listen<LicenseStatus>('license-changed', (event) => {
      if (cancelled) return;
      setExternalStatus(event.payload);
      if (event.payload.isPro) close();
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlistenEvent = fn;
      })
      .catch(() => {
        // 非 Tauri 环境无需监听。
      });

    // 从 Microsoft Store 弹窗切回应用时，Tauri 的 focus 事件比浏览器 focus 可靠。
    (async () => {
      try {
        const win = getCurrentWindow();
        const unlisten = await win.onFocusChanged(({ payload: focused }) => {
          if (!focused || cancelled) return;
          void refresh()
            .then(() => {
              // 聚焦刷新时发现已解锁，弹窗也一并收掉。
              if (useLicenseStore.getState().status?.isPro) close();
            })
            .catch(() => {
              /* refresh 内部已吞错 */
            });
        });
        if (cancelled) unlisten();
        else unlistenFocus = unlisten;
      } catch {
        // 非 Tauri 环境无需监听。
      }
    })();

    // 每天拉一次授权状态：跨天「试用 → 过期」自动收紧，badge 也会随重算刷新。
    const DAILY_REFRESH_MS = 24 * 60 * 60 * 1000;
    const dailyTimer = window.setInterval(() => {
      void refresh()
        .then(() => {
          if (useLicenseStore.getState().status?.isPro) close();
        })
        .catch(() => {
          /* refresh 内部已吞错 */
        });
    }, DAILY_REFRESH_MS);

    return () => {
      cancelled = true;
      unlistenEvent?.();
      unlistenFocus?.();
      window.clearInterval(dailyTimer);
    };
  }, [initialize, refresh, setExternalStatus, close]);

  return <UpgradeDialog open={open} onClose={close} feature={feature} />;
}
