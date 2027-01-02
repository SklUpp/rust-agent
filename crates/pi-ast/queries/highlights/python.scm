; Python highlighting: keywords, literals and comments only.
[
  "and" "as" "assert" "async" "await" "break" "case" "class" "continue"
  "def" "del" "elif" "else" "except" "finally" "for" "from" "global" "if"
  "import" "in" "is" "lambda" "match" "nonlocal" "not" "or" "pass"
  "raise" "return" "try" "type" "while" "with" "yield"
] @keyword

[
  (true)
  (false)
  (none)
] @keyword

(string) @string

[
  (integer)
  (float)
] @number

(comment) @comment
