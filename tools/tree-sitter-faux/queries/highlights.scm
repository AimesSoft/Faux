(comment) @comment
(doc_comment) @comment.documentation
(number) @number
(string) @string
(literal) @constant.builtin
(body_keyword) @keyword
(operator) @operator
["let" "var" "if" "else" "guard" "alias" "match" "for" "while" "loop" "break" "continue" "return" "defer" "emit" "start" "yield" "zzz" "with" "and" "or" "not" "move"] @keyword
["->" "→" "=>" "⇒" "==" "!=" "≠" "<=" "≤" ">=" "≥" "<<" ">>" "??" ".." "+=" "-=" "*=" "/=" "%=" "=" "<" ">" "+" "-" "*" "/" "%" "&" "?" "!"] @operator
["module" "use" "extern" "unique" "struct" "component" "event" "resource" "enum" "registry" "const" "phase" "stage" "fn" "task" "action" "system" "generate" "define" "extend" "patch" "🩹" "sim" "view" "any" "gpu" "in" "on" "when" "optional" "order" "around" "replace" "before" "after" "map" "case" "add" "scale" "at_least" "at_most" "touches" "pure" "nosuspend"] @keyword
(selector ["at" "expr" "call" "init" "match"] @keyword)
(anchor) @label
(record name: (identifier) @type.definition)
(enumeration name: (identifier) @type.definition)
(external name: (identifier) @type.definition)
(external name: (path) @function)
(parameter name: (identifier) @variable.parameter)
["ref" "inout" "own"] @keyword
(type (path) @type)
(record_field name: (identifier) @property)
(signature name: (path) @function)
(system name: (path) @function)
(patch name: (identifier) @function)
(constant name: (identifier) @constant)
((identifier) @type.builtin (#match? @type.builtin "^([iu](8|16|32|64)|f32|f64|fix|bool|Text|Entity|Map|OrderedMap|Set|Id|Wrap|Sat|Array)$"))
((identifier) @function.builtin (#eq? @function.builtin "next"))
(_ (identifier) @variable.builtin . "." (#eq? @variable.builtin "host"))
(_ (expression (identifier) @variable.builtin) . "." (#eq? @variable.builtin "host"))
