local ffi = require('ffi')
ffi.cdef 'uint64_t clock_gettime_nsec_np(int clock_id);'
local rows, entries = {}, {}
for index=1,64 do rows[index]={pos=index-1,speed=1} end
for index=0,127 do entries[index*37+1000]=index end
local function steady()
    local total=0
    for index=1,64 do local row=rows[index];row.pos=row.pos+row.speed;total=total+row.pos end
    return total
end
local function hits(seed)
    local total=0
    for index=0,511 do total=total+entries[((index*13+seed)%128)*37+1000] end
    return total
end
local function insert(seed)
    local items={}
    for index=0,127 do items[index*37+1000]=index+seed end
    return items[1000]
end
local kernel=assert(({steady=steady,hits=hits,numbers=hits,insert=insert})[arg[1]])
local function batch(count)
    local sum=0
    for turn=0,count-1 do sum=(sum+kernel(turn%17+1))%1000003 end
    return sum
end
batch(512)
local start=ffi.C.clock_gettime_nsec_np(6)
local sum=batch(tonumber(arg[2]))
print(tonumber(ffi.C.clock_gettime_nsec_np(6)-start),sum)
