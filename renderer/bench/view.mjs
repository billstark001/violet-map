import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import sharp from 'sharp';
import { rgba } from './images.mjs';

const frames = ['first', 'view', 'patch', 'brush'];

const url = (png) => 'data:image/png;base64,' + png.toString('base64');

// Compare the same unscaled RGBA bytes as images.mjs. Decoding through a
// browser canvas can alter transparent pixels and apply color management.
async function heatmap(left, right) {
  const [a, b] = await Promise.all([rgba(left), rgba(right)]);
  const rgb = Buffer.allocUnsafe((a.length / 4) * 3);
  const colors = [
    [103, 201, 236],
    [255, 208, 120],
    [255, 102, 115],
  ];
  for (let i = 0, p = 0; i < a.length; i += 4, p += 3) {
    let error = 0;
    for (let c = 0; c < 4; c++) error = Math.max(error, Math.abs(a[i + c] - b[i + c]));
    if (error) {
      rgb.set(colors[error === 1 ? 0 : error <= 8 ? 1 : 2], p);
    } else {
      const gray = (a[i] + 2 * a[i + 1] + a[i + 2]) >> 5;
      rgb[p] = 14 + gray;
      rgb[p + 1] = 18 + gray;
      rgb[p + 2] = 29 + gray;
    }
  }
  return sharp(rgb, { raw: { width: 960, height: 720, channels: 3 } })
    .png()
    .toBuffer();
}

export async function writeViewer(left, right, out, diff) {
  const pictures = {};
  for (const frame of frames) {
    const [a, b] = [left, right].map((dir) => readFileSync(join(dir, frame + '.png')));
    pictures[frame] = [url(a), url(b), url(await heatmap(a, b))];
  }
  const data = JSON.stringify({ diff, pictures }).replaceAll('<', '\\u003c');
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, 'compare.html'), html + `<script>(${viewer})(${data})</script></body></html>\n`);
}

// Inlined verbatim into the offline file. Use textContent for all report data.
function viewer({ diff, pictures }) {
  const $ = (id) => document.getElementById(id);
  const count = (n) => n.toLocaleString('zh-CN');
  const label = (r) => (/(^|-)js(-|$)/.test(r.label) ? 'JS' : /(^|-)native(-|$)/.test(r.label) ? 'Rust' : r.label);
  const sides = [diff.left, diff.right];
  const labels = sides.map(label);
  $('geometry').textContent = count(diff.left.blocks) + ' 方块　' + count(diff.left.triangles) + ' 三角形';
  for (const [i, r] of sides.entries()) {
    $('side' + i).textContent = $('tag' + i).textContent = labels[i];
    $('device' + i).textContent = labels[i] + ' · ' + (r.backend || 'WebGL 2') + '　' + r.gpu;
  }
  function select(id, value) {
    for (const button of $(id).children) button.setAttribute('aria-pressed', String(button.value === value));
  }
  function show(frame) {
    select('frames', frame);
    pictures[frame].forEach((src, i) => {
      $('img' + i).src = src;
    });
    const e = diff.errors[frame];
    $('percent').textContent = ((100 * e.changed) / e.pixels).toFixed(4) + '%';
    $('changed').textContent = count(e.changed) + ' / ' + count(e.pixels);
    $('above').textContent = count(e.over8);
    $('max').textContent = e.max;
    $('mae').textContent = e.mae.toFixed(5);
    $('rmse').textContent = e.rmse.toFixed(5);
    const iou = diff.edits?.[frame]?.iou;
    $('edit').hidden = iou == null;
    if (iou != null) $('iou').textContent = (iou * 100).toFixed(2) + '%';
    const cold = frame === 'first';
    const time = diff.timings?.[cold ? 'cold' : frame];
    $('timings').hidden = !time;
    $('smoke').hidden = !!time;
    if (!time) return;
    const values = [time.left[0], time.right[0]];
    values.forEach((value, i) => {
      $('time' + i).textContent = labels[i] + '　' + value.toFixed(2) + ' ms';
      $('bar' + i).style.width = (100 * value) / Math.max(...values, 0.001) + '%';
    });
    $('sample').textContent =
      (cold ? '冷启动至首张 PNG' : '单次请求至返回 PNG') + ' · 各 ' + diff.left.samples[cold ? 0 : 1] + ' 次';
  }
  function mode(value) {
    select('modes', value);
    $('stage').dataset.mode = value;
    $('hint').hidden = value !== 'split';
    $('legend').hidden = value !== 'heat';
  }
  for (const b of $('frames').children) b.onclick = () => show(b.value);
  for (const b of $('modes').children) b.onclick = () => mode(b.value);
  $('split').oninput = () => $('stage').style.setProperty('--split', $('split').value + '%');
  $('zoom').onclick = () => $('zoom').setAttribute('aria-pressed', String($('stage').classList.toggle('actual')));
  show('first');
  mode('split');
}

