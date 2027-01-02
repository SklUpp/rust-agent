; Kotlin highlighting: keywords, literals and comments only.
[
  "abstract" "actual" "annotation" "as" "break" "by" "catch" "class"
  "companion" "const" "constructor" "continue" "crossinline" "data"
  "delegate" "do" "dynamic" "else" "enum" "expect" "external" "false"
  "file" "final" "finally" "for" "fun" "get" "if" "import" "in" "infix"
  "init" "inline" "inner" "interface" "internal" "is" "lateinit"
  "noinline" "object" "open" "operator" "out" "override" "package"
  "param" "private" "property" "protected" "public" "receiver" "reified"
  "return" "sealed" "set" "setparam" "super" "suspend" "tailrec" "this"
  "throw" "true" "try" "typealias" "val" "value" "var" "vararg" "when"
  "where" "while"
] @keyword

[
  (boolean_literal)
  (null_literal)
] @keyword

[
  (string_literal)
  (character_literal)
] @string

[
  (integer_literal)
  (long_literal)
  (unsigned_literal)
  (hex_literal)
  (bin_literal)
  (real_literal)
] @number

[
  (line_comment)
  (multiline_comment)
] @comment
