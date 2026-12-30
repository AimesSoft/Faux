// start_child 复制 JSON 参数数组，在当前工作提交后接纳。子任务使用创建者的版本。
// poll_child 领取终态一次。取消不撤销已提交的段和已经发出的外部操作。
module std.tasks : sim

enum Child { Ok(i64), Error(Text) }
enum ChildResult { Pending(i64), Done(Text), Failed(Text), Cancelled(i64), Unknown(i64) }

extern fn start_child(entry: Text, arguments: Text) -> Child
extern fn poll_child(id: i64) -> ChildResult
extern fn cancel_child(id: i64) -> bool

// 在当前子任务登记取消时的同步收尾，参数是按值复制的 JSON 数组。
// 登记随本段提交。取消后先结束子孙，再按登记的逆序逐段执行。
extern fn on_cancel(entry: Text, arguments: Text) -> bool

/// 放弃一次领取权，可在子任务完成前调用。随本段提交，不取消任务或解除换版阻塞。
/// 编号未知、结果已领取或已经放弃时返回 false。
extern fn forget_child(id: i64) -> bool
