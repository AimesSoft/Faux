"""检查无体声明的默认树、提交输出、故障回滚和表现域隔离。"""
from copy import deepcopy
import json
from pathlib import Path
import subprocess
import tempfile

from fixtures import ROOT, Tree, U, argument_type, op, prim, ident


def probe(root, domain, fail, orphan=False):
    base = json.loads((ROOT/'system/base.json').read_text())
    base['pkg'] = 'std.core'
    base['domain'] = domain
    system = base['decls'].pop()
    base['decls'].clear()
    system['id'] = ident('probe', 'std.core')
    external = deepcopy(system)
    external.update(id=ident('print', 'std.core'), kind='function', body=None)
    text = prim('text')
    external['api']['params'] = [dict(key='line', ty=text, mode='val', defaultRoot='text')]
    defaults = Tree('std.core')
    defaults.n(op('lit', v='只在成功后公开'), text, key='text')
    if orphan:
        defaults.n(op('lit', v='孤根'), text, key='extra')
    external['defaultNodes'] = defaults.nodes
    tree = Tree('std.core')
    plan = dict(target=external['id'], types=[], receiver=False, slots=[['line', 'defaultValue']])
    bundle = tree.n(op('arguments', plan=plan), argument_type([('line', text, 'val')]))
    emit = tree.n(op('apply', plan=plan), U, bundle, tick='call')
    if fail:
        div = tree.binary('div', tree.num(1), tree.num(0))
        emit = tree.n('block', U, emit, div, tree.unit())
    system['body'] = tree.body(emit)
    base['decls'] = [external, system]
    artifact = root/'probe.json'
    artifact.write_text(json.dumps(base))
    result = subprocess.run([ROOT.parent/'.lake/build/bin/fauxcore', ROOT/'system/script.json', artifact], capture_output=True, text=True)
    if orphan:
        assert result.returncode and 'forest' in result.stderr, result
        return
    assert not result.returncode, result.stderr
    frame = json.loads(result.stdout.splitlines()[0])
    assert frame['output'] == ([] if fail else ['只在成功后公开']), frame
    assert frame['frame'] == (0 if fail and domain == 'sim' else 1), frame
    if fail:
        fault = frame['fault'] if domain == 'sim' else frame['viewErrors'][0]
        assert fault['kind'] == 'DivideZero' and fault['semanticSite']['key'] == div['key'], fault


with tempfile.TemporaryDirectory() as directory:
    for domain in ['sim', 'view']:
        for fail in [False, True]:
            probe(Path(directory), domain, fail)
    probe(Path(directory), 'sim', False, orphan=True)
print('外部默认树与输出事务通过')
