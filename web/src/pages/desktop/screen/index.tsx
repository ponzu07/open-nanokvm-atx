import { Spin } from 'antd';
import { useAtomValue } from 'jotai';
import { useTranslation } from 'react-i18next';

import { videoModeAtom } from '@/jotai/screen.ts';
import { PictureProps, useReconnect } from '@/hooks/useReconnect.ts';

import { H264Direct } from './h264-direct.tsx';
import { H264Webrtc } from './h264-webrtc.tsx';
import { H265Direct } from './h265-direct.tsx';
import { H265Webrtc } from './h265-webrtc.tsx';
import { Mjpeg } from './mjpeg.tsx';

export const Screen = () => {
  const { t } = useTranslation();
  const { isLost, ...props } = useReconnect();

  // A frozen picture must not look like a live one, and must not take clicks.
  return (
    <Spin size="large" tip={t('screen.connectionLost')} spinning={isLost}>
      <Picture {...props} />
    </Spin>
  );
};

const Picture = (props: PictureProps) => {
  const videoMode = useAtomValue(videoModeAtom);

  if (videoMode === 'mjpeg') {
    return <Mjpeg {...props} />;
  }

  if (videoMode === 'h264-direct') {
    return <H264Direct {...props} />;
  }

  if (videoMode === 'h265-webrtc') {
    return <H265Webrtc {...props} />;
  }

  if (videoMode === 'h265-direct') {
    return <H265Direct {...props} />;
  }

  return <H264Webrtc {...props} />;
};
