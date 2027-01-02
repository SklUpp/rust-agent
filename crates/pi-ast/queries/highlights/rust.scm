; Rust highlighting: keywords, literals and comments only.
[
  "as" "async" "await" "break" "const" "continue" "dyn" "else"
  (crate)
  "enum" "extern" "fn" "for" "gen" "if" "impl" "in" "let" "loop" "match"
  "mod" "move" "pub" "ref" "return" "static" "struct" "trait" "try"
  "type" "unsafe" "use" "where" "while" "yield"
] @keyword

(mutable_specifier) @keyword

(boolean_literal) @keyword

[
  (string_literal)
  (raw_string_literal)
  (char_literal)
] @string

[
  (integer_literal)
  (float_literal)
] @number

[
  (line_comment)
  (block_comment)
  (doc_comment)
] @comment
