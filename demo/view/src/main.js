// 《潮庭》的表现层：把每帧的模拟快照画成一片夜里的浅海。
// 它只读快照，不改任何模拟状态。

import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { EffectComposer } from 'three/addons/postprocessing/EffectComposer.js';
import { RenderPass } from 'three/addons/postprocessing/RenderPass.js';
import { UnrealBloomPass } from 'three/addons/postprocessing/UnrealBloomPass.js';
import { OutputPass } from 'three/addons/postprocessing/OutputPass.js';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';
import { SIDE, MODS, ready, createSim, command } from './sim.js';

const HALF = SIDE / 2;

const INK = new THREE.Color('#050d14');
const STORM_INK = new THREE.Color('#0d0a17');
// 养分按注册表里的先后取色；模组加的养分接着往后取。
const MOTE_COLORS = ['#62f5d2', '#c9e6ff', '#ffc977', '#ffe9a8', '#b48cff', '#ff8fb1', '#8fd0ff', '#d6ff8f']
  .map((hex) => new THREE.Color(hex));
const REEF_GLOW = {
  filter: new THREE.Color('#3fe8c8'),
  deflector: new THREE.Color('#7fb4ff'),
  refinery: new THREE.Color('#ffb85c'),
  shelter: new THREE.Color('#c79bff'),
  deep_filter: new THREE.Color('#5a8cff'),
};
// 模组加的礁体没有自己的模型：按它的作用借用本体的。
const SHAPE_FOR_ROLE = { Filter: 'filter', Deflect: 'deflector', Refine: 'refinery', Shelter: 'shelter' };

/** 格子坐标到场景坐标：庭园以原点为中心，铺在 XZ 平面上。 */
const toScene = (x, y, height = 0) => new THREE.Vector3(x - HALF, height, y - HALF);

const canvas = document.querySelector('#scene');
const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, preserveDrawingBuffer: true });
renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
renderer.toneMapping = THREE.ACESFilmicToneMapping;

const scene = new THREE.Scene();
scene.background = INK.clone();
scene.fog = new THREE.FogExp2(INK.getHex(), 0.014);

const camera = new THREE.PerspectiveCamera(38, 1, 0.1, 200);
camera.position.set(23, 27, 33);

const controls = new OrbitControls(camera, canvas);
controls.target.set(0, 0, 0);
controls.enableDamping = true;
controls.minDistance = 14;
controls.maxDistance = 70;
controls.maxPolarAngle = Math.PI * 0.46;

scene.add(new THREE.HemisphereLight('#3d6f8c', '#02060a', 0.9));
const moon = new THREE.DirectionalLight('#9fc8ff', 0.7);
moon.position.set(-12, 30, 8);
scene.add(moon);

// ---- 海底 ----

const seabed = new THREE.Mesh(
  new THREE.PlaneGeometry(SIDE + 14, SIDE + 14, 96, 96),
  new THREE.MeshStandardMaterial({ color: '#0b1c26', roughness: 1 }),
);
seabed.rotation.x = -Math.PI / 2;
{
  // 一点起伏，让海底不是一块平板。
  const position = seabed.geometry.attributes.position;
  for (let i = 0; i < position.count; i++) {
    const x = position.getX(i), y = position.getY(i);
    position.setZ(i, Math.sin(x * 0.45) * Math.cos(y * 0.37) * 0.16 + Math.sin(x * 1.3 + y * 0.9) * 0.05);
  }
  seabed.geometry.computeVertexNormals();
}
scene.add(seabed);

// ---- 水面 ----

