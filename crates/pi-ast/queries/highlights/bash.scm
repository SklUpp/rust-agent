; Bash highlighting: keywords, strings, numbers and comments only.
[
  "case" "declare" "do" "done" "elif" "else" "esac" "export" "fi" "for"
  "function" "if" "in" "local" "readonly" "select" "then" "typeset"
  "unset" "until" "while"
] @keyword

[
  (string)
  (ansi_c_string)
  (raw_string)
  (translated_string)
  (heredoc_body)
] @string

(number) @number

(comment) @comment
