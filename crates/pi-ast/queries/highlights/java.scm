; Java highlighting: keywords, literals and comments only.
[
  "abstract" "break" "case" "catch" "class" "continue" "default" "do"
  "else" "enum" "exports" "extends" "final" "finally" "for" "if"
  "implements" "import" "instanceof" "interface" "module" "native" "new"
  "open" "opens" "package" "permits" "private" "protected" "provides"
  "public" "record" "requires" "return" "sealed" "static" "strictfp"
  "switch" "synchronized" "throw" "throws" "transient"
  "transitive" "try" "uses" "volatile" "when" "while" "with" "yield"
] @keyword

[
  (true)
  (false)
  (null_literal)
  (this)
  (super)
] @keyword

[
  (string_literal)
  (character_literal)
] @string

[
  (decimal_integer_literal)
  (hex_integer_literal)
  (octal_integer_literal)
  (binary_integer_literal)
  (decimal_floating_point_literal)
  (hex_floating_point_literal)
] @number

[
  (line_comment)
  (block_comment)
] @comment
