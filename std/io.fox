// 调用提交后，文件或远端可能已发生变化。取消只停止结果投递。
// 已完成但尚未领取的结果仍占用操作号。重试前可用 pending_io 查询。
module std.io : sim

enum Submission { Ok(i64), Error(Text) }
enum Completion { Ok([i32]), Error(Text), Pending(i64), Cancelled(i64), Unknown(i64) }

extern fn read_file(path: Text) -> Submission
extern fn write_file(path: Text, data: [i32]) -> Submission
extern fn tcp_exchange(peer: Text, data: [i32], timeout_ms: i32) -> Submission
// 返回十进制 ASCII 表示的 Unix 毫秒数。
extern fn unix_millis() -> Submission
extern fn poll_io(id: i64) -> Completion
extern fn cancel_io(id: i64) -> Completion
extern fn pending_io() -> [i64]
