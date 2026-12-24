; 块与花括号容器
[
  (block)
  (record)
  (enumeration)
  (interface_decl)
  (impl_decl)
  (form)
  (extend)
  (patch)
  (match_expression)
  (record_values)
  (nested_braces)
  (use_declaration)
] @indent.begin

; 圆括号与方括号容器
[
  (parameters)
  (parentheses)
  (brackets)
] @indent.begin

; match 分支
(arm) @indent.begin

; 闭合括号与分支对齐
[
  "}"
  ")"
  "]"
] @indent.branch

[
  "}"
  ")"
  "]"
] @indent.end

[
  "}"
  ")"
  "]"
] @indent.dedent

(if_expression
  "else" @indent.branch)

(guard_statement
  "else" @indent.branch)
