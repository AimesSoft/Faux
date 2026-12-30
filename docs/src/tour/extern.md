# 外部函数

`extern fn` 声明由运行时或宿主实现的函数。声明写出参数和返回类型，省略函数体。宿主提供的类型可以用 `extern struct` 声明，无需列出内部字段。

将下面的程序保存为 `metrics.fox`。

```fx
module metrics : sim

extern fn record_sample(name: Text, value: i32)
extern fn read_sample(name: Text) -> i32

fn record() {
    record_sample("rows", 42)
}

fn read() -> i32 {
    read_sample("rows")
}
```

## 调用规则

运行时直接处理内建函数。对其他外部函数，宿主可以在创建会话时按名称登记实现。

| 条件 | 调用结果 |
| --- | --- |
| 宿主已登记实现 | 立即调用宿主函数，使用它返回的结果 |
| 无实现，声明省略返回值 | 记录一条包含函数名与实参值的待提交请求 |
| 无实现，声明要求返回值 | 调用时触发运行时故障 |

普通的 `fauxc run` 没有登记上例的两个函数。下列命令可分别检查两种情况。

```sh
fauxc run metrics.fox --call metrics.record --frames 0
fauxc run metrics.fox --call metrics.read --frames 0
```

第一条命令正常返回。`record_sample` 只产生请求，命令行工具不会自动保存该数据。第二条命令需要一个 `i32` 结果，因缺少 `metrics.read_sample` 的实现而报错。

## 请求与提交

`sim` 域中的请求在执行步提交后交给宿主。本步发生[故障](faults.md)时，运行器丢弃尚未提交的请求。`view` 域中的请求在对应的执行单元正常结束后交付。

宿主已同步执行的外部操作不会随 Faux 的状态回滚。需要与状态一起提交的操作，可以先记录请求，由宿主在提交后处理。
