import json
import subprocess
import tempfile
from copy import deepcopy
from pathlib import Path

from fixtures import ROOT, Tree, ident, op, I, U


def checks():
    base = json.loads((ROOT/'system/base.json').read_text())
    resource, system = base['decls']
    event = dict(named=dict(id=ident('Ping')))
    array = dict(app=dict(head={'prim': {'name':'array'}}, arg=event))
    record = deepcopy(resource)
    record.update(id=ident('Ping'),kind='record',initial=None,members=[dict(name='n',ty=I,initial=None,fallback=None)])
    base['decls'] = [record]
    for index, name in enumerate(['first','second'], 1):
        dest, run = deepcopy(resource), deepcopy(system)
        dest.update(id=ident(name),initial={'value':[]}); dest['api']['result'] = array
        tree = Tree()
        value = tree.n(op('construct',form='record',names=['n']), event, tree.num(index))
        emit = tree.n('emit', U, value)
        pos = tree.n(op('resource',id=dest['id']),array,pos=True)
        events = tree.n(op('events',eventType=ident('Ping')), array)
        save = tree.n('store', U, pos, events)
        run.update(id=ident('run'+name),body=tree.body(tree.n('block', U, emit, save)))
        if index == 2: run['after'] = [ident('runfirst')]
        base['decls'].extend([dest,run])
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp)/'base.json'; path.write_text(json.dumps(base))
        lines = subprocess.check_output([ROOT.parent/'.lake/build/bin/fauxcore', ROOT/'system/script.json', path],text=True).splitlines()
    first, second = map(json.loads,lines)
    one, two = {'n':1}, {'n':2}
    assert first['resources'] == dict(first=[],second=[one]), first
    assert second['resources'] == dict(first=[one,two],second=[two,one]), second
    assert first['events'] == second['events'] == [dict(type='Ping',data=value) for value in [one,two]]


if __name__ == '__main__':
    checks()
    print('事件可见窗口通过')
