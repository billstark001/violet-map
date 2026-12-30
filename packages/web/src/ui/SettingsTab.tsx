import { useEffect, useState } from 'preact/hooks';
import { SCHEDULER_PRESETS } from '../scheduling/profiles';
import { FRAME_RATES, RENDER_SCALES } from '../render/framePacing';
import { mobileDefaults } from '../state/settings';
import i18n, { language, languageOptions, t } from '../i18n';
import { clearDebugLog } from '../logger';
import { clearMeshCache } from '../resources/meshCache';
import { resourceCache } from '../resources/resourceCache';
import { serviceCapabilities } from '../runtime';
import { cacheStats, diagnosticProvider, refreshCacheStats, settings, mobileViewer } from '../state/viewer';
import { browserStorage } from '../browserStorage';
import {
  diagnosticToken,
  downloadDiagnosticSnapshot,
  setDiagnosticToken,
  uploadDiagnostics,
  uploadMessage,
  uploadStatus,
} from '../state/diagnostics';
import { formatBytes } from '../format';
import { FieldGroup, SelectField, ToggleField } from './fields';
import controls from './controls.module.css';
import styles from './SettingsTab.module.css';

function DiagnosticActions() {
  const enabled = serviceCapabilities().diagnostics;
  const available = diagnosticProvider.value !== null;
  const status = uploadStatus.value;
  return (
    <FieldGroup>
      <div>
        <strong className={controls.text}>{t('diagnosticSnapshot')}</strong>
        <p className={styles.hint}>{t('diagnosticSnapshotHint')}</p>
      </div>
      <div className={styles.actions}>
        <button
          className={controls.button}
          type="button"
          data-variant="soft"
          onClick={downloadDiagnosticSnapshot}
          disabled={!available}
        >
          {t('downloadDiagnosticSnapshot')}
        </button>
        {enabled && (
          <button
            className={controls.button}
            type="button"
            data-variant="soft"
            onClick={() => {
              void uploadDiagnostics();
            }}
            disabled={!available || !diagnosticToken.value.trim() || status === 'uploading'}
          >
            {t(status === 'uploading' ? 'uploadingDiagnosticSnapshot' : 'uploadDiagnosticSnapshot')}
          </button>
        )}
      </div>
      {enabled && (
        <label className={styles.token} htmlFor="diagnostic-server-token">
          {t('diagnosticServerToken')}
          <input
            id="diagnostic-server-token"
            className={controls.input}
            type="password"
            autoComplete="off"
            value={diagnosticToken.value}
            placeholder={t('diagnosticServerTokenHint')}
            onInput={(event) => setDiagnosticToken(event.currentTarget.value)}
          />
        </label>
      )}
      {status !== 'idle' && status !== 'uploading' && (
        <p role="status" className={styles.message} data-color={status === 'uploaded' ? 'green' : 'red'}>
          {status === 'uploaded'
            ? t('diagnosticUploaded', { id: uploadMessage.value })
            : t('diagnosticUploadFailed', { message: uploadMessage.value })}
        </p>
      )}
    </FieldGroup>
  );
}

