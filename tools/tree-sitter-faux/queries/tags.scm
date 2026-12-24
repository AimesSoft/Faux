; 模块
(module_header
  name: (path) @name) @definition.module

; 结构体、枚举、外部结构体、注册表
(record
  name: (identifier) @name) @definition.class

(enumeration
  name: (identifier) @name) @definition.class

(external
  name: (identifier) @name) @definition.class

(registry
  name: (identifier) @name) @definition.class

; 接口与关联类型、接口方法
(interface_decl
  name: (identifier) @name) @definition.interface

(assoc_type_decl
  name: (identifier) @name) @definition.type

(interface_method
  name: (identifier) @name) @definition.method

(assoc_place_decl
  name: (identifier) @name) @definition.field

; 实现块与实现方法
(impl_decl
  interface: (path) @name) @definition.implementation

(impl_decl
  name: (identifier) @name) @definition.implementation

(impl_decl
  (routine
    (signature
      name: (path) @name)) @definition.method)

; 数据阶段、常量与模块状态
(stage
  name: (identifier) @name) @definition.constant

(constant
  name: (identifier) @name) @definition.constant

(state
  name: (identifier) @name) @definition.variable

; 声明形式，以及用形式写的声明（带块的同时是函数）
(form
  name: (identifier) @name) @definition.macro

(form_declaration
  name: (identifier) @name .) @definition.constant

(form_declaration
  name: (identifier) @name
  (form_clause) .) @definition.constant

(form_declaration
  name: (identifier) @name
  (block)) @definition.function

; 函数、任务、动作、生成器、外部函数与补丁
(source_file
  (routine
    (signature
      name: (path) @name)) @definition.function)

(external
  name: (path) @name) @definition.function

(generate
  name: (identifier) @name) @definition.function

(patch
  name: (identifier) @name) @definition.function

; 函数与方法调用引用
(call_expression
  function: (expression (identifier) @name)) @reference.call

(call_expression
  function: (identifier) @name) @reference.call

(call_expression
  function: (expression
    (field_expression
      field: (identifier) @name))) @reference.call

(call_expression
  function: (field_expression
    field: (identifier) @name)) @reference.call
