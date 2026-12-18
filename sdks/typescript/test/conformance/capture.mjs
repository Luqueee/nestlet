/** How long an input item's `after` text may take to show up in stdout. */
export const afterBoundMs = 10_000;

/**
 * The output of a process as it arrives, so that the feeder can wait on it.
 * @param {AsyncIterable<Uint8Array>} stream
 */
export function capture(stream) {
  /** @type {Uint8Array[]} */
  const chunks = [];
  let text = '';
  let ended = false;
  /** @type {Array<() => void>} */
  let waiting = [];
  const wake = () => {
    const list = waiting;
    waiting = [];
    for (const resolve of list) resolve();
  };
  const decoder = new TextDecoder();
  const done = (async () => {
    try {
      for await (const chunk of stream) {
        chunks.push(chunk);
        text += decoder.decode(chunk, { stream: true });
        wake();
      }
    } finally {
      ended = true;
      wake();
    }
    return Buffer.concat(chunks);
  })();
  /** Resolves once the output holds `needle`; rejects when the output ends or `boundMs` passes first. @param {string} needle */
  const waitFor = async (needle, boundMs = afterBoundMs) => {
    let timer;
    const expired = new Promise((resolve) => (timer = setTimeout(resolve, boundMs, 'timeout')));
    try {
      while (!text.includes(needle)) {
        if (ended)
          throw new Error(
            `stdout ended without ${JSON.stringify(needle)}; output so far ${JSON.stringify(text)}`,
          );
        const next = new Promise((resolve) => waiting.push(() => resolve('data')));
        if ((await Promise.race([next, expired])) === 'timeout')
          throw new Error(
            `stdout did not contain ${JSON.stringify(needle)} within ${boundMs} ms; output so far ${JSON.stringify(text)}`,
          );
      }
    } finally {
      clearTimeout(timer);
    }
  };
  return { done, waitFor };
}
