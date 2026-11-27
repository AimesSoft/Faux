local ffi = require('ffi')
ffi.cdef 'uint64_t clock_gettime_nsec_np(int clock_id);'
local kernels = {}
local function mix(value) return (value * 17 + 3) % 1009 end
local function pair(value) return mix(mix(value)) end
function kernels.math(state)
    local raw = 0
    for index = 1, 512 do state = (state * 17 + 3) % 1009; raw = raw + state * 1073741824 end
    return math.floor(raw / 4294967296) + state
end
function kernels.calls(state)
    for index = 1, 256 do state = pair(state) end
    return state
end
function kernels.fields(seed)
    local point = {left=seed, right=1}
    for index = 0, 511 do
        point.left = (point.left + point.right) % 1009
        point.right = (point.left + index) % 1009
    end
    return point.left + point.right
end
function kernels.array(seed)
    local cells, total = {}, 0
    for index = 1, 64 do cells[index] = index - 1 + seed end
    for pass = 0, 7 do
        for index = 1, 64 do
            cells[index] = (cells[index] * 3 + pass) % 1009
            total = total + cells[index]
        end
    end
    return total
end
function kernels.map(seed)
    local entries, total = {}, 0
    for index = 0, 127 do entries[index * 37 + 1000] = index + seed end
    for index = 0, 511 do total = total + entries[(index * 13 % 128) * 37 + 1000] end
    return total
end
function kernels.query(seed)
    local rows, total = {}, 0
    for index = 1, 64 do rows[index] = {pos=index - 1, speed=seed} end
    for pass = 1, 8 do
        for index = 1, 64 do
            local row = rows[index]; row.pos = row.pos + row.speed; total = total + row.pos
        end
    end
    return total
end
function kernels.tasks(seed)
    local queue, total = {}, 0
    local function worker(value)
        local saved = value * 3
        total = total + value; coroutine.yield(); total = total + saved
    end
    for index = 1, 64 do queue[index] = coroutine.create(worker) end
    for index = 1, 64 do assert(coroutine.resume(queue[index], seed + index - 1)) end
    for index = 1, 64 do assert(coroutine.resume(queue[index])) end
    return total
end
local function wrap(next_fn) return function(value) return next_fn(value) end end
for _, depth in ipairs({0, 1, 3}) do
    local hot = mix
    for layer = 1, depth do hot = wrap(hot) end
    kernels['patch' .. depth] = function(state)
        for index = 1, 512 do state = hot(state) end
        return state
    end
end
local kernel, count = assert(kernels[arg[1]]), tonumber(arg[2])
local function batch(count)
    local total = 0
    for turn = 0, count - 1 do total = (total + kernel(turn % 17 + 1)) % 1000003 end
    return total
end
batch(512)
local start = ffi.C.clock_gettime_nsec_np(6)
local result = batch(count)
print(tonumber(ffi.C.clock_gettime_nsec_np(6) - start), result)
