import ctypes as ct
import json
from pathlib import Path

root = Path('generated/numeric').resolve()
library = ct.CDLL(str(root / 'numeric.dylib'))
rows = json.loads((root / 'vectors.json').read_text())
word = ct.c_uint64
pointer = ct.POINTER(word)
for name, left, right, frame, segment, expected in rows:
    function = getattr(library, name)
    function.argtypes = [word, word, pointer, word, word, pointer, pointer, pointer, pointer]
    result = ct.c_uint64(0xfeedface)
    fields = [word(-1) for _ in range(4)]
    status = function(left, right, ct.byref(result), frame, segment, *map(ct.byref, fields))
    fault = [field.value for field in fields]
    if not status:
        assert fault == [word(-1).value]*4
        fault = None
    assert [status, result.value, fault] == expected, (name, left, right, expected, status, result.value, fault)
print(f'数值差分通过：{len(rows)} 例')