function ResourceCacheActions() {
  const enabled = settings.state.value.resourceCacheEnabled;
  const [usage, setUsage] = useState<{ entries: number; bytes: number } | null>();
  const [clearing, setClearing] = useState(false);
  useEffect(() => {
    if (!enabled || clearing) return;
    let active = true;
    const refresh = async () => {
      const stats = await resourceCache.stats().catch(() => null);
      if (active) setUsage(stats);
    };
    void refresh();
    const timer = setInterval(refresh, 5000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [enabled, clearing]);
  const clear = async () => {
    setClearing(true);
    try {
      await resourceCache.clear();
      setUsage({ entries: 0, bytes: 0 });
    } catch {
      setUsage(null);
    } finally {
      setClearing(false);
    }
  };
  return (
    <FieldGroup>
      <ToggleField
        id="resource-cache-toggle"
        label={t('resourceCache')}
        checked={enabled}
        onChange={(resourceCacheEnabled) => settings.update({ resourceCacheEnabled })}
      />
      <p className={styles.hint}>{t('resourceCacheHint')}</p>
      <div className={styles.actions} role="status">
        {usage === null && <span className={styles.hint}>{t('cacheUnavailable')}</span>}
        {usage && (
          <>
            <span className={controls.badge} data-color="blue">
              {t('cacheEntries', { value: usage.entries })}
            </span>
            <span className={controls.badge} data-color="green">
              {formatBytes(usage.bytes)}
            </span>
          </>
        )}
      </div>
      <div>
        <button
          className={controls.button}
          type="button"
          data-variant="soft"
          data-color="red"
          disabled={clearing}
          onClick={() => void clear()}
        >
          {t('clearResources')}
        </button>
      </div>
    </FieldGroup>
  );
}

function MeshCacheActions() {
  const enabled = settings.state.value.idbCacheEnabled;
  const value = cacheStats.value;
  return (
    <FieldGroup>
      <strong className={controls.text}>{t('meshCache')}</strong>
      <div className={styles.actions}>
        <span className={controls.badge} data-color="blue">
          {t('cacheEntries', { value: value.entries })}
        </span>
        <span className={controls.badge} data-color="green">
          {t('cacheSize', { value: formatBytes(value.bytes) })}
        </span>
      </div>
      <div className={styles.actions}>
        <button
          className={controls.button}
          data-variant="soft"
          type="button"
          disabled={!enabled}
          onClick={() => {
            void refreshCacheStats();
          }}
        >
          {t('refreshCache')}
        </button>
        <button
          className={controls.button}
          data-variant="soft"
          data-color="red"
          type="button"
          onClick={() => {
            void clearMeshCache().then(refreshCacheStats).catch(console.error);
          }}
        >
          {t('clearCache')}
        </button>
      </div>
    </FieldGroup>
  );
}

export function SettingsTab() {
  const value = settings.state.value;
  return (
    <FieldGroup>
      <SelectField
        id="language-select"
        label={t('language')}
        value={language.value}
        options={languageOptions}
        onChange={(next) => {
          void i18n.changeLanguage(next);
          try {
            browserStorage('localStorage')?.setItem('violet-map:language', next);
          } catch {
            /* restricted storage */
          }
        }}
      />
      <SelectField
        id="diagnostic-detail"
        label={t('diagnostics')}
        value={value.diagnosticDetail}
        options={(['off', 'simple', 'standard', 'detailed'] as const).map((detail) => ({
          value: detail,
          label: t(
            {
              off: 'diagnosticsOff',
              simple: 'diagnosticsSimple',
              standard: 'diagnosticsStandard',
              detailed: 'diagnosticsDetailed',
            }[detail],
          ),
        }))}
        onChange={(diagnosticDetail) => settings.update({ diagnosticDetail })}
      />
      <SelectField
        id="scheduler-preset"
        label={t('schedulerPreset')}
        value={value.schedulerPreset}
        options={SCHEDULER_PRESETS.map((preset) => ({
          value: preset,
          label: t(`schedulerPreset_${preset}`),
        }))}
        onChange={(schedulerPreset) => settings.update({ schedulerPreset })}
      />
      <SelectField
        id="render-scale"
        label={t('renderScale')}
        value={value.renderScale}
        options={RENDER_SCALES.map((scale) => ({
          value: scale,
          label: scale === 'auto' ? t('autoScale') : scale + '×',
        }))}
        onChange={(renderScale) => settings.update({ renderScale })}
      />
      <SelectField
        id="frame-rate"
        label={t('frameRate')}
        value={value.frameRate}
        options={FRAME_RATES.map((rate) => ({
          value: rate,
          label: rate === 'native' ? t('screenRate') : rate + ' FPS',
        }))}
        onChange={(frameRate) => settings.update({ frameRate })}
      />
      <ToggleField
        id="idle-throttle"
        label={t('idleThrottle')}
        checked={value.idleThrottle}
        onChange={(idleThrottle) => settings.update({ idleThrottle })}
      />
      {mobileViewer && (
        <div className={styles.actions}>
          <button type="button" className={controls.button} onClick={() => settings.update(mobileDefaults)}>
            {t('mobileDefaults')}
          </button>
        </div>
      )}
      <ToggleField
        id="debug-logging-toggle"
        label={t('debugLogging')}
        checked={value.debugLoggingEnabled}
        onChange={(debugLoggingEnabled) => settings.update({ debugLoggingEnabled })}
      />
      <div>
        <button className={controls.button} data-variant="soft" type="button" onClick={clearDebugLog}>
          {t('clearDebugLog')}
        </button>
      </div>
      <DiagnosticActions />
      <ResourceCacheActions />
      <ToggleField
        id="idb-cache-toggle"
        label={t('idbCache')}
        checked={value.idbCacheEnabled}
        onChange={(idbCacheEnabled) => settings.update({ idbCacheEnabled })}
      />
      <MeshCacheActions />
    </FieldGroup>
  );
}
