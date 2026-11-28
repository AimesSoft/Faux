"""比对正负边界、进位、借位和任意高低字，包括故障标志。"""
import hashlib
import json
import random
from pathlib import Path

import numpy as np
import wgpu
from wgpu.utils.compute import compute_with_buffers

randomizer=random.Random(1157)
edges=[-(1<<63),-(1<<32),-1,0,1,(1<<32)-1,(1<<63)-1]
pairs=[(left,right) for left in edges for right in edges]+[tuple(randomizer.randrange(-(1<<63),1<<63) for _ in range(2)) for _ in range(4096)]
values,deltas=np.array(pairs,dtype='<i8').T.copy()
result=compute_with_buffers({0:values,1:deltas},{2:len(pairs)*16},Path(__file__).with_name('fix.wgsl').read_text(), n=((len(pairs)+63)//64,1,1))[2]
expected=np.array([(left+right & ((1<<64)-1),int(not -(1<<63)<=left+right<1<<63)) for left,right in pairs],dtype='<u8').tobytes()
assert bytes(result)==expected,'定点数的位或故障标志不同'
print(json.dumps(dict(device=wgpu.utils.get_default_device().adapter.info['device'],pairs=len(pairs),sha256=hashlib.sha256(result).hexdigest())))