const html = `<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Violet Map · 渲染对照</title>
<style>
*{box-sizing:border-box} [hidden]{display:none!important}
body{margin:0;background:#101219;color:#f0f1f8;font:14px/1.6 system-ui,"Microsoft YaHei",sans-serif;font-variant-numeric:tabular-nums}
main{width:min(1280px,95vw);margin:auto;padding:24px 0}
header,nav,section,dl div,.legend{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap}
header,nav{margin-bottom:16px}
h1,h2,p,dl,dd{margin:0} h1{font-size:20px;font-weight:650} h1 span{font-size:13px;color:#bba6ff;letter-spacing:2px;margin-right:16px}
h2{font-size:15px;margin-bottom:12px} small,p,dt{color:#a6adbf;font-size:13px}
nav>div{display:flex;gap:3px;background:#1e2230;border-radius:9px;padding:4px}
button{font:inherit;color:#b8bfd2;border:none;background:none;padding:6px 14px;border-radius:6px;cursor:pointer}
button:hover{color:white;background:#2e3345} button[aria-pressed=true]{color:white;background:#564488}
button:focus-visible,#split:focus-visible{outline:2px solid #beaafa;outline-offset:-2px}
section{align-items:start;gap:24px}article{flex:1;min-width:0}aside{width:280px}
.scroll{overflow:auto;background:#191c26;border-radius:10px}
#stage{position:relative;aspect-ratio:4/3;max-width:960px;margin:auto;--split:50%;isolation:isolate}
#stage.actual{width:960px}img{position:absolute;width:100%;height:100%;inset:0;pointer-events:none;user-select:none}
#img2,.divider,#split,.tag{display:none}
[data-mode=left] #img1,[data-mode=right] #img0,[data-mode=heat] #img0,[data-mode=heat] #img1{display:none}
[data-mode=heat] #img2{display:block;image-rendering:pixelated}
[data-mode=split] #img0{z-index:1;clip-path:inset(0 calc(100% - var(--split)) 0 0)}
[data-mode=split] :is(.divider,#split,.tag){display:block;position:absolute;z-index:2}
.tag{top:14px;background:#10121add;border-radius:5px;padding:3px 12px;font-weight:600}
#tag0{left:14px;color:#c5b2ff} #tag1{right:14px;color:#8ce5cd}
.divider{left:var(--split);height:100%;width:2px;transform:translateX(-50%);background:white;box-shadow:0 0 4px #0008}
.divider:after{content:'‹ ›';position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);border-radius:50%;width:38px;text-align:center;background:white;color:#191c26;box-shadow:0 2px 12px #0005;font:700 21px/38px system-ui}
#split{inset:0;width:100%;height:100%;opacity:0;margin:0;cursor:ew-resize;touch-action:none}
#stage:focus-within .divider:after{outline:3px solid #7851d2}
.foot{display:flex;align-items:center;gap:12px;min-height:50px}.foot button{background:#252939;white-space:nowrap}
.foot button[aria-pressed=true]{background:#564488}
.legend{justify-content:start;font-size:13px;color:#bbc2d1}.legend b:before{content:'';display:inline-block;width:10px;height:10px;background:currentColor;border-radius:2px;margin-right:6px}
aside>div{padding:18px 0;border-top:1px solid #35394a}aside>div:first-child{padding-top:0;border:0}
strong{display:block;font-size:32px;line-height:1.25;font-weight:600}dl{margin-top:12px}dl div{margin:7px 0}dd{font-weight:550}
#timings b{font-weight:550}i{display:block;border-radius:3px;height:6px;margin:6px 0 12px;background:#282d3c}
i span{display:block;height:100%;border-radius:inherit;background:#b69bff}#bar1{background:#72dbc0}
#device0,#device1{overflow-wrap:anywhere;margin-top:10px;font-size:12px}
@media(max-width:870px){main{padding:14px 0}section{display:block}aside{display:grid;grid-template-columns:1fr 1fr;gap:14px;width:auto}aside>div{padding:0;border:none}aside>div:last-child{grid-column:1/-1}button{padding:5px 10px}}
@media(max-width:500px){aside{display:block}aside>div{margin:16px 0}.legend{gap:7px}}
</style></head><body><main>
<header><h1><span>VIOLET MAP</span>渲染对照</h1><small id="geometry"></small></header>
<nav aria-label="对照设置">
<div id="frames" role="group" aria-label="帧"><button value="first">首帧</button><button value="view">转动视角</button><button value="patch">单格编辑</button><button value="brush">画笔编辑</button></div>
<div id="modes" role="group" aria-label="显示方式"><button value="split">滑杆</button><button value="left" id="side0"></button><button value="right" id="side1"></button><button value="heat">差异热图</button></div>
</nav>
<section><article>
<div class="scroll"><div id="stage">
<img id="img1" alt="右侧原图"><img id="img0" alt="左侧原图"><img id="img2" alt="逐像素差异热图">
<span id="tag0" class="tag"></span><span id="tag1" class="tag"></span><div class="divider"></div>
<input id="split" type="range" aria-label="左右画面分界" min="0" max="100" value="50" step="0.1">
</div></div>
<div class="foot"><button id="zoom" aria-pressed="false" title="切换原始尺寸">1:1</button>
<small id="hint">左右拖动分界线，或用方向键微调</small>
<div id="legend" class="legend">最大通道差<b style="color:#67c9ec">1</b><b style="color:#ffd078">2–8</b><b style="color:#ff6673">9–255</b></div></div>
</article>
<aside aria-live="polite">
<div><h2>像素差异</h2><strong id="percent"></strong><p id="changed"></p>
<dl><div><dt>最大通道差</dt><dd id="max"></dd></div><div><dt>通道差大于 8 的像素</dt><dd id="above"></dd></div>
<div><dt>平均绝对误差</dt><dd id="mae"></dd></div><div><dt>均方根误差</dt><dd id="rmse"></dd></div>
<div id="edit"><dt>编辑区域交并比</dt><dd id="iou"></dd></div></dl></div>
<div id="timings"><h2>端到端耗时 · P50</h2><b id="time0"></b><i><span id="bar0"></span></i><b id="time1"></b><i><span id="bar1"></span></i><p id="sample"></p></div>
<div id="smoke"><p>本次只验证画面，未采集耗时分布。</p></div>
<div><h2>渲染设备</h2><p>960 × 720 · 8 位 RGBA</p><p id="device0"></p><p id="device1"></p></div>
</aside></section></main>`;
