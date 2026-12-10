import Button from '@mui/material/Button';
import LockOutlinedIcon from '@mui/icons-material/LockOutlined';
import { uiFontSize } from '../../theme/appearanceScales';
import { t } from '../../i18n';
import type { LicenseStatus } from '../../services/licensing';
import { useLicenseStore } from '../../store/licenseStore';
import { openUpgrade } from '../../store/upgradeDialogStore';

/// 剩余天数本地实时计算：优先用 trialExpiresAt（跨天自动减，不依赖后端重算），
/// expiresAt 缺失时回退后端启动时算好的 trialDaysRemaining。
function trialDaysLeft(status: LicenseStatus): number {
  const expires = status.trialExpiresAt ? Date.parse(status.trialExpiresAt) : NaN;
  if (Number.isFinite(expires)) {
    return Math.max(0, Math.ceil((expires - Date.now()) / 86_400_000));
  }
  return status.trialDaysRemaining;
}

/// 顶栏授权入口：试用中显示剩余天数；试用结束未购买显示常驻「解锁 Pro」。
/// 已解锁不渲染。点击统一弹升级弹窗。
export function TrialBadge() {
  const status = useLicenseStore((s) => s.status);
  if (!status || status.isPro) return null;

  const inTrial = status.isTrial;
  return (
    <Button
      size="small"
      variant={inTrial ? 'text' : 'outlined'}
      color={inTrial ? 'inherit' : 'primary'}
      startIcon={inTrial ? undefined : <LockOutlinedIcon sx={{ fontSize: uiFontSize(13) }} />}
      aria-label={t('license.navUpgrade')}
      onClick={() => openUpgrade()}
      sx={{
        fontSize: 11,
        textTransform: 'none',
        whiteSpace: 'nowrap',
        borderColor: inTrial ? 'divider' : undefined,
        borderRadius: 5,
        px: 1,
        py: 0.2,
        ml: 0.5,
      }}
    >
      {inTrial ? t('license.trialBadge', { n: trialDaysLeft(status) }) : t('license.navUpgrade')}
    </Button>
  );
}
