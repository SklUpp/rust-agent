; YAML highlighting: scalar kinds and comments only. The grammar classifies
; plain scalars (string/number/boolean/null) itself; quoted and block
; scalars are captured whole as strings.
[
  (boolean_scalar)
  (null_scalar)
] @keyword

[
  (string_scalar)
  (double_quote_scalar)
  (single_quote_scalar)
  (block_scalar)
] @string

[
  (integer_scalar)
  (float_scalar)
] @number

(comment) @comment
