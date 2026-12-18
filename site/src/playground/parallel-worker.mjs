// One Guion VM instance per worker: runs its share of the items (see parallel.mjs) and posts the outcomes back.
import { loadModules } from './loader.mjs';
import { processItemShare, processShare } from './parallel.mjs';

const answer = async (message, post) => {
  try {
    post({ results: await (message.requests ? processItemShare : processShare)(message, loadModules) });
  } catch (error) {
    post({ error: String(error?.message ?? error) });
  }
};

if (typeof process !== 'undefined' && process.versions?.node) {
  const { parentPort } = await import('node:worker_threads');
  parentPort.on('message', (message) => answer(message, (reply) => parentPort.postMessage(reply)));
} else {
  self.onmessage = (event) => answer(event.data, (reply) => self.postMessage(reply));
}
