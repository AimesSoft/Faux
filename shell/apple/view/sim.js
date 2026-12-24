export const SIDE = 32;
export const MODS = [
  { id: 'deepcurrent', name: '深流', about: '新的养分、礁体和配方。只有数据，没有会运行的代码。' },
  { id: 'concentrate', name: '压缩养分', about: '给每种基础养分生成浓缩版，连别的模组加的一起。' },
  { id: 'symbiosis', name: '共生', about: '相邻的礁体互相扶持，游鳐会照料受损的礁体。' },
  { id: 'ebbtide', name: '逆潮', about: '风暴期间潮水倒流，风眼里的礁体不受损。' },
  { id: 'stormage', name: '风暴纪元', about: '风暴来得更勤，也更强。' },
  { id: 'flowmap', name: '流场热图', about: '在海底叠一层流速热图。只在表现域里运行。' },
  { id: 'buggy', name: '有缺陷的统计', about: '故意留了一个除以零。用来看故障怎样被拦住。' },
  { id: 'overreach', name: '越权存档', about: '故意把存档改写到别处。用来看票据怎样拦住它。' },
];
const variant = (value) => Object.keys(value)[0];

export const ready = Promise.resolve();
export const command = (value) => ({ type: 'Command', value });

function request(message) {
  return JSON.parse(window.prompt('faux', JSON.stringify(message)));
}

// 额外模组是运行时放入应用文稿目录的核心形制品。
const extra = request({ op: 'mods' });
for (const id of Array.isArray(extra) ? extra : []) {
  MODS.push({ id, name: id, about: '本地模组' });
}

export function createSim(enabled) {
  const started = performance.now();
  const first = request({ op: 'load', enabled });
  const sim = {
    errors: first.errors ?? null,
    buildMs: first.loadMs ?? (performance.now() - started),
    snapshot: first.errors ? null : arrange(first, null),
    step(inputs = []) {
      if (!sim.errors && !sim.snapshot.fault) advance({ op: 'step', frames: 1, inputs });
    },
    skip(frames) {
      if (!sim.errors && frames > 0) advance({ op: 'step', frames });
    },
    retry() { advance({ op: 'retry' }); },
  };
  function advance(message) { sim.snapshot = arrange(request(message), sim.snapshot); }
  return sim;
}

/** 把混合会话的快照整理成画面要用的形状。 */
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
