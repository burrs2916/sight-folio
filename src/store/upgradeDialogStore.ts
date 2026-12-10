// Advance 升级弹窗的开合状态（全局单例）。
// 各高级功能入口只调 openUpgrade(feature)，弹窗本体由 App 顶层挂载一次。
import { create } from 'zustand';
import type { ProFeature } from '../services/licensing';

interface UpgradeDialogState {
  open: boolean;
  feature: ProFeature | null;
  openUpgrade: (feature?: ProFeature | null) => void;
  close: () => void;
}

export const useUpgradeDialogStore = create<UpgradeDialogState>((set) => ({
  open: false,
  feature: null,
  openUpgrade: (feature = null) => set({ open: true, feature }),
  close: () => set({ open: false, feature: null }),
}));

/** 非组件环境（hook / 回调）触发升级弹窗。 */
export function openUpgrade(feature?: ProFeature | null): void {
  useUpgradeDialogStore.getState().openUpgrade(feature);
}
