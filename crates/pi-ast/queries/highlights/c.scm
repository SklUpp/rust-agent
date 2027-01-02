; C highlighting: keywords, literals and comments only.
[
  "auto" "break" "case" "const" "continue" "default" "do" "else" "enum"
  "extern" "for" "goto" "if" "inline" "register" "restrict" "return"
  "signed" "sizeof" "static" "struct" "switch" "typedef" "union"
  "unsigned" "volatile" "while"
] @keyword

(primitive_type) @keyword

[
  (string_literal)
  (char_literal)
  (system_lib_string)
] @string

(number_literal) @number

(comment) @comment
