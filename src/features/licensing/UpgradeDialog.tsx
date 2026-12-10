import { useState } from 'react';
import Alert from '@mui/material/Alert';
import Box from '@mui/material/Box';
import Button from '@mui/material/Button';
import CircularProgress from '@mui/material/CircularProgress';
import Dialog from '@mui/material/Dialog';
import DialogContent from '@mui/material/DialogContent';
import DialogTitle from '@mui/material/DialogTitle';
import Stack from '@mui/material/Stack';
import Typography from '@mui/material/Typography';
import LockOutlinedIcon from '@mui/icons-material/LockOutlined';
import { t } from '../../i18n';
import { useToastStore } from '../../store/toastStore';
import { useLicenseStore } from '../../store/licenseStore';
import type { ProFeature } from '../../services/licensing';

/// 主应用在 Microsoft Store 的详情页。侧载/无 Package Identity 时给用户一条可走的购买路径。
const STORE_LISTING_URL = 'https://apps.microsoft.com/detail/9MVKZ53LWGW9';

const FEATURE_KEYS: Record<ProFeature, string> = {
  premium_export: 'license.feature_premium_export',
  insight_report: 'license.feature_insight_report',
  auto_backup: 'license.feature_auto_backup',
  deep_review: 'license.feature_deep_review',
};

interface Notice {
  text: string;
  severity: 'error' | 'info';
}

/// 结构化错误协议：后端统一返回 `sflic:<CODE>|<detail>`。
/// CODE 是稳定标识（不含语言），前端按 code 走 i18n；
/// detail 可能是中文原文，只在完全未知 code 时兜底展示，保证英文环境不漏中文。
interface ParsedLicenseError {
  code: string;
  detail: string;
}

const LICENSE_ERROR_PREFIX = 'sflic:';

function parseLicenseError(raw: string | null): ParsedLicenseError | null {
  const msg = raw ?? '';
  if (!msg.startsWith(LICENSE_ERROR_PREFIX)) return null;
  const body = msg.slice(LICENSE_ERROR_PREFIX.length);
  const sep = body.indexOf('|');
  if (sep === -1) return { code: body, detail: '' };
  return { code: body.slice(0, sep), detail: body.slice(sep + 1) };
}

/** 这类错误在应用内点一万次也不会成功，必须把用户导向商店页面。 */
function isStoreUnavailable(raw: string | null): boolean {
  const parsed = parseLicenseError(raw);
  if (parsed) {
    return parsed.code === 'no_package_identity' || parsed.code === 'not_windows_store_build';
  }
  // 兼容旧格式（无 code 前缀）的后端字符串。
  const msg = raw ?? '';
  return (
    msg.includes('不是从微软商店安装') ||
    msg.includes('仅在 Windows 微软商店版本可用') ||
    /0x80073d54/i.test(msg) ||
    /package identity/i.test(msg)
  );
}

/** 后端错误按稳定 code 映射 i18n；detail 不进已映射文案，英文环境不会漏中文。 */
function normalizeError(raw: string | null, restoring: boolean): Notice {
  const parsed = parseLicenseError(raw);
  if (parsed) {
    const { code, detail } = parsed;
    switch (code) {
      case 'user_cancelled':
        return { text: t('license.errorCancelled'), severity: 'info' };
      case 'no_package_identity':
      case 'not_windows_store_build':
        return { text: t('license.errorNoIdentity'), severity: 'info' };
      case 'network':
        return { text: t('license.errorNetwork'), severity: 'error' };
      case 'product_not_found':
        return {
          text: t(restoring ? 'license.errorNoPurchaseRecord' : 'license.errorProductNotFound'),
          severity: 'error',
        };
      case 'no_purchase_record':
        return { text: t('license.errorNoPurchaseRecord'), severity: 'error' };
      case 'ui_thread':
        return { text: t('license.errorUiThread'), severity: 'error' };
      case 'api':
        return { text: t('license.errorApi'), severity: 'error' };
      default: {
        // 完全未知的 code：detail 兜底（可能含原文），但至少带上统一前缀文案。
        const failedKey = restoring ? 'license.restoreFailed' : 'license.buyFailed';
        const msg = detail.replace(/Advance/g, 'Sight Folio Pro').trim();
        return { text: t(failedKey, { msg: msg || t('license.errorUnknown') }), severity: 'error' };
      }
    }
  }

  // 兼容旧格式（无 sflic: 前缀）的后端字符串。
  const msg = (raw ?? '').replace(/Advance/g, 'Sight Folio Pro').trim();
  const failedKey = restoring ? 'license.restoreFailed' : 'license.buyFailed';

  if (!msg) {
    return { text: t(failedKey, { msg: t('license.errorUnknown') }), severity: 'error' };
  }
  if (isStoreUnavailable(msg)) {
    return { text: t('license.errorNoIdentity'), severity: 'info' };
  }
  if (msg.includes('用户取消购买') || /cancel/i.test(msg)) {
    return { text: t('license.errorCancelled'), severity: 'info' };
  }
  if (msg.includes('网络错误') || msg.includes('无法连接微软商店') || /network/i.test(msg)) {
    return { text: t('license.errorNetwork'), severity: 'error' };
  }
  if (msg.includes('未找到') || /ProductNotFound/i.test(msg)) {
    const key = restoring ? 'license.errorNoPurchaseRecord' : 'license.errorProductNotFound';
    return { text: t(key), severity: 'error' };
  }
  if (msg.includes('UI 线程') || /UiThreadDispatch/i.test(msg)) {
    return { text: t('license.errorUiThread'), severity: 'error' };
  }
  return { text: t(failedKey, { msg }), severity: 'error' };
}

