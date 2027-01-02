; C++ highlighting: keywords, literals and comments only.
[
  "break" "case" "catch" "class" "const" "constexpr" "consteval"
  "constinit" "continue" "default" "delete" "do" "else" "enum" "explicit"
  "extern" "for" "friend" "goto" "if" "inline" "mutable" "new"
  "namespace" "operator" "private" "protected" "public" "register"
  "restrict" "return" "signed" "sizeof" "static" "struct" "switch"
  "template" "throw" "try" "typedef" "typename" "union" "unsigned"
  "using" "virtual" "volatile" "while"
] @keyword

[
  (primitive_type)
  (auto)
] @keyword

[
  (string_literal)
  (char_literal)
  (raw_string_literal)
  (system_lib_string)
] @string

(number_literal) @number

(comment) @comment
