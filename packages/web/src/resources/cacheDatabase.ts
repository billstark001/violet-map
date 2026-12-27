import { openDB, type DBSchema, type IDBPDatabase } from 'idb';

/** One connection per disposable cache. A blocked upgrade bypasses storage until
 * other tabs close. Late opens recover without accumulating queued requests. */
export function cacheDatabase<Schema extends DBSchema>(
  name: string,
  version: number,
  upgrade: (db: IDBPDatabase<Schema>) => void,
) {
  let connection: Promise<IDBPDatabase<Schema>> | undefined;
  return {
    get started() {
      return !!connection;
    },
    open() {
      if (connection) return connection;
      let rejected!: (error: Error) => void;
      const blocked = new Promise<never>((_, reject) => {
        rejected = reject;
      });
      const invalidate = () => {
        if (connection === pending || connection === opening) connection = undefined;
      };
      const opening = openDB<Schema>(name, version, {
        upgrade,
        blocked() {
          rejected(new Error(name + ' upgrade is blocked by another page'));
        },
        blocking(_current, _next, event) {
          (event.target as IDBDatabase).close();
          invalidate();
        },
        terminated: invalidate,
      });
      const pending = Promise.race([opening, blocked]);
      connection = pending;
      void opening.then(() => {
        if (connection === pending) connection = opening;
      }, invalidate);
      return pending;
    },
  };
}

export function deadline<T>(promise: Promise<T>, ms: number, abort?: () => void): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      abort?.();
      reject(new Error('cache operation timed out'));
    }, ms);
    promise.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

export function transaction<T>(
  tx: { done: Promise<unknown>; abort(): void },
  operation: () => Promise<T>,
  ms = 1000,
): Promise<T> {
  // Observe both requests and transaction completion, including when a
  // deadline aborts them. Neither rejection may escape this optional cache.
  const abort = () => {
    try {
      tx.abort();
    } catch {
      /* completed */
    }
  };
  const result = Promise.resolve()
    .then(operation)
    .catch((error) => {
      // A synchronous failure (for example a clone error) must not commit
      // earlier requests from a multi-store operation.
      abort();
      throw error;
    });
  return deadline(
    Promise.all([result, tx.done]).then(([value]) => value),
    ms,
    abort,
  );
}
