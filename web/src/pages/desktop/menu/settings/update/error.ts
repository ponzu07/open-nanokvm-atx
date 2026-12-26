import type { TFunction } from 'i18next';

import type { ManualUpdateInspection } from '@/api/application.ts';

// The reason comes from the server or the update tool, untranslated. So a translated text stands before it.
export function getUpdateError(t: TFunction, job: ManualUpdateInspection): string {
  if (job.step === 'reverted') {
    return t('settings.update.reverted', { version: job.version });
  }

  return `${t('settings.update.updateFailed')} ${job.error}`;
}
