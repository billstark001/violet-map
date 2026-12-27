const byId = (id) => document.getElementById(id);

const canvas = byId('canvas');
const command = byId('command');
const files = byId('files');
const palette = byId('palette-dialog');
const ambient = byId('ambient');
const sky = byId('sky');
const tick = byId('tick');
const number = new Intl.NumberFormat('zh-CN');

const clamp = (n, min, max) => Math.max(min, Math.min(max, n));

let viewer, frame, timer, drag, templates;
let yaw = 0,
  pitch = 0,
  zoom = 1;
let history = { undo: 0, redo: 0 };
let states = [];

function status(text, kind = 'info') {
  byId('result').textContent = text;
  byId('result').dataset.kind = kind;
}

function report(reason, error) {
  status(reason + '。' + (error.message ?? String(error)), 'error');
}

function setHistory(data) {
  history = data;
  for (const action of ['undo', 'redo']) {
    const button = byId(action);
    button.disabled = !data[action];
    button.title = button.getAttribute('aria-label') + '（' + data[action] + ' 步）';
  }
}

function busy(message) {
  document.body.dataset.state = message ? 'loading' : 'ready';
  byId('overlay').hidden = !message;
  byId('loading-title').textContent = message;
  for (const element of document.querySelectorAll('header button,main button,main input,textarea')) {
    element.disabled = Boolean(message);
  }
  if (!message) setHistory(history);
}

function draw() {
  const result = JSON.parse(viewer.draw(yaw, pitch, zoom, +ambient.value, +sky.value, +tick.value));
  byId('zoom').value = Math.round(zoom * 100) + '%';
  byId('stats').textContent = [
    '960 × 720',
    number.format(result.blocks) + ' 方块',
    number.format(result.triangles) + ' 三角形',
    number.format(result.batches) + ' 批次',
  ].join('  ·  ');
  return result;
}

function queueDraw() {
  if (frame != null) return;
  frame = requestAnimationFrame(() => {
    frame = null;
    if (document.body.dataset.state !== 'ready') return;
    try {
      draw();
    } catch (error) {
      play(false);
      report('预览失败', error);
    }
  });
}

function resetCamera() {
  yaw = pitch = 0;
  zoom = 1;
}

function orbit(dx, dy) {
  yaw = (yaw - dx) % (2 * Math.PI);
  pitch = clamp(pitch + dy, -Math.PI, Math.PI);
  queueDraw();
}

function scale(factor) {
  zoom = clamp(zoom * factor, 0.25, 8);
  queueDraw();
}

canvas.addEventListener('pointerdown', (event) => {
  if (event.button !== 0 || drag || document.body.dataset.state !== 'ready') return;
  canvas.setPointerCapture(event.pointerId);
  canvas.classList.add('dragging');
  drag = { id: event.pointerId, x: event.clientX, y: event.clientY };
});

canvas.addEventListener('pointermove', (event) => {
  if (drag?.id !== event.pointerId) return;
  orbit(
    ((event.clientX - drag.x) * 2 * Math.PI) / canvas.clientWidth,
    ((event.clientY - drag.y) * Math.PI) / canvas.clientHeight,
  );
  drag.x = event.clientX;
  drag.y = event.clientY;
});

canvas.addEventListener('lostpointercapture', (event) => {
  if (drag?.id !== event.pointerId) return;
  drag = null;
  canvas.classList.remove('dragging');
});

canvas.addEventListener(
  'wheel',
  (event) => {
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? canvas.clientHeight : 1;
    scale(Math.exp(clamp(-event.deltaY * unit * 0.0015, -0.5, 0.5)));
  },
  { passive: false },
);

byId('reset').onclick = () => {
  resetCamera();
  queueDraw();
};

byId('zoom-in').onclick = () => scale(1.2);

byId('zoom-out').onclick = () => scale(1 / 1.2);

canvas.addEventListener('keydown', (event) => {
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  switch (event.key) {
    case 'ArrowUp':
      orbit(0, 0.1);
      break;
    case 'ArrowDown':
      orbit(0, -0.1);
      break;
    case 'ArrowLeft':
      orbit(-0.1, 0);
      break;
    case 'ArrowRight':
      orbit(0.1, 0);
      break;
    case '+':
    case '=':
      scale(1.2);
      break;
    case '-':
      scale(1 / 1.2);
      break;
    case 'Home':
      byId('reset').click();
      break;
    default:
      return;
  }
  event.preventDefault();
});