const water = new THREE.Mesh(
  new THREE.PlaneGeometry(SIDE + 14, SIDE + 14),
  new THREE.ShaderMaterial({
    transparent: true,
    depthWrite: false,
    uniforms: {
      uTime: { value: 0 },
      uFlow: { value: new THREE.Vector2(1, 0) },
      uDrift: { value: new THREE.Vector2() },
      uStorm: { value: 0 },
    },
    vertexShader: /* glsl */ `
      varying vec2 vPlane;
      void main() {
        vPlane = position.xy;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }
    `,
    fragmentShader: /* glsl */ `
      uniform float uTime;
      uniform vec2 uFlow;
      uniform vec2 uDrift;
      uniform float uStorm;
      varying vec2 vPlane;

      float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
      float noise(vec2 p) {
        vec2 i = floor(p), f = fract(p);
        vec2 u = f * f * (3.0 - 2.0 * f);
        return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), u.x),
                   mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), u.x), u.y);
      }

      void main() {
        // 沿流向拉长的纹路：顺着水流的方向采样得稀，垂直方向采样得密。
        vec2 along = normalize(uFlow + vec2(1e-4));
        vec2 across = vec2(-along.y, along.x);
        vec2 p = vPlane - uDrift;
        vec2 q = vec2(dot(p, along) * 0.22, dot(p, across) * 2.6);
        float streak = noise(q) * 0.55 + noise(q * 2.7 + 7.0) * 0.45;
        float ripple = noise(p * 0.5 + uTime * 0.05);
        float lines = smoothstep(0.66 - uStorm * 0.14, 0.86, streak) * (0.35 + ripple * 0.65);

        vec3 calm = mix(vec3(0.02, 0.10, 0.14), vec3(0.10, 0.42, 0.46), lines);
        vec3 rough = mix(vec3(0.05, 0.05, 0.11), vec3(0.34, 0.33, 0.52), lines);
        float edge = smoothstep(${(HALF + 7).toFixed(1)}, ${(HALF - 1).toFixed(1)}, max(abs(vPlane.x), abs(vPlane.y)));
        gl_FragColor = vec4(mix(calm, rough, uStorm), (0.10 + lines * 0.26) * edge);
      }
    `,
  }),
);
water.rotation.x = -Math.PI / 2;
water.position.y = 1.15;
scene.add(water);

// ---- 微粒 ----

const moteCapacity = 5200;
const moteGeometry = new THREE.BufferGeometry();
moteGeometry.setAttribute('position', new THREE.BufferAttribute(new Float32Array(moteCapacity * 3), 3));
moteGeometry.setAttribute('color', new THREE.BufferAttribute(new Float32Array(moteCapacity * 3), 3));
const motes = new THREE.Points(
  moteGeometry,
  new THREE.ShaderMaterial({
    transparent: true,
    depthWrite: false,
    blending: THREE.AdditiveBlending,
    vertexColors: true,
    uniforms: { uSize: { value: 1 } },
    vertexShader: /* glsl */ `
      uniform float uSize;
      varying vec3 vColor;
      void main() {
        vColor = color;
        vec4 view = modelViewMatrix * vec4(position, 1.0);
        gl_PointSize = uSize * 110.0 / -view.z;
        gl_Position = projectionMatrix * view;
      }
    `,
    fragmentShader: /* glsl */ `
      varying vec3 vColor;
      void main() {
        float d = length(gl_PointCoord - 0.5);
        float glow = smoothstep(0.5, 0.0, d);
        gl_FragColor = vec4(vColor * glow * glow * 1.6, 1.0);
      }
    `,
  }),
);
motes.frustumCulled = false;
scene.add(motes);

// ---- 礁体 ----

