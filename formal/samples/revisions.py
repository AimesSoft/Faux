"""用两个真实版本核对身份账；旧模组在升级前后逐字不变。"""
from copy import deepcopy
import json
from pathlib import Path
import subprocess
import tempfile

samples = Path(__file__).resolve().parent
binary = samples.parent / '.lake/build/bin/fauxcore'


def load(name):
    return json.loads((samples / 'default' / name).read_text())


def invoke(*args, success=True):
    result = subprocess.run([binary, *args], text=True, capture_output=True)
    assert (result.returncode == 0) == success, result
    return json.loads(result.stdout) if success else result.stderr


def save(root, name, value):
    path = root / name
    path.write_text(json.dumps(value))
    return path


def upgrade(root, old, new):
    new['base'] = '第二版'
    first = save(root, 'old.json', old)
    second = save(root, 'new.json', new)
    new['lineage'] = [invoke('lineage', first, second)]
    return save(root, 'new.json', new)


def changed_window(root, script):
    new = load('base.json')
    out, pair, system = new['decls']
    record = deepcopy(out)
    record.update(kind='record', initial=None, id=dict(pkg='base', name='Pair'))
    scalar = deepcopy(out['api']['result'])
    product = dict(named=dict(id=record['id']))
    record['members'] = [dict(name=key, ty=scalar, initial=None, fallback=None) for key in ['x', 'y']]
    new['decls'].append(record)
    pair['api']['result'] = out['api']['result'] = product
    out['initial']['value'] = dict(x=0, y=0)
    nodes = pair['body']['nodes']
    pair['defaultNodes'] = [nodes.pop(0)]
    nodes[-1].update(op=dict(construct=dict(form='record', names=['x', 'y'])), ty=product)
    for node in system['body']['nodes'][2:4]:
        node['ty'] = product
    old = deepcopy(new)
    prior = old['decls'][1]
    prior['api']['params'].pop()
    old['decls'][2]['body']['nodes'][1]['ty']['args']['slots'].pop()
    prior['defaultNodes'] = []
    prior['body']['nodes'][1]['op']['local']['slot'] = 'x'
    for node in old['decls'][2]['body']['nodes'][1:3]:
        next(iter(node['op'].values()))['plan']['slots'].pop()
    mod = load('mod.json')
    for row in mod['imports'] + mod['patches']:
        row['api'] = deepcopy(prior['api'])
    mod['imports'].append(dict(mod['imports'][0], target=record['id'], kind='record', anchor=None,
                               uses=[], api=record['api']))
    mod['patches'][0]['body']['nodes'][-1]['ty'] = product
    patch = save(root, 'patch.json', mod)
    assert invoke(script, save(root, 'old.json', old), patch)['resources']['out'] == dict(x=4, y=4)
    assert invoke(script, upgrade(root, old, new), patch)['resources']['out'] == dict(x=4, y=3)


def moved_call(root, script):
    old = load('base.json')
    nodes = old['decls'][2]['body']['nodes']
    cond = dict(nodes[0], key='condition', op={'lit': {'v': True}}, ty={'prim': {'name': 'bool'}})
    zero = dict(nodes[0], key='zero', op={'lit': {'v': 0}})
    edges = [dict(child=key, use='read') for key in ['condition', '3', 'zero']]
    nodes[3:3] = [cond, zero, dict(nodes[0], key='branch', op='branch', edges=edges)]
    nodes[-1]['edges'][1]['child'] = 'branch'
    mod = load('mod.json')
    target = old['decls'][2]['id']
    mod['imports'][0].update(target=target, anchor='3', kind='system')
    mod['patches'][0]['target'] = dict(decl=target, key='3')
    patch = save(root, 'patch.json', mod)
    assert invoke(script, save(root, 'old.json', old), patch)['resources']['out'] == 7
    new = deepcopy(old)
    edges = new['decls'][2]['body']['nodes'][5]['edges']
    edges[1], edges[2] = edges[2], edges[1]
    second = upgrade(root, old, new)
    assert invoke(script, second)['resources']['out'] == 0
    assert '旧节点身份未保留' in invoke(script, second, patch, success=False)


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    script = samples / 'default/script.json'
    changed_window(root, script)
    moved_call(root, script)
print('跨版本默认窗口和分支迁移通过')
