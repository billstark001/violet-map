import { useState } from 'preact/hooks';
import { useComputed } from '@preact/signals';
import { t } from '../i18n';
import { settings, terrainStatus } from '../state/viewer';
import { FOG_MAX, FOG_MIN, HORIZON_MAX, ONLINE_MAX, type TerrainScope } from '../state/terrainSettings';
import { fogVisibility, type FogBand, type ResolvedTerrainView, type TerrainViewSettings } from '../view/terrainView';
import { CHUNK_SIZE_BLOCKS } from '../view/worldGeometry';
import { FieldGroup, RangeField, SelectField, ToggleField } from './fields';
import controls from './controls.module.css';
import styles from './TerrainFields.module.css';

function FogFields({
  id,
  label,
  band,
  change,
}: {
  id: 'air' | 'edge';
  label: string;
  band: FogBand;
  change: (band: FogBand) => void;
}) {
  const field = (near: boolean) => {
    const value = near ? band.near : band.far;
    const min = near ? (id === 'air' ? FOG_MIN : 0) : 1;
    const max = near ? FOG_MAX - 1 : FOG_MAX;
    return (
      <label>
        {t(near ? 'fogStart' : 'fogEnd')}
        <input
          className={controls.input}
          id={id + (near ? '-fog-near' : '-fog-far')}
          type="number"
          min={min}
          max={max}
          step={1}
          value={value}
          onKeyDown={(event) => {
            if (event.key === 'Enter') event.currentTarget.blur();
          }}
          onChange={(event) => {
            const input = event.currentTarget;
            const n = Number.isFinite(input.valueAsNumber)
              ? Math.min(max, Math.max(min, Math.round(input.valueAsNumber)))
              : value;
            input.value = String(n);
            change(
              near
                ? { ...band, near: n, far: Math.max(n + 1, band.far) }
                : { ...band, near: Math.min(n - 1, band.near), far: n },
            );
          }}
        />
      </label>
    );
  };
  return (
    <fieldset className={styles.band} aria-label={label}>
      <ToggleField
        id={id + '-fog-enabled'}
        label={label}
        checked={band.enabled}
        onChange={(enabled) => change({ ...band, enabled })}
      />
      {band.enabled && (
        <div className={styles.pair}>
          {field(true)}
          {field(false)}
        </div>
      )}
    </fieldset>
  );
}

function rounded(n: number) {
  return String(+n.toFixed(2));
}

function FogCurve({ view }: { view: ResolvedTerrainView }) {
  const { envFog, edgeFog, coverageBlocks } = view;
  const interval = (band: FogBand) =>
    band.enabled ? t('fogInterval', { start: rounded(band.near), end: rounded(band.far) }) : t('fogDisabled');
  const points = Array.from({ length: 101 }, (_, i) => {
    const visibility = fogVisibility(view, (i * coverageBlocks) / 100, 0);
    return [i, (1 - visibility) * 20].join(',');
  }).join(' ');
  return (
    <>
      <p>{t('terrainRanges', { online: view.onlineRadius, horizon: coverageBlocks / CHUNK_SIZE_BLOCKS })}</p>
      <p>
        {t(view.wet ? 'waterFog' : 'airFog')} · {interval(envFog)}
      </p>
      <p>
        {t('edgeFog')} · {interval(edgeFog)}
      </p>
      <svg role="img" viewBox="0 0 100 20" aria-label={t('fogChart')}>
        <path d="M0 10h100" stroke="#77839188" stroke-width=".3" stroke-dasharray="1 1" />
        <polyline points={points} stroke="#a1e5b5" stroke-width=".7" fill="none" />
      </svg>
      <div className={styles.axis}>
        <span>0</span>
        <span>{t('fogChart')}</span>
        <span>{rounded(coverageBlocks)}</span>
      </div>
    </>
  );
}

function TerrainStatus() {
  const [expanded, setExpanded] = useState(false);
  const view = terrainStatus.value;
  if (!view || view.topView) return null;
  const requested = settings.state.value.terrainView;
  const { visibleBlocks, coverageLimit, visibleLimit } = view;
  return (
    <div className={styles.status}>
      <strong id="terrain-visible">
        {t('visibleDistance', {
          chunks: rounded(visibleBlocks / CHUNK_SIZE_BLOCKS),
          blocks: rounded(visibleBlocks),
        })}
      </strong>
      <p data-color={visibleLimit === 'terrain' ? 'amber' : undefined}>{t('terrainLimit_' + visibleLimit)}</p>
      {view.onlineRadius < requested.onlineRadius && <p>{t('onlineCapped', { value: view.onlineRadius })}</p>}
      {['unavailable', 'online', 'budget'].includes(coverageLimit) && (
        <p>{t('terrainCoverage_' + coverageLimit, { value: view.coverageBlocks / CHUNK_SIZE_BLOCKS })}</p>
      )}
      {view.tiles && (
        <p id="terrain-ready">
          {t('terrainTiles', { ...view.tiles })}
          {view.tiles.missing > 0 && t('terrainMissingTiles', { value: view.tiles.missing })}
          {view.tiles.overBudget > 0 && t('terrainBudgetTiles', { value: view.tiles.overBudget })}
        </p>
      )}
      <details className={styles.chart} onToggle={(event) => setExpanded(event.currentTarget.open)}>
        <summary>{t('terrainDetails')}</summary>
        {expanded && <FogCurve view={view} />}
      </details>
    </div>
  );
}

