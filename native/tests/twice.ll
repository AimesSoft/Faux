define i32 @twice(i32 %a0) {
b0:
  %v0 = add i32 %a0, %a0
  ret i32 %v0
}
