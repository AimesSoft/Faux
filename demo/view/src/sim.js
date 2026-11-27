// 模拟。游戏和模组的 Faux 源码在页面里编译，由解释器一帧一帧执行；
// 这个文件只负责把请求交给解释器，再把它给的状态整理成画面要用的形状。

import wasmBytes from '../../../compiler/target/wasm32-unknown-unknown/release/faux_web.wasm';

import core from '../../../std/core.fx';
import shell from '../../../std/shell.fx';
import data from '../../src/game/data.fx';
import model from '../../src/game/model.fx';
import currents from '../../src/game/currents.fx';
import production from '../../src/game/production.fx';
import weather from '../../src/game/weather.fx';
import rays from '../../src/game/rays.fx';
import commands from '../../src/game/commands.fx';
import render from '../../src/game/render.fx';
import setup from '../../src/game/setup.fx';

import deepcurrent from '../../src/mods/deepcurrent.fx';
import concentrate from '../../src/mods/concentrate.fx';
import symbiosis from '../../src/mods/symbiosis.fx';
import ebbtide from '../../src/mods/ebbtide.fx';
import stormage from '../../src/mods/stormage.fx';
import flowmap from '../../src/mods/flowmap.fx';
import buggy from '../../src/mods/buggy.fx';
import overreach from '../../src/mods/overreach.fx';

export const SIDE = 32;

const GAME = Object.entries({
  'std/core.fx': core, 'std/shell.fx': shell,
  'game/data.fx': data, 'game/model.fx': model, 'game/currents.fx': currents,
  'game/production.fx': production, 'game/weather.fx': weather, 'game/rays.fx': rays,
  'game/commands.fx': commands, 'game/render.fx': render, 'game/setup.fx': setup,
});

/** 可以装的模组，按装载的先后。 */
export const MODS = [
  { id: 'deepcurrent', name: '深流', text: deepcurrent, about: '新的养分、礁体和配方。只有数据，没有会运行的代码。' },
  { id: 'concentrate', name: '压缩养分', text: concentrate, about: '给每种基础养分生成浓缩版，连别的模组加的一起。' },
  { id: 'symbiosis', name: '共生', text: symbiosis, about: '相邻的礁体互相扶持，游鳐会照料受损的礁体。' },
  { id: 'ebbtide', name: '逆潮', text: ebbtide, about: '风暴期间潮水倒流，风眼里的礁体不受损。' },
  { id: 'stormage', name: '风暴纪元', text: stormage, about: '风暴来得更勤，也更强。' },
  { id: 'flowmap', name: '流场热图', text: flowmap, about: '在海底叠一层流速热图。只在表现域里运行。' },
  { id: 'buggy', name: '有缺陷的统计', text: buggy, about: '故意留了一个除以零。用来看故障怎样被拦住。' },
  { id: 'overreach', name: '越权存档', text: overreach, about: '故意把存档改写到别处。用来看票据怎样拦住它。' },
];

const encoder = new TextEncoder();
const decoder = new TextDecoder();
let wasm = null;
/** 解释器装好之后才能开局。 */
export const ready = WebAssembly.instantiate(wasmBytes, {}).then(({ instance }) => {
  wasm = instance.exports;
});

function request(message) {
  const bytes = encoder.encode(JSON.stringify(message));
  const pointer = wasm.faux_alloc(bytes.length);
  new Uint8Array(wasm.memory.buffer, pointer, bytes.length).set(bytes);
  const reply = wasm.faux_request(pointer, bytes.length);
  return JSON.parse(decoder.decode(new Uint8Array(wasm.memory.buffer, reply, wasm.faux_reply_len())));
}

const variant = (value) => Object.keys(value)[0];

/** 把解释器给的状态整理成画面要用的形状。 */
function arrange(raw, previous) {
  const { tide, storm, economy, flow_field: field } = raw.resources;
  const nutrients = Object.keys(raw.registries.Nutrients);

  const flows = new Float32Array(SIDE * SIDE * 2);
  field.flows.forEach((flow, i) => {
    flows[i * 2] = flow.dx;
    flows[i * 2 + 1] = flow.dy;
  });

  const reefs = [], rayList = [];
  const motes = previous?.motes ?? new Float32Array(6000 * 3);
  let moteCount = 0;
  for (const entity of raw.entities) {
    if (entity.Mote && moteCount * 3 < motes.length) {
      motes[moteCount * 3] = entity.Mote.at.x;
      motes[moteCount * 3 + 1] = entity.Mote.at.y;
      motes[moteCount * 3 + 2] = nutrients.indexOf(entity.Mote.kind);
      moteCount++;
    } else if (entity.Reef) {
      const stock = entity.Store?.stock ?? [];
      reefs.push({
        id: entity.id,
        kind: entity.Reef.kind,
        x: entity.Reef.cell.x,
        y: entity.Reef.cell.y,
        durability: entity.Reef.durability,
        full: raw.registries.Reefs[entity.Reef.kind].durability,
        stock: stock.reduce((sum, [, count]) => sum + count, 0),
        wanted: entity.Store?.wanted ?? null,
        bond: entity.Reef.bond ?? 0,
      });
    } else if (entity.Ray) {
      const { at, mood, fed, nest } = entity.Ray;
      // 朝向不是模拟的状态，从两帧之间的位移看出来。
      const before = previous?.rays.find((ray) => ray.id === entity.id);
      const moved = before && Math.hypot(at.x - before.x, at.y - before.y) > 1e-4;
      const heading = moved ? Math.atan2(at.y - before.y, at.x - before.x) : before?.heading ?? entity.id * 2.4;
      rayList.push({ id: entity.id, x: at.x, y: at.y, heading, mood: variant(mood), fed, nest });
    }
  }

  // 表现域的模组这一帧画的东西。
  const layers = {}, panels = {};
  for (const { call, args } of raw.overlay) {
    if (call.endsWith('fill_cell')) (layers[args[0]] ??= []).push([args[1], args[2]]);
    if (call.endsWith('panel_text')) (panels[args[0]] ??= []).push(args[1]);
  }

  return {
    frame: raw.frame, fault: raw.fault, tide, storm, economy, flows, motes, moteCount, nutrients,
    reefs, rays: rayList, layers, panels,
    events: raw.events, log: raw.log, viewErrors: raw.viewErrors,
    registries: raw.registries,
  };
}

/** 用给定的模组开一局。编译不过时 `errors` 里是各条错误。 */
export function createSim(enabled) {
  const files = GAME.map(([path, text]) => ({ path, text, mod: false }));
  for (const mod of MODS) {
    if (enabled.includes(mod.id)) files.push({ path: `mods/${mod.id}.fx`, text: mod.text, mod: true });
  }
  const started = performance.now();
  const first = request({ op: 'load', files, setup: 'tidegarden.setup.new_game' });
  const sim = {
    errors: first.errors ?? null,
    buildMs: performance.now() - started,
    snapshot: first.errors ? null : arrange(first, null),
    /** 推进一帧。`inputs` 是这一帧送入的命令。 */
    step(inputs = []) {
      if (sim.errors || sim.snapshot.fault) return;
      sim.snapshot = arrange(request({ op: 'step', frames: 1, inputs }), sim.snapshot);
    },
    skip(frames) {
      if (!sim.errors) sim.snapshot = arrange(request({ op: 'step', frames }), sim.snapshot);
    },
    retry() {
      sim.snapshot = arrange(request({ op: 'retry' }), sim.snapshot);
    },
  };
  return sim;
}

export const command = (value) => ({ type: 'Command', value });