export interface UpgradeDialogProps {
  open: boolean;
  onClose: () => void;
  /** 触发升级的功能，用于在弹窗中说明来意。 */
  feature?: ProFeature | null;
}

/// Sight Folio Pro 解锁弹窗：展示高级功能清单，触发商店购买 / 恢复购买。
/// 购买成功后后端 emit license-changed，LicenseHost 由订阅回调刷新并收起弹窗。
export function UpgradeDialog({ open, onClose, feature }: UpgradeDialogProps) {
  const purchasing = useLicenseStore((s) => s.purchasing);
  const restoring = useLicenseStore((s) => s.restoring);
  const purchase = useLicenseStore((s) => s.purchase);
  const restore = useLicenseStore((s) => s.restore);
  const showToast = useToastStore((s) => s.showToast);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [storeUnavailable, setStoreUnavailable] = useState(false);
  const busy = purchasing || restoring;

  const handleClose = () => {
    setNotice(null);
    setStoreUnavailable(false);
    onClose();
  };

  const handlePurchase = async () => {
    setNotice(null);
    setStoreUnavailable(false);
    const ok = await purchase();
    if (ok) {
      // GlobalToast 过滤 success，成功反馈走 info 才能看见。
      showToast(t('license.purchaseSuccess'), 'info');
      handleClose();
      return;
    }
    const raw = useLicenseStore.getState().error;
    setStoreUnavailable(isStoreUnavailable(raw));
    setNotice(normalizeError(raw, false));
  };

  const handleRestore = async () => {
    setNotice(null);
    setStoreUnavailable(false);
    const ok = await restore();
    if (ok) {
      showToast(t('license.restoreSuccess'), 'info');
      handleClose();
      return;
    }
    const raw = useLicenseStore.getState().error;
    setStoreUnavailable(isStoreUnavailable(raw));
    setNotice(normalizeError(raw, true));
  };

  return (
    <Dialog open={open} onClose={handleClose} maxWidth="sm" fullWidth>
      <DialogTitle sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
        <LockOutlinedIcon fontSize="small" />
        {t('license.upgradeTitle')}
      </DialogTitle>
      <DialogContent dividers>
        <Stack spacing={2}>
          {feature && (
            <Typography variant="body2" color="text.secondary">
              {t('license.triggeredFeature', { feature: t(FEATURE_KEYS[feature]) })}
            </Typography>
          )}
          <Typography variant="body2" color="text.secondary">
            {t('license.upgradeDesc')}
          </Typography>
          <Box component="ul" sx={{ m: 0, pl: 2.5 }}>
            {(Object.keys(FEATURE_KEYS) as ProFeature[]).map((key) => (
              <Typography component="li" variant="body2" key={key} sx={{ mb: 0.5 }}>
                {t(FEATURE_KEYS[key])}
              </Typography>
            ))}
          </Box>

          {storeUnavailable ? (
            <Alert severity="info">{t('license.storeUnavailableHint')}</Alert>
          ) : (
            notice && (
              <Alert severity={notice.severity} onClose={() => setNotice(null)}>
                {notice.text}
              </Alert>
            )
          )}

          <Stack direction="row" spacing={1} sx={{ pt: 1, flexWrap: 'wrap', alignItems: 'center' }}>
            {storeUnavailable ? (
              <Button
                component="a"
                href={STORE_LISTING_URL}
                target="_blank"
                rel="noopener noreferrer"
                variant="contained"
              >
                {t('license.buyOnStore')}
              </Button>
            ) : (
              <Button variant="contained" onClick={handlePurchase} disabled={busy}>
                {purchasing ? (
                  <><CircularProgress size={16} sx={{ mr: 1 }} />{t('license.buying')}</>
                ) : (
                  t('license.upgradeButton')
                )}
              </Button>
            )}
            <Box sx={{ flexGrow: 1 }} />
            <Button variant="outlined" onClick={handleRestore} disabled={busy}>
              {restoring ? (
                <><CircularProgress size={14} sx={{ mr: 1 }} />{t('license.restoring')}</>
              ) : (
                t('license.restoreButton')
              )}
            </Button>
            <Button onClick={handleClose} disabled={busy}>
              {t('nav.cancel')}
            </Button>
          </Stack>

          {/* 正常态也给商店入口（web-craft 同款）：不点购买也能先看商店页。 */}
          {!storeUnavailable && (
            <Button
              component="a"
              href={STORE_LISTING_URL}
              target="_blank"
              rel="noopener noreferrer"
              sx={{ alignSelf: 'center', textTransform: 'none' }}
            >
              {t('license.buyOnStore')}
            </Button>
          )}
          <Typography variant="caption" color="text.secondary" sx={{ textAlign: 'center' }}>
            {t('license.disclaimer')}
          </Typography>
        </Stack>
      </DialogContent>
    </Dialog>
  );
}
