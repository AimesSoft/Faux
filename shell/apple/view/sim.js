const byId = id => document.getElementById(id);
const request = msg => JSON.parse(window.prompt('faux', JSON.stringify(msg)));
const bundled = ['bias', 'boost', 'derive', 'monitor', 'normalize', 'ratio', 'redirect', 'source'];
const extra = request({ op: 'mods' });
for (const id of bundled.concat(Array.isArray(extra) ? extra : [])) {
  const label = document.createElement('label');
  const input = Object.assign(document.createElement('input'), { type: 'checkbox', name: 'mod', value: id });
  label.append(input, id);
  byId('mods').append(label);
}

function send(msg) {
  const state = request(msg);
  byId('status').textContent = state.errors ? '请求失败' :
    '第 ' + state.frame + ' 帧' + (state.fault ? ' · ' + state.fault.message : '');
  byId('retry').disabled = !state.fault;
  byId('state').textContent = JSON.stringify(state, null, 2);
}
byId('options').onsubmit = event => {
  event.preventDefault();
  send({ op: 'load', enabled: new FormData(event.target).getAll('mod') });
};
byId('step').onclick = () => send({ op: 'step' });
byId('save').onclick = () => send({ op: 'step', inputs: [{ type: 'Command', value: { Save: ['slot'] } }] });
byId('retry').onclick = () => send({ op: 'retry' });
send({ op: 'load', enabled: [] });
