- Rust: `Engine::validate` and the other `validate…` methods give an error when the shapes graph or
  the data graph does not exist, instead of saying that the data conforms.
  `validate_report_checked` and `validate_checked` still answer, and say what they checked (#2240).