const tube = (radius, height, x, z) => new THREE.CylinderGeometry(radius * 0.7, radius, height, 7).translate(x, height / 2, z);
const REEF_SHAPES = {
  // 滤礁：一丛高低不齐的管。
  filter: mergeGeometries([
    tube(0.14, 1.0, 0, 0), tube(0.11, 0.7, 0.22, 0.1), tube(0.1, 0.55, -0.2, 0.14),
    tube(0.09, 0.8, 0.05, -0.24), tube(0.08, 0.45, -0.16, -0.2),
  ]),
  // 导流礁：一片斜立的鳍。
  deflector: mergeGeometries([
    new THREE.BoxGeometry(0.1, 1.1, 0.75).rotateZ(0.25).translate(0, 0.55, 0),
    new THREE.CylinderGeometry(0.3, 0.36, 0.14, 8).translate(0, 0.07, 0),
  ]),
  // 炼礁：圆顶，顶上有一颗核。
  refinery: mergeGeometries([
    new THREE.SphereGeometry(0.42, 14, 8, 0, Math.PI * 2, 0, Math.PI / 2),
    new THREE.SphereGeometry(0.15, 10, 8).translate(0, 0.52, 0),
  ]),
  // 庇礁：一把宽伞。
  shelter: mergeGeometries([
    new THREE.CylinderGeometry(0.09, 0.14, 0.9, 7).translate(0, 0.45, 0),
    new THREE.SphereGeometry(0.62, 14, 8, 0, Math.PI * 2, 0, Math.PI / 2.4).scale(1, 0.45, 1).translate(0, 0.86, 0),
  ]),
};

const reefMeshes = new Map();
function reefMesh(reef) {
  let mesh = reefMeshes.get(reef.id);
  if (!mesh) {
    const like = SHAPE_FOR_ROLE[Object.keys(sim.snapshot.registries.Reefs[reef.kind].role)[0]];
    const glow = REEF_GLOW[reef.kind] ?? REEF_GLOW[like];
    mesh = new THREE.Mesh(
      REEF_SHAPES[reef.kind] ?? REEF_SHAPES[like],
      new THREE.MeshStandardMaterial({ color: glow.clone().multiplyScalar(0.16), emissive: glow, roughness: 0.6 }),
    );
    mesh.position.copy(toScene(reef.x + 0.5, reef.y + 0.5));
    mesh.rotation.y = reef.id * 1.7;
    scene.add(mesh);
    reefMeshes.set(reef.id, mesh);
  }
  return mesh;
}

// ---- 游鳐 ----

const rayShape = new THREE.BufferGeometry();
rayShape.setAttribute(
  'position',
  new THREE.Float32BufferAttribute(
    // 鼻尖、左翼尖、右翼尖、尾根、尾尖。朝 +X 游。
    [0.7, 0, 0, -0.1, 0, -0.75, -0.1, 0, 0.75, -0.45, 0, 0, -1.3, 0, 0, 0.05, 0.12, 0],
    3,
  ),
);
rayShape.setIndex([0, 1, 5, 0, 5, 2, 1, 3, 5, 5, 3, 2, 3, 4, 5]);
rayShape.computeVertexNormals();

const rayMeshes = new Map();
function rayMesh(ray) {
  let mesh = rayMeshes.get(ray.id);
  if (!mesh) {
    mesh = new THREE.Mesh(
      rayShape,
      new THREE.MeshStandardMaterial({
        color: '#1b4656', emissive: '#3aa6c0', emissiveIntensity: 0.3, roughness: 0.5, side: THREE.DoubleSide,
      }),
    );
    mesh.scale.setScalar(1.15);
    scene.add(mesh);
    rayMeshes.set(ray.id, mesh);
  }
  return mesh;
}

// ---- 合成 ----

const composer = new EffectComposer(renderer);
composer.addPass(new RenderPass(scene, camera));
const bloom = new UnrealBloomPass(new THREE.Vector2(1, 1), 0.85, 0.7, 0.18);
composer.addPass(bloom);
composer.addPass(new OutputPass());

function resize() {
  const { clientWidth: width, clientHeight: height } = canvas.parentElement;
  renderer.setSize(width, height, false);
  composer.setSize(width, height);
  camera.aspect = width / height;
  camera.updateProjectionMatrix();
}
window.addEventListener('resize', resize);
resize();

// ---- 模组画的叠加层 ----

