// start_child 复制 JSON 参数数组，在当前工作提交后接纳。子任务使用创建者的版本。
// poll_child 领取终态一次。取消不撤销已提交的段和已经发出的外部操作。
module std.tasks : sim

enum Child { Ok(i64), Error(Text) }
enum ChildResult { Pending(i64), Done(Text), Failed(Text), Cancelled(i64), Unknown(i64) }

extern fn start_child(entry: Text, arguments: Text) -> Child
extern fn poll_child(id: i64) -> ChildResult
extern fn cancel_child(id: i64) -> bool
