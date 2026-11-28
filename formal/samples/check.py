from pathlib import Path
import json, subprocess, tempfile

root = Path(__file__).resolve().parent
for expected in sorted(root.glob('*/expected.json')):
    folder = expected.parent
    args = [folder/'script.json', folder/'base.json', *sorted(folder.glob('mod*.json'))]
    result = subprocess.run(['lake','exe','fauxcore',*args],cwd=root.parent,text=True,stdout=subprocess.PIPE,check=True)
    actual = [json.loads(line) for line in result.stdout.splitlines()]
    if json.dumps(actual,sort_keys=True) != json.dumps(json.loads(expected.read_text()),sort_keys=True):
        raise AssertionError((folder.name,actual))
    print(folder.name, 'ok')


def probe(case, edit, message=None, fault=None):
    folder=root/case
    names=['script.json','base.json',*sorted(path.name for path in folder.glob('mod*.json'))]
    docs=[json.loads((folder/name).read_text()) for name in names]
    edit(*docs)
    with tempfile.TemporaryDirectory() as tmp:
        files=[Path(tmp)/name for name in names]
        for path, doc in zip(files,docs): path.write_text(json.dumps(doc))
        proc=subprocess.run(['lake','exe','fauxcore',*files],cwd=root.parent,text=True,capture_output=True)
        if message:
            if not proc.returncode or proc.stdout or message not in proc.stderr: raise AssertionError((case,proc))
        elif proc.returncode or json.loads(proc.stdout)['fault']['message'] != fault: raise AssertionError((case,proc))


probe('around', lambda _,b,m: m.update(base='old'), '身份账')
probe('around', lambda _,b,m: m.update(imports=[]), 'not imported')
probe('around', lambda _,b,m: m['patches'][0]['target'].update(key='gone'), 'unknown node')
probe('around', lambda _,b,m: b['decls'][-1]['body']['nodes'][0].update(ty={'prim':{'name':'bool'}}), 'operand/result mismatch')
probe('around', lambda _,b,m: b['decls'][-1]['body']['nodes'][-1]['edges'][0].update(child='bad'), 'missing earlier child')
probe('yield', lambda _,b,m: b['decls'][1].update(nosuspend=True), 'nosuspend')
probe('stage', lambda _,b,m: b['decls'][3].update(after=[]), 'unknown registry entry')
probe('stage', lambda _,b,m: b['decls'][3]['body']['nodes'][-1]['op']['register'].update(key='first'), 'duplicate registry key')
probe('around', lambda script,*_: script.update(fuel=1), fault='fuel-exhausted')
probe('around', lambda script,*_: script.update(budget=0), fault='abandoned')


def repeated_ownership(_,base,mod):
    fn=base['decls'][1]; system=base['decls'].pop(); del system
    fn['api']['params'][0]['mode']='own'
    patch=mod['patches'][0]; mod['imports'][0]['api']=fn['api']; patch['api']=fn['api']
    nodes=[node for node in patch['body']['nodes'] if isinstance(node['op'],dict) and 'next' in node['op']]
    for node in nodes: node.update(edges=[],op={'next':{'replace':[]}})
    root=dict(nodes[0],key='block',op='block',edges=[dict(child=n['key'],use='read') for n in nodes],tick=None)
    patch['body']=dict(nodes=nodes+[root],root='block')


probe('around', repeated_ownership, 'repeated next with ownership')
print('rejection, isolation and metering probes ok')

cycle = subprocess.check_output(['lake', 'exe', 'fauxcore', root/'variant/script.json',
    root/'variant/base.json', root/'weave-fallback-cycle/mod.json'], cwd=root.parent, text=True)
fault = json.loads(cycle)['fault']
assert (fault['message'], fault['semanticSite']['key']) == ('fallback cycle', '4'), fault
print('回退环反例通过')

actual = subprocess.check_output(['lake', 'exe', 'fauxcore', root/'around/script.json',
    root/'around/base.json', root/'weave-args/mod.json'], cwd=root.parent, text=True)
fault = json.loads(actual)['fault']
assert (fault['message'], fault['semanticSite']['decl']) == ('missing argument', {'pkg': 'base', 'name': 'id'}), fault
print('实参包织入反例通过')
