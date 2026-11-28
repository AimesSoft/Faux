@group(0) @binding(0) var<storage,read> values: array<vec2<u32>>;
@group(0) @binding(1) var<storage,read> deltas: array<vec2<u32>>;
@group(0) @binding(2) var<storage,read_write> results: array<vec4<u32>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) invocation: vec3<u32>) {
    let row=invocation.x;
    if row>=arrayLength(&values) { return; }
    let left=values[row]; let right=deltas[row]; let low=left.x+right.x;
    let high=left.y+right.y+u32(low<left.x);
    let failed=((left.y^high)&(right.y^high))>>31u;
    results[row]=vec4(low,high,failed,0u);
}
