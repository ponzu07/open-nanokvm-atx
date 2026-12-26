import clsx from 'clsx';
import { useAtomValue } from 'jotai';
import { SmartphoneIcon } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { isMobileInputOpenAtom } from '@/jotai/keyboard.ts';

import { closeMobileInput, openMobileInput } from '../../mobile-input/control.ts';

// Shown only on touch screens, where there is no physical keyboard to type with
const hasTouchScreen =
  navigator.maxTouchPoints > 0 || window.matchMedia('(any-pointer: coarse)').matches;

export const MobileKeyboard = () => {
  const { t } = useTranslation();
  const isOpen = useAtomValue(isMobileInputOpenAtom);

  if (!hasTouchScreen) {
    return null;
  }

  return (
    // A plain title instead of a tooltip, which would stay on screen after a tap
    <div
      className={clsx(
        'flex h-[30px] w-[30px] cursor-pointer items-center justify-center rounded hover:bg-neutral-700/80 hover:text-white',
        isOpen ? 'bg-blue-600 text-white' : 'text-neutral-300'
      )}
      role="button"
      title={t('keyboard.mobile.open')}
      aria-label={t('keyboard.mobile.open')}
      aria-pressed={isOpen}
      // Keep the focus where it is, so a tap while open closes the keyboard instead of reopening it
      onMouseDown={(e) => e.preventDefault()}
      onClick={isOpen ? closeMobileInput : openMobileInput}
    >
      <SmartphoneIcon size={18} />
    </div>
  );
};
