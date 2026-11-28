@group(0) @binding(0) var<storage,read> values: array<i32>;
@group(0) @binding(1) var<storage,read> limits: array<i32>;
@group(0) @binding(2) var<storage,read_write> results: array<vec2<i32>>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) invocation: vec3<u32>) {
    let row = invocation.x;
    if row >= arrayLength(&values) { return; }
    let value = values[row];
    let next = bitcast<i32>(bitcast<u32>(value) + 1u);
    results[row] = vec2(select(next, limits[row], limits[row] < next), i32(value == 2147483647));
}
