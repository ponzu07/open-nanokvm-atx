import { useEffect } from 'react';
import { Image } from 'antd';
import clsx from 'clsx';
import { useAtomValue } from 'jotai';

import MonitorXIcon from '@/assets/images/monitor-x.svg';
import { getBaseUrl } from '@/lib/service.ts';
import { getScreenElement, getVideoTransformStyle, isQuarterTurn } from '@/lib/video-transform.ts';
import { mouseStyleAtom } from '@/jotai/mouse.ts';
import { videoParametersAtom } from '@/jotai/screen.ts';
import { PictureProps } from '@/hooks/useReconnect.ts';

export const Mjpeg = ({ connection, onLost, onShown }: PictureProps) => {
  const videoParameters = useAtomValue(videoParametersAtom);
  const mouseStyle = useAtomValue(mouseStyleAtom);

  const src = `${getBaseUrl('http')}/api/stream/mjpeg?${connection}`;

  // There is no event for a stream that ends. Chromium and Safari then have a broken image, and Firefox lists the
  // request as finished. If the stream did not start, the image is the fallback.
  useEffect(() => {
    onShown();
    const timer = setInterval(() => {
      const image = getScreenElement() as HTMLImageElement;
      const isBroken = image.complete && image.naturalWidth === 0;
      const requests = performance.getEntriesByName(src) as PerformanceResourceTiming[];
      const isFinished = requests.some(({ responseEnd }) => responseEnd > 0);
      performance.clearResourceTimings(); // the list takes no more than 250

      if (isBroken || isFinished || image.src !== src) {
        onLost();
      }
    }, 1000);
    return () => clearInterval(timer);
  }, [src, onLost, onShown]);

  return (
    <div
      className={clsx(
        'flex h-screen w-screen justify-center',
        isQuarterTurn(videoParameters.rotation) ? 'items-center' : 'items-start xl:items-center'
      )}
    >
      <Image
        id="screen"
        className={clsx(
          'block max-h-screen min-h-[50vh] min-w-[50vw] select-none object-contain',
          mouseStyle
        )}
        style={getVideoTransformStyle(videoParameters.scale, videoParameters.rotation)}
        src={src}
        fallback={MonitorXIcon}
        preview={false}
      />
    </div>
  );
};
