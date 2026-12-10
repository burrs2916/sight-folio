import Box from '@mui/material/Box';
import Button from '@mui/material/Button';
import LockOutlinedIcon from '@mui/icons-material/LockOutlined';
import { t } from '../../i18n';
import type { ProFeature } from '../../services/licensing';

export interface LockedFeatureProps {
  feature: ProFeature;
  onUpgrade: () => void;
  /** 紧凑模式：用于按钮占位，避免撑破工具栏布局。 */
  compact?: boolean;
}

/// 高级功能锁定态：一行提示 + 解锁按钮。作为 FeatureGate 的 fallback 使用。
export function LockedFeature({ feature, onUpgrade, compact }: LockedFeatureProps) {
  const featureKey = `license.feature_${feature}`;
  return (
    <Box
      sx={{
        display: 'flex',
        alignItems: 'center',
        gap: 1,
        px: compact ? 0.5 : 1.5,
        py: compact ? 0.25 : 1,
      }}
    >
      <LockOutlinedIcon fontSize="small" color="disabled" />
      {!compact && <span>{t(featureKey)}</span>}
      <Button size="small" variant="outlined" onClick={onUpgrade}>
        {t('license.upgradeButton')}
      </Button>
    </Box>
  );
}
