const FIRST_WAIT = 1000;
const LONGEST_WAIT = 30 * 1000;
const LONGEST_SILENCE = 25 * 1000;

// How long to wait before the picture is opened again, from the last wait and the time the lost connection has
// lasted. The server cuts off a viewer whose network is too slow, and each attempt holds up all other viewers.
export function nextWait(lastWait: number, lasted: number): number {
  return lastWait === 0 || lasted >= LONGEST_WAIT
    ? FIRST_WAIT
    : Math.min(lastWait * 2, LONGEST_WAIT);
}

// Calls back after the wait, but not while the page is hidden: a forgotten page must not take the picture away
// from somebody who watches in another video mode. Returns a function that calls it off.
export function whenVisible(callback: () => void, wait: number): () => void {
  const check = () => {
    if (document.hidden) {
      document.addEventListener('visibilitychange', check, { once: true });
    } else {
      callback();
    }
  };
  const timer = setTimeout(check, wait);

  return () => {
    clearTimeout(timer);
    document.removeEventListener('visibilitychange', check);
  };
}

// Calls back when nothing has been heard for 25 s. The server says something at least every 10 s. Without that, a
// connection is dead, although the browser still takes it for open, for example after a change of the network.
export function whenSilent(callback: () => void) {
  let timer = setTimeout(callback, LONGEST_SILENCE);

  return {
    heard: () => {
      clearTimeout(timer);
      timer = setTimeout(callback, LONGEST_SILENCE);
    },
    stop: () => clearTimeout(timer)
  };
}
