import { useCallback, useEffect, useRef, useState } from 'react';

import { getAccount } from '@/api/auth.ts';
import { nextWait, whenVisible } from '@/lib/reconnect.ts';
import { client } from '@/lib/websocket.ts';

export interface PictureProps {
  connection: number; // goes up when the picture has to be opened again
  onLost: () => void;
  onShown: () => void; // the picture is there again
}

// Brings the picture back after its connection was lost: at once when the KVM was away and is back, otherwise
// after a wait.
export function useReconnect() {
  const [connection, setConnection] = useState(0);
  const [isLost, setIsLost] = useState(false);

  const openSinceRef = useRef(0); // 0 while it is closed
  const waitRef = useRef(0);
  const cancelRef = useRef(() => {});

  const openAfter = useCallback((wait: number) => {
    cancelRef.current = whenVisible(() => {
      if (client.isConnected) {
        setConnection((current) => current + 1);
      } else {
        openAfter(wait);
      }
    }, wait);
  }, []);

  const onLost = useCallback(() => {
    if (openSinceRef.current === 0) return;
    waitRef.current = nextWait(waitRef.current, Date.now() - openSinceRef.current);
    openSinceRef.current = 0;
    setIsLost(true);
    openAfter(waitRef.current);
  }, [openAfter]);

  const onShown = useCallback(() => setIsLost(false), []);

  useEffect(() => {
    openSinceRef.current = Date.now();
    return () => cancelRef.current();
  }, [connection]);

  useEffect(() => {
    const removeReconnectHandler = client.onReconnect(() => {
      setConnection((current) => current + 1);
    });
    const removeCloseHandler = client.onClose(() => {
      // Still connected means that the page itself closes the connection.
      if (client.isConnected) return;
      setIsLost(true); // until onReconnect. MJPEG does not notice by itself that the KVM is away
      // A restarted KVM does not know the login any more. Its answer to any request opens the login page.
      getAccount().catch(() => {});
    });
    return () => {
      removeReconnectHandler();
      removeCloseHandler();
    };
  }, []);

  return { connection, isLost, onLost, onShown };
}