const layerPixels = new Uint8Array(SIDE * SIDE * 4);
const layerTexture = new THREE.DataTexture(layerPixels, SIDE, SIDE);
layerTexture.magFilter = THREE.NearestFilter;
layerTexture.flipY = true;
const layerMesh = new THREE.Mesh(
  new THREE.PlaneGeometry(SIDE, SIDE),
  new THREE.MeshBasicMaterial({ map: layerTexture, transparent: true, opacity: 0.6, depthWrite: false }),
);
layerMesh.rotation.x = -Math.PI / 2;
layerMesh.position.y = 0.22;
layerMesh.visible = false;
scene.add(layerMesh);

// ---- 指着的那一格 ----

const marker = new THREE.Mesh(
  new THREE.RingGeometry(0.42, 0.5, 4, 1, Math.PI / 4),
  new THREE.MeshBasicMaterial({ color: '#d7ecee', transparent: true, opacity: 0.8, depthWrite: false }),
);
marker.rotation.x = -Math.PI / 2;
marker.visible = false;
scene.add(marker);

const pointer = new THREE.Vector2();
const raycaster = new THREE.Raycaster();
const ground = new THREE.Plane(new THREE.Vector3(0, 1, 0), 0);
let hovered = null;

function cellAt(event) {
  const box = canvas.getBoundingClientRect();
  pointer.set(((event.clientX - box.left) / box.width) * 2 - 1, -((event.clientY - box.top) / box.height) * 2 + 1);
  raycaster.setFromCamera(pointer, camera);
  const hit = raycaster.ray.intersectPlane(ground, new THREE.Vector3());
  if (!hit) return null;
  const x = Math.floor(hit.x + HALF), y = Math.floor(hit.z + HALF);
  return x >= 0 && y >= 0 && x < SIDE && y < SIDE ? { x, y } : null;
}

// ---- 界面 ----

const $ = (selector) => document.querySelector(selector);
const hud = {
  nutrients: $('#nutrients'), score: $('#score'), motes: $('#motes'),
  tideHand: $('#tide-hand'), tideCycle: $('#tide-cycle'), storm: $('#storm'),
  rays: $('#rays'), frame: $('#frame'), tools: $('#tools'), mods: $('#mods'), buildNote: $('#build-note'),
  fault: $('#fault'), compile: $('#compile'), toasts: $('#toasts'), log: $('#log'), panels: $('#panels'),
};
const MOODS = { Idle: '闲游', Feed: '觅食', Flee: '逃离', Home: '归巢', Tend: '照料' };
const el = (tag, className, text) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
};

const query = new URLSearchParams(location.search);
let enabled = (query.get('mods') ?? 'deepcurrent,symbiosis').split(',').filter(Boolean);
let sim = null;
let tool = 'look';
const pending = [];

function toast(text, tone = '') {
  const node = el('div', `toast ${tone}`, text);
  hud.toasts.append(node);
  while (hud.toasts.childElementCount > 4) hud.toasts.firstChild.remove();
  setTimeout(() => node.remove(), 4200);
}

/** 用现在勾选的模组重新编译，开一局新的。 */
function restart() {
  for (const mesh of [...reefMeshes.values(), ...rayMeshes.values()]) scene.remove(mesh);
  reefMeshes.clear();
  rayMeshes.clear();
  sim = createSim(enabled);
  hud.compile.hidden = !sim.errors;
  hud.compile.replaceChildren();
  if (sim.errors) {
    hud.compile.append(el('h2', '', '这组模组没有通过检查'), el('p', '', '没有开新的一局。去掉出错的模组，或者改掉下面的问题。'));
    for (const line of sim.errors) hud.compile.append(el('pre', '', line));
  }
  hud.buildNote.textContent = sim.errors ? '' : `编译并开局用了 ${sim.buildMs.toFixed(0)} 毫秒`;
  drawTools();
  shownLog = 0;
  hud.log.replaceChildren();
}

