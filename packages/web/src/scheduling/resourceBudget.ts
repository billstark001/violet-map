export interface ViewerCapabilities {
  mobile?: boolean;
  hardwareConcurrency: number;
  deviceMemoryGiB: number | null;
  requestedMeshWorkers: number | null;
}

export interface ViewerResourceBudget {
  meshWorkers: number;
  workerCopies: number;
  workerBytes: number;
  topMapResidentTiles: number;
  chunkDownloadConcurrency: number;
  meshFrameBytes?: number;
  workerNeighborHoldMs?: number;
}

/** Hardware changes throughput/retention, never the requested full-detail radius. */
export function resolveViewerResourceBudget(capabilities: ViewerCapabilities): ViewerResourceBudget {
  const hardware = Number.isFinite(capabilities.hardwareConcurrency)
    ? Math.max(1, Math.floor(capabilities.hardwareConcurrency))
    : 2;
  const memory = capabilities.deviceMemoryGiB;
  const low = memory !== null && memory <= 4;
  const medium = memory !== null && memory <= 8;
  const mobile = capabilities.mobile;
  // This limit includes visible tiles. Reducing it on tall screens can
  // clip the top and bottom edges while zoomed out.
  const topMapResidentTiles = low ? 48 : medium ? 72 : 96;
  // Each Worker decodes its own copy of every resident column. On phones
  // avoid doubling this allocation while the initial disk is still pinned.
  const defaultWorkers = low || mobile ? 1 : 2;
  const requested = capabilities.requestedMeshWorkers;
  const meshWorkers = Math.max(
    1,
    Math.min(
      4,
      hardware > 2 ? hardware - 1 : 1,
      requested !== null && Number.isFinite(requested) ? Math.floor(requested) : defaultWorkers,
    ),
  );
  if (mobile) {
    const small = low || memory === null;
    return {
      meshWorkers,
      workerCopies: small ? 192 : 384,
      workerBytes: (small ? 96 : 160) * 1024 ** 2,
      topMapResidentTiles,
      chunkDownloadConcurrency: 3,
      meshFrameBytes: (small ? 1 : 2) * 1024 ** 2,
      workerNeighborHoldMs: 650,
    };
  }
  return {
    meshWorkers,
    workerCopies: low ? 256 : medium ? 512 : 768,
    workerBytes: (low ? 128 : medium ? 256 : 384) * 1024 ** 2,
    topMapResidentTiles,
    chunkDownloadConcurrency: 4,
  };
}

export function workerResidentColumnLimit(budget: ViewerResourceBudget, workers: number): number {
  if (!Number.isSafeInteger(workers) || workers < 1) throw new RangeError('resident budgeting requires live workers');
  // Each resident column is decoded by every Worker, including user overrides.
  return Math.max(1, Math.min(1400, Math.floor(budget.workerCopies / workers)));
}
