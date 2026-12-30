import type { ComponentChildren } from 'preact';
import { diagnosticCollapsed, mobileViewer, panelCollapsed, stats } from '../state/viewer';
import controls from './controls.module.css';
import styles from './Panel.module.css';

function TouchToggle({ side }: { side: 'left' | 'right' }) {
  return side === 'left' ? (
    <svg
      aria-hidden="true"
      width="22"
      height="22"
      viewBox="0 0 24 24"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
    >
      <path d="M3 5h18M3 12h18M3 19h18" />
    </svg>
  ) : (
    <>
      <svg
        aria-hidden="true"
        width="18"
        height="18"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
      >
        <path d="M4 20v-6M10 20V4M16 20V9M22 20V6" />
      </svg>
      <span id="touch-position">XYZ {stats.value.pos.map((n) => n.toFixed(0)).join(' / ')}</span>
    </>
  );
}

export function Panel({
  side,
  title,
  icon,
  collapsed,
  onToggle,
  toggleLabel,
  children,
}: {
  side: 'left' | 'right';
  title: string;
  icon?: string;
  collapsed: boolean;
  onToggle(): void;
  toggleLabel: string;
  children: ComponentChildren;
}) {
  const desktopIcon = side === 'left' ? (collapsed ? '>' : '<') : collapsed ? 'i' : '×';
  const coordinates = mobileViewer && collapsed && side === 'right';
  return (
    <section
      data-panel={side}
      className={`${styles.panel} ${styles[side]} ${collapsed ? styles.collapsed : ''}`}
      aria-label={title}
    >
      <div className={styles.heading}>
        {!collapsed && (
          <strong className={styles.title}>
            {icon && <img src={icon} alt="" width="28" height="21" />}
            {title}
          </strong>
        )}
        <button
          className={`${controls.button} ${styles.collapse}`}
          data-variant="ghost"
          aria-label={toggleLabel}
          aria-describedby={coordinates ? 'touch-position' : undefined}
          aria-expanded={!collapsed}
          onClick={() => {
            if (mobileViewer && collapsed) {
              const other = side === 'left' ? diagnosticCollapsed : panelCollapsed;
              other.value = true;
            }
            onToggle();
          }}
          type="button"
        >
          {mobileViewer ? collapsed ? <TouchToggle side={side} /> : '×' : desktopIcon}
        </button>
      </div>
      <div hidden={collapsed} className={styles.body}>
        {children}
      </div>
    </section>
  );
}
