import { useLayoutEffect, useRef } from 'preact/hooks';
import { t } from '../i18n';
import { diagnosticCollapsed, panelCollapsed, settings, setTouchKey, viewerReady } from '../state/viewer';
import { ViewModeSelect } from './ViewTab';
import { bindFlightButtons } from './touchKeys';
import styles from './TouchControls.module.css';

function FlightPad() {
  const pad = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => bindFlightButtons(pad.current!, setTouchKey), []);
  const button = (code: string, label: string, angle: number, vertical = false) => (
    <button type="button" className={styles.key} data-touch-key={code} aria-label={label}>
      <svg
        width="26"
        height="26"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-linejoin="round"
        stroke-linecap="round"
        stroke-width="2.5"
        aria-hidden="true"
      >
        <path transform={`rotate(${angle} 12 12)`} d={vertical ? 'M5 12l7-7 7 7M5 19l7-7 7 7' : 'M5 15l7-7 7 7'} />
      </svg>
    </button>
  );
  return (
    <div ref={pad}>
      <div className={styles.move}>
        {button('KeyW', t('flyForward'), 0)}
        {button('KeyA', t('flyLeft'), -90)}
        {button('KeyS', t('flyBack'), 180)}
        {button('KeyD', t('flyRight'), 90)}
      </div>
      <div className={styles.lift}>
        {button('Space', t('flyUp'), 0, true)}
        {button('ShiftLeft', t('flyDown'), 180, true)}
      </div>
    </div>
  );
}

export function TouchControls() {
  const view = settings.state.value;
  const clear = panelCollapsed.value && (view.diagnosticDetail === 'off' || diagnosticCollapsed.value);
  return (
    <>
      <div className={styles.mode}>
        <ViewModeSelect quick />
      </div>
      {clear && view.viewMode === 'perspective' && viewerReady.value && <FlightPad />}
    </>
  );
}