export function TerrainFields() {
  const [scope, setScope] = useState<TerrainScope>('dimension');
  const { world, viewMode } = settings.state.value;
  const { device, local, url, hasSessionEdits, value } = settings.terrainControls();
  const editingDevice = scope === 'device' || !world;
  const active = editingDevice ? device : value;
  const mode = editingDevice ? 'device' : 'dimension';
  const update = (patch: Partial<TerrainViewSettings>) => settings.updateTerrain(patch, mode);
  const hasLocal = Object.keys(local).length > 0;
  const hasLink = Object.keys(url).length > 0;
  const hint = hasLocal ? 'terrainOverride' : hasLink ? 'terrainLink' : 'terrainInherited';
  const label = (key: keyof TerrainViewSettings, title: string) =>
    !editingDevice && key in url
      ? title + ' · ' + t('terrainSession')
      : !editingDevice && key in local
        ? '• ' + title
        : title;
  const top = viewMode !== 'perspective';
  // Avoid resetting an in-progress numeric edit when the camera updates its fog.
  const wet = useComputed(() => terrainStatus.value?.wet === true).value;
  return (
    <FieldGroup>
      <div className={styles.scope} role="group" aria-label={t('terrainScope')}>
        <button
          type="button"
          id="terrain-dimension"
          disabled={!world}
          aria-pressed={!editingDevice}
          onClick={() => setScope('dimension')}
        >
          {t('terrainDimension')}
        </button>
        <button type="button" id="terrain-device" aria-pressed={editingDevice} onClick={() => setScope('device')}>
          {t('terrainDevice')}
        </button>
      </div>
      <div className={styles.note}>
        <span>{t(editingDevice ? 'terrainDefaultsHint' : hint)}</span>
        <button
          id="reset-terrain"
          className={controls.button}
          data-variant="soft"
          type="button"
          disabled={!editingDevice && !hasLocal && !hasSessionEdits}
          onClick={() => settings.resetTerrain(mode)}
        >
          {t(editingDevice ? 'terrainFactory' : hasLink && !hasLocal ? 'terrainRevert' : 'terrainReset')}
        </button>
      </div>
      <RangeField
        id="view-distance"
        label={label('fullRadius', t('fullRadius', { value: active.fullRadius }))}
        value={active.fullRadius}
        min={2}
        max={32}
        onChange={(fullRadius) => update({ fullRadius })}
      />
      <RangeField
        id="online-radius"
        label={label('onlineRadius', t('onlineRadius', { value: active.onlineRadius }))}
        value={active.onlineRadius}
        min={active.fullRadius}
        max={ONLINE_MAX}
        onChange={(onlineRadius) => update({ onlineRadius })}
      />
      <p className={styles.hint}>{t('terrainRadiusHint')}</p>
      {top ? (
        <p className={styles.hint}>{t('terrainTop')}</p>
      ) : (
        <>
          <ToggleField
            id="distant-terrain"
            label={label('distantTerrain', t('distantTerrain'))}
            checked={active.distantTerrain}
            onChange={(distantTerrain) => update({ distantTerrain })}
          />
          {active.distantTerrain && (
            <RangeField
              id="horizon-radius"
              label={label('horizonRadius', t('horizonRadius', { value: active.horizonRadius }))}
              value={active.horizonRadius}
              min={2}
              max={HORIZON_MAX}
              onChange={(horizonRadius) => update({ horizonRadius })}
            />
          )}
          {wet ? (
            <p className={styles.hint}>{t('terrainWater')}</p>
          ) : (
            <>
              <SelectField
                id="fog-mode"
                label={label('fogMode', t('fogMode'))}
                options={(['vanilla', 'distant', 'custom'] as const).map((value) => ({
                  value,
                  label: t('fogMode_' + value),
                }))}
                value={active.fogMode}
                onChange={(fogMode) => update({ fogMode })}
              />
              {active.fogMode === 'custom' && (
                <>
                  <FogFields
                    id="air"
                    label={label('airFog', t('airFog'))}
                    band={active.airFog}
                    change={(airFog) => update({ airFog })}
                  />
                  <FogFields
                    id="edge"
                    label={label('edgeFog', t('edgeFog'))}
                    band={active.edgeFog}
                    change={(edgeFog) => update({ edgeFog })}
                  />
                  <p className={styles.hint}>{t('terrainCustomHint')}</p>
                </>
              )}
            </>
          )}
          <TerrainStatus />
        </>
      )}
    </FieldGroup>
  );
}
