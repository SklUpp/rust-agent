; TypeScript highlighting: keywords, literals and comments only.
[
  "abstract" "as" "async" "await" "break" "case" "catch" "class" "const"
  "continue" "declare" "debugger" "default" "delete" "do" "else" "enum"
  "export" "extends" "finally" "for" "from" "function" "if" "implements"
  "import" "in" "infer" "instanceof" "interface" "is" "keyof" "let"
  "namespace" "new" "of" "override" "private" "protected" "public"
  "readonly" "return" "satisfies" "static" "switch" "throw" "try" "type"
  "typeof" "var" "void" "while" "with" "yield"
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
