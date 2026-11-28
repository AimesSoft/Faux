declare token @llvm.coro.id(i32, ptr, ptr, ptr)
declare i64 @llvm.coro.size.i64()
declare ptr @llvm.coro.begin(token, ptr)
declare i8 @llvm.coro.suspend(token, i1)
declare i1 @llvm.coro.end(ptr, i1, token)
declare ptr @llvm.coro.free(token, ptr)
declare void @llvm.coro.resume(ptr)
declare ptr @malloc(i64)
declare void @free(ptr)
declare { i32, i1 } @llvm.sadd.with.overflow.i32(i32, i32)

define ptr @mixed_park(ptr %exchange) presplitcoroutine {
entry:
  %id = call token @llvm.coro.id(i32 0, ptr null, ptr null, ptr null)
  %size = call i64 @llvm.coro.size.i64()
  %memory = call ptr @malloc(i64 %size)
  %frame = call ptr @llvm.coro.begin(token %id, ptr %memory)
  %way = call i8 @llvm.coro.suspend(token none, i1 false)
  switch i8 %way, label %park [ i8 0, label %resume
                                i8 1, label %release ]
resume:
  %input = load i32, ptr %exchange
  %pair = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %input, i32 1)
  %value = extractvalue { i32, i1 } %pair, 0
  %overflow = extractvalue { i32, i1 } %pair, 1
  %status = zext i1 %overflow to i32
  %exit = getelementptr i32, ptr %exchange, i64 1
  store i32 %status, ptr %exit
  store i32 %value, ptr %exchange
  br label %release
release:
  %scratch = call ptr @llvm.coro.free(token %id, ptr %frame)
  call void @free(ptr %scratch)
  br label %park
park:
  %end = call i1 @llvm.coro.end(ptr null, i1 false, token none)
  ret ptr %frame
}

define void @mixed_resume(ptr %frame) {
  call void @llvm.coro.resume(ptr %frame)
  ret void
}
