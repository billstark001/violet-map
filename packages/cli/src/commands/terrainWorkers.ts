import { availableParallelism } from 'node:os';
import { Worker } from 'node:worker_threads';

// Keep at most one region in flight per worker. Wait for worker termination before
// callers remove the staging directory, including on the first failed region.
export async function runTerrainWorkers<Job, Result>(
  module: 'terrainRegion' | 'bakeRegion',
  jobs: readonly Job[],
  workerData?: unknown,
) {
  const output: Result[] = [];
  const threads: Worker[] = [];
  let next = 0;
  const count = Math.min(8, availableParallelism(), jobs.length);
  try {
    await Promise.all(
      Array.from(
        { length: count },
        () =>
          new Promise<void>((resolve, reject) => {
            const dev = import.meta.url.endsWith('.ts');
            const url = new URL('./' + module + (dev ? '.ts' : '.js'), import.meta.url);
            const worker = new Worker(url, {
              workerData,
              execArgv: dev ? ['--conditions=development', '--import', 'tsx'] : [],
            });
            threads.push(worker);
            let index = next++;
            worker.on('error', reject);
            worker.on('exit', () => reject(new Error('terrain worker exited early')));
            worker.on('message', (result: Result) => {
              output[index] = result;
              index = next++;
              if (index >= jobs.length) resolve();
              else worker.postMessage(jobs[index]);
            });
            worker.postMessage(jobs[index]);
          }),
      ),
    );
    return output;
  } finally {
    await Promise.all(threads.map((worker) => worker.terminate()));
  }
}
