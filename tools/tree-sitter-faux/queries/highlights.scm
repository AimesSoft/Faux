; 注释
(comment) @comment
(doc_comment) @comment.documentation

; 字面量
(number) @number
(string) @string
(literal) @constant.builtin
(selector_literal ["true" "false" "vrai" "faux" "none" "∅"] @constant.builtin)

; 关键字与修饰符
(body_keyword) @keyword
(parameter_mode) @keyword
["let" "var" "if" "else" "guard" "alias" "match" "for" "in" "while" "loop" "break" "continue" "return" "defer" "start" "yield" "zzz" "with" "and" "or" "not" "move"] @keyword
["module" "use" "private" "extern" "unique" "struct" "enum" "interface" "impl" "type" "as" "was" "registry" "const" "stage" "fn" "task" "action" "form" "generate" "define" "extend" "patch" "🩹" "sim" "view" "any" "gpu" "on" "when" "optional" "order" "linear" "around" "replace" "before" "after" "map" "case" "add" "scale" "at_least" "at_most" "touches" "pure" "nosuspend" "escaping"] @keyword

; 选择器、位置与锚点
(selector "at" @keyword)
(selector "expr" @keyword)
(selector_step
  ["call" "match" "let" "field" "init" "name" "arg" "binary" "lit"
   "if" "then" "else" "cond" "loop" "body" "return" "fn" "block"
   "array" "tuple" "record" "update" "index" "unary" "try" "force"
   "assign" "alias" "guard" "with" "break" "continue" "yield" "zzz"
   "defer" "start" "define" "default"] @keyword)
(selector_step ".." @operator)
(selector_binary_op) @operator
(selector_position "@" @operator)
(selector_position
  line: (number) @number
  column: (number) @number)
(selector_index) @label
(anchor) @label

; 操作符
(operator) @operator
["->" "→" "=>" "⇒" "==" "!=" "≠" "<=" "≤" ">=" "≥" "<<" ">>" "??" ".." "::" "+=" "-=" "*=" "/=" "%=" "=" "<" ">" "+" "-" "*" "/" "%" "&" "?" "!" "@"] @operator

; 声明、类型、字段与成员
(module_header name: (path) @module)
(record name: (identifier) @type.definition)
(enumeration name: (identifier) @type.definition)
(interface_decl name: (identifier) @type.definition)
(assoc_type_decl name: (identifier) @type.definition)
(assoc_type_binding name: (identifier) @type)
(assoc_place_decl name: (identifier) @property)
(assoc_place_binding name: (identifier) @property)
(impl_decl interface: (path) @type)
(impl_decl name: (identifier) @type.definition)
(external name: (identifier) @type.definition)
(external name: (path) @function)
(registry name: (identifier) @type.definition)
(stage name: (identifier) @label)
(generic_param name: (identifier) @type)
(type_bounds (path) @type)
(type (path) @type)
(record_field name: (identifier) @property)
(entry name: (identifier) @property)
(field_expression field: (identifier) @property)
(variant name: (identifier) @constructor)
(parameter name: (identifier) @variable.parameter)
(interface_method name: (identifier) @function)
(signature name: (path) @function)
(generate name: (identifier) @function)
(patch name: (identifier) @function)
(constant name: (identifier) @constant)
(state name: (identifier) @variable)
(state "default" @constant.builtin)
(state_instance name: (identifier) @variable)

; 声明形式：形式名和子句词由库定义，按位置当关键字着色
(form name: (identifier) @function.macro)
(form registry: (path) @type)
(form_field clause: (identifier) @keyword)
(form_field field: (identifier) @property)
(form_declaration form: (identifier) @keyword)
(form_declaration name: (identifier) @label)
(form_declaration name: (identifier) @function (block))
(form_clause clause: (identifier) @keyword)

; 调用的类型实参与类型下标。下标里是类型还是值要由编译器判定，这里按类型名大写的惯例区分。
(const_arguments (path) @type)
((brackets . (identifier) @type .)
  (#match? @type "^[A-Z]"))

; 调用
(call_expression
  function: (expression (identifier) @function.call))
(call_expression
  function: (identifier) @function.call)
(call_expression
  function: (expression
    (field_expression
      field: (identifier) @function.method.call)))
(call_expression
  function: (field_expression
    field: (identifier) @function.method.call))

; 内建类型与内建值
(self) @variable.builtin
((identifier) @type.builtin
  (#match? @type.builtin "^([iu](8|16|32|64)|f32|f64|fix|bool|Text|Map|OrderedMap|Set|Id|Wrap|Sat|Array|Self)$"))
((identifier) @variable.builtin
  (#match? @variable.builtin "^(self|host)$"))
((identifier) @function.builtin
  (#match? @function.builtin "^(next|schedule)$"))