function updateSlider(slider) {
  const percent = Math.round((100 * slider.valueAsNumber) / Number(slider.max)) + '%';
  byId(slider.id + '-value').value = slider === tick ? slider.value + ' tick' : percent;
  slider.style.setProperty('--progress', percent);
}

function play(enabled) {
  clearInterval(timer);
  timer = enabled
    ? setInterval(() => {
        if (document.hidden) return;
        tick.value = (tick.valueAsNumber + 1) % (Number(tick.max) + 1);
        updateSlider(tick);
        queueDraw();
      }, 50)
    : null;
  const button = byId('play');
  button.title = enabled ? '暂停动画' : '播放动画';
  button.setAttribute('aria-label', button.title);
  button.querySelector('use').setAttribute('href', enabled ? '#pause-icon' : '#play-icon');
}

function resetLighting() {
  play(false);
  for (const slider of [ambient, sky, tick]) {
    slider.value = slider.defaultValue;
    updateSlider(slider);
  }
}

byId('reset-light').onclick = () => {
  resetLighting();
  queueDraw();
};

byId('play').onclick = () => play(!timer);

for (const slider of [ambient, sky, tick]) {
  slider.oninput = () => {
    if (slider === tick) play(false);
    updateSlider(slider);
    queueDraw();
  };
}

function writeCommand(data) {
  // Keep each coordinate triple on one line.
  command.value = JSON.stringify(data, null, 2).replace(/\[\s*(-?\d+),\s*(-?\d+),\s*(-?\d+)\s*\]/g, '[$1, $2, $3]');
}

function readCommand() {
  const value = JSON.parse(command.value);
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    throw new Error('请输入一条 JSON 对象命令。');
  }
  return value;
}

function showStates() {
  const list = byId('states');
  const query = byId('filter').value.trim().toLowerCase();
  const matches = states.filter(({ index, name }) => name.toLowerCase().includes(query) || String(index) === query);
  list.replaceChildren();
  if (!matches.length) list.textContent = '没有匹配的方块。';
  let start = 0;
  function more() {
    for (const { index, name, properties } of matches.slice(start, start + 100)) {
      const button = document.createElement('button');
      const code = document.createElement('code');
      code.textContent = index;
      const props = Object.entries(properties ?? {}).map(([key, value]) => key + '=' + value);
      button.append(code, name + (props.length ? ' [' + props.join(', ') + ']' : ''));
      button.onclick = () => {
        palette.close();
        try {
          const data = readCommand();
          if (data.mode !== 'fill' && data.mode !== 'sphere') {
            status(name + ' 的编号为 ' + index + '。请在命令中指定方块编号。');
            return;
          }
          writeCommand({ ...data, state: index });
          status('已选 ' + name + '，执行命令后生效。');
          command.focus();
        } catch (error) {
          report('命令格式错误', error);
        }
      };
      list.append(button);
    }
    start += 100;
    if (start < matches.length) {
      const next = document.createElement('button');
      next.textContent = '加载更多方块';
      next.onclick = () => {
        next.remove();
        more();
      };
      list.append(next);
    }
  }
  more();
  list.scrollTop = 0;
}

function run(data) {
  try {
    const request = data ?? readCommand();
    const result = JSON.parse(viewer.command(JSON.stringify(request)));
    if (result?.states) {
      states = result.states;
      byId('filter').value = '';
      showStates();
      palette.showModal();
      byId('filter').focus();
      return;
    }
    if (result) setHistory(result);
    const action = request.mode === 'undo' ? '已撤销' : request.mode === 'redo' ? '已重做' : '已执行';
    status(result ? action + '，修改了 ' + number.format(result.changed) + ' 个方块。' : '已刷新预览。', 'success');
    queueDraw();
  } catch (error) {
    report('命令失败', error);
  }
}

byId('run').onclick = () => run();

byId('filter').oninput = showStates;

byId('close-palette').onclick = () => palette.close();

for (const mode of ['palette', 'undo', 'redo']) {
  byId(mode).onclick = () => run({ mode });
}

