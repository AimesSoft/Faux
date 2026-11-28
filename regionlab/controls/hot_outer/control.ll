declare {i32,i1} @llvm.sadd.with.overflow.i32(i32,i32)
declare {i32,i1} @llvm.smul.with.overflow.i32(i32,i32)

define internal i32 @patch(ptr %frame, i32 %value) {
  %out = getelementptr i32, ptr %frame, i32 3
  %sum = call {i32,i1} @llvm.sadd.with.overflow.i32(i32 %value, i32 1)
  %bad = extractvalue {i32,i1} %sum, 1
  br i1 %bad, label %fail, label %good
fail:
  ret i32 4
good:
  %number = extractvalue {i32,i1} %sum, 0
  store i32 %number, ptr %out
  ret i32 0
}
@patched = global ptr @patch
define internal i32 @iterate(ptr %frame) {
  %divisor = load i32, ptr %frame
  %np = getelementptr i32, ptr %frame, i32 1
  %n = load i32, ptr %np
  %meter = getelementptr i32, ptr %frame, i32 2
  %out = getelementptr i32, ptr %frame, i32 3
  %initial = load i32, ptr %out
  %empty = icmp eq i32 %n, 0
  br i1 %empty, label %done, label %loop
loop:
  %remaining = phi i32 [%n,%0],[%left,%back]
  %state = phi i32 [%initial,%0],[%mapped,%back]
  %product = call {i32,i1} @llvm.smul.with.overflow.i32(i32 %state,i32 17)
  %mulbad = extractvalue {i32,i1} %product,1
  br i1 %mulbad, label %overflow1,label %plus
plus:
  %p = extractvalue {i32,i1} %product,0
  %sum = call {i32,i1} @llvm.sadd.with.overflow.i32(i32 %p,i32 3)
  %addbad = extractvalue {i32,i1} %sum,1
  br i1 %addbad, label %overflow2,label %check
check:
  %zero = icmp eq i32 %divisor,0
  br i1 %zero,label %divzero,label %mix
mix:
  %s = extractvalue {i32,i1} %sum,0
  %wide = sext i32 %s to i64
  %den = sext i32 %divisor to i64
  %rem = srem i64 %wide,%den
  %next = trunc i64 %rem to i32
  %left = sub i32 %remaining,1
  %last = icmp eq i32 %left,0
  br label %cold
cold:
  %entry = load ptr,ptr @patched
  %status = call i32 %entry(ptr %frame,i32 %next)
  %ok = icmp eq i32 %status,0
  br i1 %ok,label %pay,label %badpatch
badpatch:
  ret i32 %status
pay:
  %mapped = load i32,ptr %out
  %balance = load i32,ptr %meter
  %exhausted = icmp eq i32 %balance,0
  br i1 %exhausted,label %fuel,label %back
back:
  %rest = sub i32 %balance,1
  store i32 %rest,ptr %meter
  br i1 %last,label %done,label %loop
done:
  ret i32 0
overflow1:
  ret i32 1
overflow2:
  ret i32 2
divzero:
  ret i32 3
fuel:
  ret i32 5
}
define internal i32 @known(ptr %frame) {
  %divisor = load i32, ptr %frame
  %np = getelementptr i32, ptr %frame, i32 1
  %n = load i32, ptr %np
  %meter = getelementptr i32, ptr %frame, i32 2
  %out = getelementptr i32, ptr %frame, i32 3
  %initial = load i32, ptr %out
  %empty = icmp eq i32 %n, 0
  br i1 %empty, label %done, label %loop
loop:
  %remaining = phi i32 [%n,%0],[%left,%back]
  %state = phi i32 [%initial,%0],[%mapped,%back]
  %product = call {i32,i1} @llvm.smul.with.overflow.i32(i32 %state,i32 17)
  %mulbad = extractvalue {i32,i1} %product,1
  br i1 %mulbad, label %overflow1,label %plus
plus:
  %p = extractvalue {i32,i1} %product,0
  %sum = call {i32,i1} @llvm.sadd.with.overflow.i32(i32 %p,i32 3)
  %addbad = extractvalue {i32,i1} %sum,1
  br i1 %addbad, label %overflow2,label %check
check:
  %zero = icmp eq i32 %divisor,0
  br i1 %zero,label %divzero,label %mix
mix:
  %s = extractvalue {i32,i1} %sum,0
  %wide = sext i32 %s to i64
  %den = sext i32 %divisor to i64
  %rem = srem i64 %wide,%den
  %next = trunc i64 %rem to i32
  %left = sub i32 %remaining,1
  %last = icmp eq i32 %left,0
  br label %cold
cold:
  %entry = load ptr,ptr @patched
  %status = call i32 @patch(ptr %frame,i32 %next)
  %ok = icmp eq i32 %status,0
  br i1 %ok,label %pay,label %badpatch
badpatch:
  ret i32 %status
pay:
  %mapped = load i32,ptr %out
  %balance = load i32,ptr %meter
  %exhausted = icmp eq i32 %balance,0
  br i1 %exhausted,label %fuel,label %back
back:
  %rest = sub i32 %balance,1
  store i32 %rest,ptr %meter
  br i1 %last,label %done,label %loop
done:
  ret i32 0
overflow1:
  ret i32 1
overflow2:
  ret i32 2
divzero:
  ret i32 3
fuel:
  ret i32 5
}
@loop_slot = global ptr @iterate
define i32 @joined(ptr %frame) {
  store i32 1009,ptr %frame
  %status = call i32 @iterate(ptr %frame)
  ret i32 %status
}
define i32 @split(ptr %frame) {
  store i32 1009,ptr %frame
  %entry = load ptr,ptr @loop_slot
  %status = call i32 %entry(ptr %frame)
  ret i32 %status
}