function drawMods() {
  hud.mods.replaceChildren();
  for (const mod of MODS) {
    const row = el('label', 'mod');
    const box = el('input');
    box.type = 'checkbox';
    box.checked = enabled.includes(mod.id);
    box.addEventListener('change', () => {
      enabled = MODS.filter((other) => (other.id === mod.id ? box.checked : enabled.includes(other.id))).map((other) => other.id);
      restart();
    });
    const words = el('span');
    words.append(el('strong', '', mod.name), el('small', '', mod.about));
    row.append(box, words);
    hud.mods.append(row);
  }
}

function drawTools() {
  hud.tools.replaceChildren();
  if (sim.errors) return;
  const add = (id, label, note) => {
    const button = el('button', id === tool ? 'on' : '');
    button.type = 'button';
    button.append(el('span', '', label));
    if (note) button.append(el('small', '', note));
    button.addEventListener('click', () => {
      tool = id;
      drawTools();
    });
    hud.tools.append(button);
  };
  add('look', '查看');
  for (const [id, def] of Object.entries(sim.snapshot.registries.Reefs)) add(`plant:${id}`, def.name, `${def.cost} 养分`);
  add('filter', '换滤的养分');
  add('remove', '拆除');
  const save = el('button');
  save.type = 'button';
  save.append(el('span', '', '存档'));
  save.addEventListener('click', () => pending.push(command({ Save: ['第一格'] })));
  hud.tools.append(save);
  const skip = el('button');
  skip.type = 'button';
  skip.append(el('span', '', '快进十秒'));
  skip.addEventListener('click', () => sim.skip(600));
  hud.tools.append(skip);
  if (!hud.tools.querySelector('.on')) {
    tool = 'look';
    hud.tools.firstChild.className = 'on';
  }
}

function act(cell) {
  const reef = sim.snapshot.reefs.find((reef) => reef.x === cell.x && reef.y === cell.y);
  if (tool.startsWith('plant:')) pending.push(command({ Plant: [tool.slice(6), cell] }));
  if (tool === 'remove' && reef) pending.push(command({ Remove: [reef.id] }));
  if (tool === 'filter' && reef) {
    // 只在基础养分里轮换。
    const basic = Object.entries(sim.snapshot.registries.Nutrients).filter(([, def]) => def.value <= 2).map(([id]) => id);
    const next = basic[(basic.indexOf(reef.wanted) + 1) % basic.length];
    pending.push(command({ SetFilter: [reef.id, next] }));
    toast(`这座礁改滤「${sim.snapshot.registries.Nutrients[next].name}」`);
  }
}

let pressed = null;
canvas.addEventListener('pointerdown', (event) => (pressed = { x: event.clientX, y: event.clientY }));
canvas.addEventListener('pointermove', (event) => (hovered = cellAt(event)));
canvas.addEventListener('pointerleave', () => (hovered = null));
canvas.addEventListener('pointerup', (event) => {
  // 拖动是转镜头，不算点击。
  const dragged = !pressed || Math.hypot(event.clientX - pressed.x, event.clientY - pressed.y) > 5;
  const cell = cellAt(event);
  if (!dragged && cell && sim && !sim.errors && !sim.snapshot.fault) act(cell);
});

function drawFault(fault) {
  hud.fault.hidden = !fault;
  if (!fault || hud.fault.dataset.shown === `${fault.frame}:${fault.line}:${fault.col}`) return;
  hud.fault.dataset.shown = `${fault.frame}:${fault.line}:${fault.col}`;
  const mod = MODS.find((mod) => mod.id === fault.module);
  hud.fault.replaceChildren(
    el('h2', '', `第 ${fault.frame} 帧出了故障：${fault.message}`),
    el('p', '', `出在${mod ? `模组「${mod.name}」` : `模块 ${fault.module}`}的 ${fault.function}，${fault.file} 第 ${fault.line} 行。`),
    el('p', 'dim', '这一帧没有提交，世界停在这一帧开始时的样子。'),
  );
  const buttons = el('div', 'buttons');
  const retry = el('button', '', '原样重试');
  retry.type = 'button';
  retry.addEventListener('click', () => {
    delete hud.fault.dataset.shown;
    sim.retry();
    if (sim.snapshot.fault) toast('重试的结果一样：还是在同一处停下', 'bad');
  });
  buttons.append(retry);
  if (mod) {
    const drop = el('button', 'primary', `停用「${mod.name}」，重开一局`);
    drop.type = 'button';
    drop.addEventListener('click', () => {
      enabled = enabled.filter((id) => id !== mod.id);
      delete hud.fault.dataset.shown;
      drawMods();
      restart();
    });
    buttons.append(drop);
  }
  hud.fault.append(buttons);
}

