module t : sim
struct ValuesState { xs: [i32; 2] }; var values: ValuesState = default
fn first<const N: i32>(xs: ref [i32; N]) -> i32 { xs[0] }
fn invalid() -> i32 { first::<3>(&values.xs) }
