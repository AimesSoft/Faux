from pathlib import Path
import json
import subprocess
import tempfile

from fixtures import ROOT, Tree, prim, op, ident, U


def literal(ty, value):
    return lambda tree: tree.n(op('lit', v=value), ty)


def binary(ty, name, left, right):
    return lambda tree: tree.n(op('binary', name=name), ty, left(tree), right(tree))


def convert(ty, value):
    return lambda tree: tree.n('convert', ty, value(tree))


def probe(ty, expr, expected=None, *, fault=None, reject=False):
    base = json.loads((ROOT/'system/base.json').read_text())
    resource, system = base['decls']
    resource['api']['result'] = ty
    resource['initial']['value'] = False if ty == prim('bool') else 0
    tree = Tree()
    pos = tree.n(op('resource', id=ident('out')), ty, pos=True)
    system['body'] = tree.body(tree.n('store', U, pos, expr(tree)))
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp)/'base.json'
        path.write_text(json.dumps(base))
        proc = subprocess.run([ROOT.parent/'.lake/build/bin/fauxcore', ROOT/'rollback/script.json', path], text=True, capture_output=True)
    if reject:
        assert proc.returncode and not proc.stdout and 'operand/result mismatch' in proc.stderr, proc
        return
    assert not proc.returncode, proc.stderr
    frame = json.loads(proc.stdout)
    if fault:
        assert frame['frame'] == 0 and frame['resources']['out'] == 0 and frame['fault']['message'] == fault, frame
    else:
        assert frame['frame'] == 1 and frame['fault'] is None and frame['resources']['out'] == expected, frame


def checks():
    for bits in [8, 16, 32, 64]:
        for signed in [False, True]:
            base = prim(('i' if signed else 'u') + str(bits))
            low = -(1 << (bits-1)) if signed else 0
            high = low + (1 << bits) - 1
            for mode in [None, 'Wrap', 'Sat']:
                ty = dict(app=dict(head=prim(mode), arg=base)) if mode else base
                for value in [low, high]: probe(ty, literal(ty, value), value)
                for value in [low-1, high+1]: probe(ty, literal(ty, value), reject=True)
                expr = binary(ty, 'add', literal(ty, high), literal(ty, 1))
                probe(ty, expr, low if mode == 'Wrap' else high, fault=None if mode else 'overflow')
    fixed, small, double, int32, boolean = map(prim, ['fix','f32','f64','i32','bool'])
    probe(fixed, binary(fixed,'mul',literal(fixed,2.25),literal(fixed,2)), 4.5)
    probe(fixed, literal(fixed,-2**-33), 0)
    probe(fixed, literal(fixed,-1.1641532182693484e-10), -2**-32)
    probe(fixed, literal(fixed,2**31), reject=True)
    probe(fixed, binary(fixed,'mul',literal(fixed,-2**-32),literal(fixed,0.5)), -2**-32)
    probe(int32, convert(int32,literal(fixed,-1.875)), -1)
    probe(int32, binary(int32,'rem',literal(int32,-7),literal(int32,2)), -1)
    probe(int32, binary(int32,'div',literal(int32,2),literal(int32,0)), fault='divide-zero')
    probe(boolean, binary(boolean,'eq',convert(small,literal(int32,16777217)),literal(small,16777216)), True)
    probe(double, binary(double,'rem',literal(double,-8.25),literal(double,2)), -0.25)
    probe(double, literal(double,5e-324), 5e-324)
    nan = binary(double,'div',literal(double,0),literal(double,0))
    probe(boolean, binary(boolean,'eq',nan,nan), False)
    probe(double, nan, 0)
    probe(boolean, binary(boolean,'lt',binary(double,'div',literal(double,1),literal(double,{'bits':2**63})),literal(double,0)), True)
    probe(fixed, convert(fixed,literal(double,-0.5)), -0.5)
    probe(prim('u8'), convert(prim('u8'),literal(double,256)), fault='overflow')
    probe(int32, binary(int32,'add',literal(int32,1),literal(prim('i8'),1)), reject=True)


if __name__ == '__main__':
    checks()
    print('数值边界通过')
