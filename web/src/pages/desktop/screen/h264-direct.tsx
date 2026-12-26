import { useEffect, useRef } from 'react';
import clsx from 'clsx';
import { useAtomValue } from 'jotai';

import * as api from '@/api/stream.ts';
import { whenSilent } from '@/lib/reconnect.ts';
import { getVideoTransformStyle, isQuarterTurn } from '@/lib/video-transform.ts';
import { mouseStyleAtom } from '@/jotai/mouse';
import { videoParametersAtom } from '@/jotai/screen.ts';
import { PictureProps } from '@/hooks/useReconnect.ts';

import DirectWorker from './direct.worker.ts?worker';

export const H264Direct = ({ connection, onLost, onShown }: PictureProps) => {
  const videoParameters = useAtomValue(videoParametersAtom);
  const mouseStyle = useAtomValue(mouseStyleAtom);

  const canvasRef = useRef<HTMLCanvasElement>(null);
  const workerRef = useRef<Worker | null>(null);

  useEffect(() => {
    if (!canvasRef.current) {
      return;
    }

    const worker = new DirectWorker();
    workerRef.current = worker;

    const offscreen = canvasRef.current.transferControlToOffscreen();
    worker.postMessage({ type: 'init_h264', canvas: offscreen }, [offscreen]);

    return () => {
      worker.terminate();
    };
  }, []);

  useEffect(() => {
    const worker = workerRef.current;
    if (!worker) {
      return;
    }

    const ws = api.directH264();
    ws.binaryType = 'arraybuffer';
    ws.onopen = onShown;
    const { heard, stop } = whenSilent(onLost);

    ws.onmessage = (event) => {
      heard();
      try {
        worker.postMessage({ type: 'ws_message', data: event.data }, [event.data]);
      } catch (error) {
        console.error('Error processing WebSocket message:', error);
      }
    };

    ws.onerror = () => {
      worker.postMessage({ type: 'error' });
    };

    ws.onclose = () => {
      worker.postMessage({ type: 'close' });
      onLost();
    };

    // The decoder failed. It needs a key frame, which only a new connection asks for.
    worker.onmessage = () => {
      ws.close();
    };

    return () => {
      stop();
      ws.onmessage = () => {};
      ws.onclose = () => {};
      ws.close();
      worker.postMessage({ type: 'close' });
    };
  }, [connection, onLost, onShown]);

  return (
    <div
      className={clsx(
        'flex h-screen w-screen justify-center',
        isQuarterTurn(videoParameters.rotation) ? 'items-center' : 'items-start xl:items-center'
      )}
    >
      <canvas
        id="screen"
        ref={canvasRef}
        className={clsx(
          'block min-h-[50vh] min-w-[50vw] max-w-full select-none object-contain',
          mouseStyle
        )}
        style={getVideoTransformStyle(videoParameters.scale, videoParameters.rotation)}
      ></canvas>
    </div>
  );
};
