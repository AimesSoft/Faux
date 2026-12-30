# 任务与挂起

`task` 声明任务，`start` 将任务加入队列，`yield` 暂停当前任务。将下面的程序保存为 `reports.fox`。

```fx
module reports : sim

fn report(n: i32) {
    print(format(n))
}

task process_rows() {
    report(1)
    yield #pause
    report(2)
}

fn main() {
    start process_rows()
}
```

```sh
fauxc run reports.fox --call reports.main --frames 2
```

`main` 返回时，任务已入队。参数 `--frames 2` 让运行器推进两个执行步。第一步打印 `1` 并挂起，第二步从 `yield` 之后继续，打印 `2`。将参数改为 `--frames 1`，任务只打印 `1`。

## 调度与恢复

`start` 不会打断当前代码。当前执行段正常返回或挂起后，新任务才按投递顺序排在已有就绪任务之后。在运行器处理队列期间启动的任务，可以在同一步开始执行。执行过 `yield` 的任务最早在下一步恢复。

`yield` 保存恢复所需的调用栈、局部变量、已求值的参数和补丁层。每次挂起产生的续体至多恢复一次。恢复时，运行器不重复计算先前的参数，也不重放已提交的写入。可选的 `#pause` 为挂起点命名。当前磁盘存档不支持跨进程恢复挂起的任务。

任务保留的[位置](places.md)可能在挂起期间失效。例如，其他代码删除了某个表项，即使随后插入同名的键，旧别名也已失效。恢复后首次读写该位置或访问其子位置时才会触发故障。若允许表项消失，可以保留键，恢复后再用 `guard alias` 查找。

## 补丁中的挂起

下面的扩展在调用 `report` 时先挂起一次。保存为 `delay.fox`。

```fx
module delay : sim
use reports.report

patch wait on report {
    around(n) {
        yield
        next(n)
    }
}
```

```sh
fauxc run reports.fox --mod delay.fox --call reports.main --frames 4
```

两次输出分别发生在第二步和第四步。第一次恢复后，`next(n)` 继续执行原有的 `report`，返回到 `process_rows` 后又在 `#pause` 处挂起。

挂起沿调用链传播到任务根。如果传播到标有 `nosuspend` 的同步回调边界，装载失败。执行中发生[故障](faults.md)时，本步的写入与新投递的任务一起回滚，先前已提交的步骤不受影响。
