import {
  Box,
  Button,
  CircularProgress,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControl,
  FormControlLabel,
  FormLabel,
  Radio,
  RadioGroup,
  Typography,
} from '@mui/material';
import LockRoundedIcon from '@mui/icons-material/LockRounded';
import type { AiAnalysisPreset } from '../../ai/contextTypes';
import { pickLang, t } from '../../i18n';
import type { AiAgent } from '../../services/agent';
import { uiFontSize } from '../../theme/appearanceScales';

export interface AiReviewDialogProps {
  open: boolean;
  onClose: () => void;
  presetKey: string;
  onPresetChange: (key: string) => void;
  writingPresets: AiAnalysisPreset[];
  agentId: string;
  onAgentChange: (id: string) => void;
  agents: AiAgent[];
  /** 无 Agent 时跳转设置页 */
  onGoSettings: () => void;
  /** 发射 AI 审视 */
  onLaunch: () => void;
  launching: boolean;
  /** 是否有当前书（决定「查看历史审阅」可用性） */
  bookAvailable: boolean;
  /** 打开历史审阅结论面板 */
  onViewInsights: () => void;
  /** Sight Folio Pro 锁定态：只加视觉提示，点击仍走原 gate 弹窗。 */
  reviewLocked?: boolean;
  insightsLocked?: boolean;
}

/**
 * AI 审视对话框（P7·A-2 闭环）：预设 + Agent 均由用户选择，
 * 不发射也能随时翻看历史审阅结论。状态由 useAiActions hook 持有。
 */
export function AiReviewDialog({
  open,
  onClose,
  presetKey,
  onPresetChange,
  writingPresets,
  agentId,
  onAgentChange,
  agents,
  onGoSettings,
  onLaunch,
  launching,
  bookAvailable,
  onViewInsights,
  reviewLocked = false,
  insightsLocked = false,
}: AiReviewDialogProps) {
  return (
    <Dialog open={open} onClose={onClose} maxWidth="xs" fullWidth>
      <DialogTitle sx={{ fontSize: uiFontSize(15) }}>{t('writing.aiReview')}</DialogTitle>
      <DialogContent>
        <FormControl fullWidth sx={{ mt: 1 }}>
          <FormLabel sx={{ fontSize: uiFontSize(13) }}>{t('writing.aiPreset')}</FormLabel>
          <RadioGroup value={presetKey} onChange={(e) => onPresetChange(e.target.value)}>
            {/* 发射中锁定：与内联 AI 同一口径——本次发射用的是发起时的预设，
                中途改选只会让 UI 与实际派发的任务错位。 */}
            {writingPresets.map((p) => (
              <FormControlLabel
                key={p.key}
                value={p.key}
                control={<Radio size="small" disabled={launching} />}
                label={
                  <Box>
                    <Typography sx={{ fontSize: uiFontSize(13.5), fontWeight: 600 }}>{pickLang(p.title)}</Typography>
                    <Typography sx={{ fontSize: uiFontSize(11.5), color: 'text.secondary' }}>
                      {pickLang(p.description)}
                    </Typography>
                  </Box>
                }
              />
            ))}
          </RadioGroup>
        </FormControl>
        <FormControl fullWidth sx={{ mt: 1.5 }}>
          <FormLabel sx={{ fontSize: uiFontSize(13) }}>{t('writing.aiAgent')}</FormLabel>
          {agents.length === 0 ? (
            <Box sx={{ display: 'flex', flexDirection: 'column', gap: 1, mt: 1 }}>
              <Typography sx={{ fontSize: uiFontSize(12.5), color: 'text.secondary' }}>
                {t('writing.aiNoAgent')}
              </Typography>
              <Button size="small" variant="outlined" onClick={onGoSettings}>
                {t('writing.aiGoConfigure')}
              </Button>
            </Box>
          ) : (
            <RadioGroup value={agentId} onChange={(e) => onAgentChange(e.target.value)}>
              {agents.map((agent: AiAgent) => (
                <FormControlLabel
                  key={agent.id}
                  value={agent.id}
                  control={<Radio size="small" disabled={launching} />}
                  label={<Typography sx={{ fontSize: uiFontSize(13.5) }}>{agent.name}</Typography>}
                />
              ))}
            </RadioGroup>
          )}
        </FormControl>
      </DialogContent>
      <DialogActions>
        <Button size="small" onClick={onClose}>
          {t('nav.cancel')}
        </Button>
        {/* A-2 闭环：不发射也能随时翻看历史审阅结论 */}
        <Button
          size="small"
          disabled={!bookAvailable}
          onClick={onViewInsights}
          title={insightsLocked ? t('license.proOnly') : undefined}
          startIcon={insightsLocked ? <LockRoundedIcon sx={{ fontSize: uiFontSize(14) }} /> : undefined}
        >
          {t('writing.insightView')}
        </Button>
        <Button
          size="small"
          variant="contained"
          disabled={!presetKey || !agentId || launching || agents.length === 0}
          onClick={() => void onLaunch()}
          title={reviewLocked ? t('license.proOnly') : undefined}
          startIcon={
            launching ? <CircularProgress size={14} /> : reviewLocked ? <LockRoundedIcon sx={{ fontSize: uiFontSize(14) }} /> : undefined
          }
        >
          {t('writing.aiLaunch')}
        </Button>
      </DialogActions>
    </Dialog>
  );
}
