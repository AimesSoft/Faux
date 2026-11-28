from pathlib import Path
import hashlib
import json
import random
import struct
import subprocess
import sys

root=Path(__file__).resolve().parent;seed=random.Random(13515)
edges=[-(1<<63),-(1<<63)+1,-(1<<32)-1,-(1<<32),-1,0,1,(1<<30)-1,1<<30,(1<<32)-1,1<<32,(1<<63)-1]
pairs=[(left,right) for left in edges for right in edges]+[(seed.randrange(-(1<<63),1<<63),seed.randrange(-(1<<63),1<<63)) for _ in range(4096)]
inputs=b''.join(struct.pack('<qq',*pair) for pair in pairs);fixture=root/'raw/math-reference.bin'
if sys.argv[1]=='oracle':fixture.write_bytes(subprocess.check_output([sys.argv[2]],input=inputs));sys.exit()
if sys.argv[1]=='wgsl':
    import wgpu
    from wgpu.utils.compute import compute_with_buffers
    output=bytes(compute_with_buffers({0:inputs},{1:len(pairs)*80},(root/'math.wgsl').read_text(),n=((len(pairs)+63)//64,1,1))[1]);device=wgpu.utils.get_default_device().adapter.info['device']
else:output=subprocess.check_output([sys.argv[2],root/'math.metal'],input=inputs);device='Metal'
reference=fixture.read_bytes();assert len(output)==len(reference)==len(pairs)*80
for index,(actual,expected) in enumerate(zip(struct.iter_unpack('<qQ',output),struct.iter_unpack('<qQ',reference))):
    assert actual==expected,(pairs[index//5],index%5,actual,expected)
print(json.dumps(dict(device=device,pairs=len(pairs),operations=len(pairs)*5,sha256=hashlib.sha256(output).hexdigest())))
