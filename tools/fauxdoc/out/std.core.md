# `std.core`

域：`any`

## 函数 `abs`

```fx
extern fn abs<T>(x: T) -> T
```

## 函数 `min`

```fx
extern fn min<T>(a: T, b: T) -> T
```

## 函数 `max`

```fx
extern fn max<T>(a: T, b: T) -> T
```

## 函数 `clamp`

```fx
extern fn clamp<T>(x: T, low: T, high: T) -> T
```

## 函数 `floor`

```fx
extern fn floor(x: fix) -> fix
```

## 函数 `sin_turns`

以"圈"为单位的正弦和余弦：1.0 是一整圈。模拟域里它们的结果在所有平台上逐位相同。

```fx
extern fn sin_turns(turns: fix) -> fix
```

## 函数 `cos_turns`

```fx
extern fn cos_turns(turns: fix) -> fix
```

## 函数 `format`

```fx
extern fn format<T>(value: T, digits: i32 = 0) -> Text
```

## 函数 `Array.len`

```fx
extern fn Array.len<T>(self: ref [T]) -> u64
```

## 函数 `Array.first`

```fx
extern fn Array.first<T>(self: ref [T]) -> T?
```

## 函数 `Array.push`

```fx
extern fn Array.push<T>(self: inout [T], item: T)
```
