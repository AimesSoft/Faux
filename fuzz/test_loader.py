import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

import loader


def main(binary):
    original = loader.snapshot

    def injected(binary, files, frame, mod):
        state = original(binary, files, frame, mod)
        if mod and state['resources'].get('counter', {}).get('value') == 3:
            state['resources']['counter']['value'] = 4
        return state

    with TemporaryDirectory() as temp, patch.object(loader, 'snapshot', injected):
        root = Path(temp)
        host, mod = root / 'sample.fox', root / 'empty.fox'
        mod.write_text('module empty : sim\n')
        host.write_text('module sample : sim\nstruct Spare { n:i32 }\nphase tick\n'
                        'fn unused() -> i32 { 2 }\nresource counter { value:i32 }\n'
                        'system test in tick { world.counter.value = 3 }\n')
        delta = loader.difference(binary, host, mod, 1)
        assert delta == {'resources': [{'counter': {'value': 3}}, {'counter': {'value': 4}}]}, delta
        folder = loader.archive(binary, host, mod, 1, 0, delta, root / 'found')
        reduced = (folder / host.name).read_text()
        assert len(reduced.splitlines()) == 4 and 'Spare' not in reduced and 'unused' not in reduced
        assert json.loads((folder / 'case.json').read_text())['difference'] == delta
        print('注入测试：6 行缩至 4 行，差异与归档一致')


if __name__ == '__main__':
    main(Path(sys.argv[1]))
