import { useCallback } from 'react';
import type { ProFeature } from '../../services/licensing';
import { useLicenseStore } from '../../store/licenseStore';
import { openUpgrade } from '../../store/upgradeDialogStore';

/// 返回一个守卫：高级功能可用时执行 action，否则弹升级对话框。
/// 用于给已存在的按钮/菜单项做最小侵入门控——业务代码只包一层 onClick。
export function useAdvanceGuard() {
  const canUse = useLicenseStore((s) => s.canUse);
  return useCallback(
    (feature: ProFeature, action: () => void) => {
      if (canUse(feature)) action();
      else openUpgrade(feature);
    },
    [canUse],
  );
}

/// 非组件环境（普通函数 / hook 内部）直接判定并弹窗。
export function guardAdvance(feature: ProFeature, action: () => void): void {
  if (useLicenseStore.getState().canUse(feature)) action();
  else openUpgrade(feature);
}
