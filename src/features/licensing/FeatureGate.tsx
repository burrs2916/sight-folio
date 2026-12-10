import { type ReactNode } from 'react';
import type { ProFeature } from '../../services/licensing';
import { useLicenseStore } from '../../store/licenseStore';

interface FeatureGateProps {
  feature: ProFeature;
  /** 高级功能可用时渲染的内容。 */
  children: ReactNode;
  /** 锁定时渲染的替代内容。 */
  fallback?: ReactNode;
}

/// 按授权状态条件渲染高级功能。
/// - 已解锁 / 试用中：渲染 children。
/// - 试用结束未购买：渲染 fallback（未提供则不渲染）。
///
/// 注意：必须订阅 status 对象本身而不是 canUse 函数引用——函数引用恒定，
/// 状态变化（购买/同步解锁）时组件不会重渲染，会卡在锁定态。
/// 状态未加载时 canUse 返回 true（放行），避免首屏闪一下锁定。
export function FeatureGate({ feature, children, fallback }: FeatureGateProps) {
  const status = useLicenseStore((s) => s.status);
  const canUse = useLicenseStore((s) => s.canUse);
  void status; // 依赖订阅：status 变化触发重渲染，判断仍走 canUse。

  if (canUse(feature)) {
    return <>{children}</>;
  }
  return fallback !== undefined ? <>{fallback}</> : null;
}
