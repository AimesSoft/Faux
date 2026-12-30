"""Isolated adapter for operations not exposed by the one-shot CLI."""
import argparse
import ctypes
import json
from pathlib import Path
import shlex
import sys

sys.dont_write_bytecode = True
if __package__:
    from .run import host_files
else:
    from run import host_files


def replay(libname, case, runner=None):
    lib = ctypes.CDLL(libname)
    lib.faux_alloc.argtypes = [ctypes.c_size_t]
    lib.faux_alloc.restype = ctypes.c_void_p
    lib.faux_request.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    lib.faux_request.restype = ctypes.c_void_p
    lib.faux_reply_len.argtypes = []
    lib.faux_reply_len.restype = ctypes.c_size_t

    def request(**payload):
        data = json.dumps(payload).encode()
        pointer = lib.faux_alloc(len(data))
        ctypes.memmove(pointer, data, len(data))
        reply = lib.faux_request(pointer, len(data))
        return json.loads(ctypes.string_at(reply, lib.faux_reply_len()))

    hosts = host_files(case, runner)
    files = [dict(path=p.name, text=p.read_text(), mod=False) for p in hosts]
    files.extend(dict(path=p.name, text=p.read_text(), mod=True) for p in sorted(case.glob('mod_*.fox')))
    args = shlex.split((case/'run.txt').read_text())
    snapshot = request(op='load', files=files,
                       setup=args[args.index('--call')+1] if '--call' in args else '')
    if snapshot.get('errors'):
        raise ValueError(f"会话装载失败：{snapshot['errors']}")
    inputs = [args[i+1].split(':', 2) for i, arg in enumerate(args) if arg == '--input']
    for frame in range(int(args[args.index('--frames')+1])):
        if snapshot['fault']:
            break
        snapshot = request(op='step', inputs=[dict(type=t,value=json.loads(v)) for n,t,v in inputs if int(n)==frame])
    yield snapshot
    for op in json.loads((case/'control.json').read_text()):
        if op == 'bad-load':
            if not request(op='load', files=[dict(path='invalid.fox', text='not a module')]).get('errors'):
                raise ValueError('无效的新程序未遭拒绝')
        elif op in ('retry', 'snapshot'):
            yield request(op=op)
        else:
            raise ValueError(op)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('library')
    parser.add_argument('case', type=Path)
    parser.add_argument('--runner', type=Path)
    args = parser.parse_args()
    print(json.dumps(list(replay(args.library, args.case, args.runner))))
