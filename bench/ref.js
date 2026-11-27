const mix = value => (value * 17 + 3) % 1009;
const pair = value => mix(mix(value));
const kernels = {
  math(state) {
    let raw = 0;
    for (let index = 0; index < 512; ++index) { state = mix(state); raw += state * 1073741824; }
    return Math.floor(raw / 4294967296) + state;
  },
  calls(state) {
    for (let index = 0; index < 256; ++index) state = pair(state);
    return state;
  },
  fields(seed) {
    const point = {left: seed, right: 1};
    for (let index = 0; index < 512; ++index) {
      point.left = (point.left + point.right) % 1009;
      point.right = (point.left + index) % 1009;
    }
    return point.left + point.right;
  },
  array(seed) {
    const cells = []; let total = 0;
    for (let index = 0; index < 64; ++index) cells.push(index + seed);
    for (let pass = 0; pass < 8; ++pass) for (let index = 0; index < 64; ++index) {
      cells[index] = (cells[index] * 3 + pass) % 1009; total += cells[index];
    }
    return total;
  },
  map(seed) {
    const entries = new Map(); let total = 0;
    for (let index = 0; index < 128; ++index) entries.set(index * 37 + 1000, index + seed);
    for (let index = 0; index < 512; ++index) total += entries.get((index * 13 % 128) * 37 + 1000);
    return total;
  },
  query(seed) {
    const rows = []; let total = 0;
    for (let index = 0; index < 64; ++index) rows.push({pos: index, speed: seed});
    for (let pass = 0; pass < 8; ++pass) for (const row of rows) { row.pos += row.speed; total += row.pos; }
    return total;
  },
  tasks(seed) {
    let total = 0; const queue = [];
    function* worker(value) { const saved = value * 3; total += value; yield; total += saved; }
    for (let index = 0; index < 64; ++index) queue.push(worker(index + seed));
    for (const worker of queue) worker.next();
    for (const worker of queue) worker.next();
    return total;
  },
};
const wrap = next => value => next(value);
for (const depth of [0, 1, 3]) {
  let hot = mix;
  for (let layer = 0; layer < depth; ++layer) hot = wrap(hot);
  kernels[`patch${depth}`] = state => {
    for (let index = 0; index < 512; ++index) state = hot(state);
    return state;
  };
}
const kernel = kernels[process.argv[2]];
function batch(count) {
  let total = 0;
  for (let turn = 0; turn < count; ++turn) total = (total + kernel(turn % 17 + 1)) % 1000003;
  return total;
}
batch(2048);
const start = process.hrtime.bigint();
const result = batch(Number(process.argv[3]));
console.log(Number(process.hrtime.bigint() - start), result);
