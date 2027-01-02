; JavaScript highlighting: keywords, literals and comments only.
[
  "as" "async" "await" "break" "case" "catch" "class" "const" "continue"
  "debugger" "default" "delete" "do" "else" "export" "extends" "finally"
  "for" "from" "function" "if" "import" "in" "instanceof" "let" "new"
  "of" "return" "static" "switch" "throw" "try" "typeof" "var" "void"
  "while" "with" "yield"
] @keyword

[
  (true)
  (false)
  (null)
  (undefined)
] @keyword

[
  (string)
  (template_string)
] @string

(number) @number

(comment) @comment