let shownLog = 0;
function drawNews(snapshot) {
  for (const { type, data } of snapshot.events) {
    if (type === 'CommandRejected') toast(data.reason, 'bad');
    if (type === 'StormBegan') toast(`风暴来了，${data.level} 级`, 'storm');
    if (type === 'StormEnded') toast('风暴过去了');
    if (type === 'Collapsed') toast('一座礁体垮了', 'bad');
  }
  for (; shownLog < snapshot.log.length; shownLog++) {
    const line = snapshot.log[shownLog];
    hud.log.prepend(el('div', line.includes('拒绝') ? 'bad' : '', line));
    toast(line, line.includes('拒绝') ? 'bad' : '');
  }
  for (const error of snapshot.viewErrors) toast(`表现域的模组出错，丢掉了它这一帧画的东西：${error.message}`, 'bad');
}

// ---- 每帧 ----

const drift = new THREE.Vector2();
let stormMix = 0;

/** 快照里没有了的实体，把它的模型拿掉。 */
function prune(meshes, alive) {
  const ids = new Set(alive.map((item) => item.id));
  for (const [id, mesh] of meshes) {
    if (!ids.has(id)) {
      scene.remove(mesh);
      meshes.delete(id);
    }
  }
}

function draw(snapshot, time) {
  const storm = snapshot.storm.level > 0 ? 1 : 0;
  stormMix += (storm - stormMix) * 0.02;

  // 水面：纹路顺着庭园中央那一格的流向走。
  const center = (HALF * SIDE + HALF) * 2;
  const flowX = snapshot.flows[center], flowY = snapshot.flows[center + 1];
  drift.x += flowX * 1.6;
  drift.y -= flowY * 1.6;
  water.material.uniforms.uTime.value = time;
  water.material.uniforms.uFlow.value.set(flowX, -flowY);
  water.material.uniforms.uDrift.value.copy(drift);
  water.material.uniforms.uStorm.value = stormMix;

  scene.background.copy(INK).lerp(STORM_INK, stormMix);
  scene.fog.color.copy(scene.background);
  scene.fog.density = 0.014 + stormMix * 0.01;
  moon.intensity = 0.7 - stormMix * 0.45;
  bloom.strength = 0.85 + stormMix * 0.25;

  // 微粒。
  const position = moteGeometry.attributes.position.array;
  const color = moteGeometry.attributes.color.array;
  const count = Math.min(snapshot.moteCount, moteCapacity);
  for (let i = 0; i < count; i++) {
    const x = snapshot.motes[i * 3], y = snapshot.motes[i * 3 + 1];
    position[i * 3] = x - HALF;
    position[i * 3 + 1] = 0.45 + Math.sin(x * 2.1 + y * 1.7 + time * 1.4) * 0.22;
    position[i * 3 + 2] = y - HALF;
    const tint = MOTE_COLORS[snapshot.motes[i * 3 + 2] % MOTE_COLORS.length];
    color[i * 3] = tint.r;
    color[i * 3 + 1] = tint.g;
    color[i * 3 + 2] = tint.b;
  }
  moteGeometry.setDrawRange(0, count);
  moteGeometry.attributes.position.needsUpdate = true;
  moteGeometry.attributes.color.needsUpdate = true;

  // 礁体：存得越多越亮，受损越重越暗。
  prune(reefMeshes, snapshot.reefs);
  for (const reef of snapshot.reefs) {
    const mesh = reefMesh(reef);
    const health = Math.max(0, reef.durability / reef.full);
    const charge = Math.min(1, reef.stock / 6);
    const pulse = 0.5 + 0.5 * Math.sin(time * 1.6 + reef.id);
    mesh.material.emissiveIntensity = health * (0.25 + charge * 0.9 + pulse * 0.12 + reef.bond * 0.08);
    mesh.scale.setScalar(1.25 + health * 0.25);
  }

  // 游鳐：朝着游的方向，转弯时侧倾，翼尖上下扇动。
  prune(rayMeshes, snapshot.rays);
  for (const ray of snapshot.rays) {
    const mesh = rayMesh(ray);
    // 模拟里的朝向一步一变，画的时候慢慢转过去。
    const shown = mesh.userData.heading ?? ray.heading;
    const turn = Math.atan2(Math.sin(ray.heading - shown), Math.cos(ray.heading - shown));
    const heading = shown + turn * 0.08;
    mesh.position.lerp(toScene(ray.x, ray.y, 0.7 + Math.sin(time * 0.8 + ray.id) * 0.12), mesh.userData.heading === undefined ? 1 : 0.2);
    mesh.rotation.set(0, -heading, 0);
    mesh.rotateX(turn * -0.6 + Math.sin(time * 3.2 + ray.id) * 0.12);
    mesh.material.emissive.set(ray.mood === 'Tend' ? '#8dffb0' : ray.mood === 'Flee' ? '#b48cff' : '#3aa6c0');
    mesh.userData.heading = heading;
  }

  // 模组的叠加层：只画第一层。
  const layer = Object.values(snapshot.layers)[0];
  layerMesh.visible = Boolean(layer);
  if (layer) {
    layerPixels.fill(0);
    for (const [index, [r, g, b]] of layer) {
      // 压暗一些，免得整层被泛光冲成一片白。
      layerPixels.set([r * 110, g * 110, b * 110, 255], index * 4);
    }
    layerTexture.needsUpdate = true;
  }
  hud.panels.replaceChildren(
    ...Object.entries(snapshot.panels).map(([name, lines]) => {
      const panel = el('section', 'panel');
      panel.append(el('h3', '', name), ...lines.map((line) => el('div', '', line)));
      return panel;
    }),
  );

  marker.visible = Boolean(hovered) && tool !== 'look';
  if (hovered) marker.position.copy(toScene(hovered.x + 0.5, hovered.y + 0.5, 0.25));

  hud.nutrients.textContent = snapshot.economy.nutrients;
  hud.score.textContent = snapshot.economy.score;
  hud.motes.textContent = snapshot.moteCount;
  hud.frame.textContent = `第 ${snapshot.frame} 帧`;
  hud.tideHand.style.transform = `rotate(${snapshot.tide.phase * 360}deg)`;
  hud.tideCycle.textContent = `第 ${snapshot.tide.cycle + 1} 潮`;
  hud.storm.textContent = snapshot.storm.level > 0
    ? `风暴 ${snapshot.storm.level} 级，还有 ${Math.ceil(snapshot.storm.remaining / 60)} 秒`
    : '风平浪静';
  hud.storm.classList.toggle('active', snapshot.storm.level > 0);
  hud.rays.textContent = snapshot.rays.map((ray) => MOODS[ray.mood] ?? ray.mood).join(' ');
  drawFault(snapshot.fault);
}

ready.then(() => {
  drawMods();
  restart();
  // 为了截图和测试：?frames=N 先让模拟空跑 N 帧。
  sim.skip?.(Number(query.get('frames') ?? 0));

  const clock = new THREE.Clock();
  renderer.setAnimationLoop(() => {
    controls.update();
    if (!sim.errors) {
      const before = sim.snapshot.frame;
      sim.step(pending.splice(0));
      if (sim.snapshot.frame !== before) drawNews(sim.snapshot);
      draw(sim.snapshot, clock.getElapsedTime());
    }
    composer.render();
  });
});
