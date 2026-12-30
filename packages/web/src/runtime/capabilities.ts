import type { ViewerCapabilities } from '../scheduling/resourceBudget';

const WORKER_LIMIT_STORAGE_KEY = 'violet-map:maxMeshWorkers';

// Use the primary pointer. A touchscreen on a mouse-first laptop is not a
// reason to change its renderer, panels or keyboard defaults.
export const mobileViewer =
  typeof window !== 'undefined' && !!window.matchMedia?.('(pointer: coarse) and (hover: none)').matches;

export function readViewerCapabilities(): ViewerCapabilities {
  let requestedMeshWorkers: number | null = null;
  try {
    const raw = localStorage.getItem(WORKER_LIMIT_STORAGE_KEY);
    if (raw !== null && raw.trim() !== '' && Number.isFinite(Number(raw))) requestedMeshWorkers = Number(raw);
  } catch {
    // Worker preferences are optional when browser storage is unavailable.
  }
  return {
    mobile: mobileViewer,
    hardwareConcurrency: navigator.hardwareConcurrency,
    deviceMemoryGiB: (navigator as Navigator & { deviceMemory?: number }).deviceMemory ?? null,
    requestedMeshWorkers,
  };
}
