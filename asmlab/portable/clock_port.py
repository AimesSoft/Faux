"""只改 ref.lua 的读钟与单位，不复制或改写七个负载。"""
from pathlib import Path

source = Path('ref.lua').read_text()
declaration = "ffi.cdef 'uint64_t clock_gettime_nsec_np(int clock_id);'"
call = 'ffi.C.clock_gettime_nsec_np(6)'
assert source.count(declaration) == 1 and source.count(call) == 2
linux = """ffi.cdef 'struct timespec {long sec; long nsec;}; int clock_gettime(int, struct timespec*);'
local stamp=ffi.new('struct timespec[1]'); local function now() assert(ffi.C.clock_gettime(1,stamp)==0); return stamp[0].sec*1000000000LL+stamp[0].nsec end"""
windows = """ffi.cdef 'int QueryPerformanceCounter(int64_t*); int QueryPerformanceFrequency(int64_t*);'
local clock=ffi.new('int64_t[1]'); local freq=ffi.new('int64_t[1]'); assert(ffi.C.QueryPerformanceFrequency(freq)~=0); local function now() assert(ffi.C.QueryPerformanceCounter(clock)~=0); return tonumber(clock[0]) end"""
Path('ref-linux.lua').write_text(source.replace(declaration,linux).replace(call,'now()'))
Path('ref-win.lua').write_text(source.replace(declaration,windows).replace(call,'now()').replace('tonumber(now() - start)','math.floor((now()-start)*1e9/tonumber(freq[0])+0.5)'))
