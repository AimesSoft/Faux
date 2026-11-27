declare token @llvm.coro.id(i32, ptr, ptr, ptr)
declare i64 @llvm.coro.size.i64()
declare ptr @llvm.coro.begin(token, ptr)
declare i8 @llvm.coro.suspend(token, i1)
declare i1 @llvm.coro.end(ptr, i1, token)
declare ptr @llvm.coro.free(token, ptr)
declare void @llvm.coro.resume(ptr)
declare void @llvm.coro.destroy(ptr)
declare ptr @malloc(i64)
declare void @free(ptr)
declare i32 @a(ptr)
declare void @save_left(ptr, i32)
declare void @set_child(ptr)
declare void @park_child(ptr)
declare void @complete_child(ptr, i32)
declare i32 @left_value(ptr)
declare i32 @child_value(ptr)
declare void @finish(ptr, i32, i1 zeroext)
declare {i32,i1} @llvm.sadd.with.overflow.i32(i32,i32)

define void @restore_child(ptr %logical) {
  call void @complete_child(ptr %logical, i32 CHILD_VALUE)
  ret void
}

define void @restore_parent(ptr %logical) {
  %left = call i32 @left_value(ptr %logical)
  %right = call i32 @child_value(ptr %logical)
  %pair = call {i32,i1} @llvm.sadd.with.overflow.i32(i32 %left, i32 %right)
  %result = extractvalue {i32,i1} %pair, 0
  %bad = extractvalue {i32,i1} %pair, 1
  call void @finish(ptr %logical, i32 %result, i1 zeroext %bad)
  ret void
}
define void @resume(ptr %frame) {
  call void @llvm.coro.resume(ptr %frame)
  ret void
}
define void @destroy(ptr %frame) {
  call void @llvm.coro.destroy(ptr %frame)
  ret void
}