for (const mode of ['fill', 'sphere']) {
  byId(mode).onclick = () => {
    writeCommand(templates[mode]);
    status('可在方块表中选材，执行命令后生效。');
    command.focus();
  };
}

document.addEventListener('keydown', (event) => {
  if (!(event.ctrlKey || event.metaKey) || event.isComposing || palette.open || event.repeat) return;
  if (event.key === 'Enter') {
    event.preventDefault();
    byId('run').click();
  } else if (event.target !== command && event.key.toLowerCase() === 'z') {
    event.preventDefault();
    byId(event.shiftKey ? 'redo' : 'undo').click();
  }
});

function showScene(local) {
  resetCamera();
  resetLighting();
  setHistory({ undo: 0, redo: 0 });
  states = [];
  byId('states').replaceChildren();
  const { origin, size } = draw();
  byId('scene-title').textContent = local ? '本地快照' : '内置模型';
  byId('sample').hidden = !local;
  byId('size').textContent = size.join(' × ');
  byId('bounds').textContent = origin.map((n, i) => 'XYZ'[i] + ' ' + n + '…' + (n + size[i] - 1)).join('  ');
  const center = size.map((n, i) => origin[i] + Math.floor(n / 2));
  const radius = Math.min(4, Math.floor((Math.min(...size) - 1) / 2));
  templates = local
    ? {
        fill: { mode: 'fill', from: center.map((n) => n - radius), to: center.map((n) => n + radius), state: 0 },
        sphere: { mode: 'sphere', center, radius, state: 0 },
      }
    : {
        fill: { mode: 'fill', from: [26, 11, 61], to: [36, 21, 61], state: 'test:brick' },
        sphere: { mode: 'sphere', center: [31, 16, 57], radius: 6, state: 'test:glass' },
      };
  writeCommand(templates.fill);
  status(
    local ? '已打开快照。当前模板会清空中心区域，可在方块表中换材质。' : '编辑只保存在内存中，切换模型会清空历史。',
  );
}

byId('open').onclick = () => {
  status('请同时选择 scene.json、cells.bin 和 atlas.png。切换模型会清空当前编辑。');
  files.click();
};

files.onchange = async () => {
  const selected = [...files.files];
  files.value = '';
  if (!selected.length) return;
  const find = (name) => selected.find((file) => file.name.toLowerCase() === name);
  const scene = find('scene.json'),
    cells = find('cells.bin'),
    atlas = find('atlas.png');
  if (selected.length !== 3 || !scene || !cells || !atlas) {
    status('请同时选择 scene.json、cells.bin 和 atlas.png 三个文件。', 'error');
    return;
  }
  play(false);
  busy('正在读取本地快照');
  try {
    const [json, bytes, png] = await Promise.all([scene.text(), cells.arrayBuffer(), atlas.arrayBuffer()]);
    viewer.load(json, new Uint8Array(bytes), new Uint8Array(png));
    showScene(true);
  } catch (error) {
    report('打开快照失败', error);
  } finally {
    busy('');
  }
};

byId('sample').onclick = () => {
  try {
    viewer.sample();
    showScene(false);
  } catch (error) {
    report('载入内置模型失败', error);
  }
};

byId('capture').onclick = () => {
  try {
    // Read the current WebGPU surface before the browser composites it.
    draw();
    canvas.toBlob((blob) => {
      if (!blob) {
        status('浏览器无法编码 PNG。', 'error');
        return;
      }
      const link = document.createElement('a');
      link.href = URL.createObjectURL(blob);
      link.download = 'violet-' + Date.now() + '.png';
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 10000);
    }, 'image/png');
  } catch (error) {
    report('导出 PNG 失败', error);
  }
};

async function boot() {
  try {
    if (!navigator.gpu) throw new Error('请通过 localhost 或 HTTPS 打开页面，并使用支持 WebGPU 的浏览器。');
    const { default: init, Viewer } = await import('./generated/viewer.js');
    await init();
    viewer = await Viewer.create(canvas);
    showScene(false);
    busy('');
  } catch (error) {
    document.body.dataset.state = 'error';
    byId('loading-title').textContent = navigator.gpu ? '预览启动失败' : 'WebGPU 不可用';
    byId('loading-detail').textContent = error.message ?? String(error);
  }
}

boot();
