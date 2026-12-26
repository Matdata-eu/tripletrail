- Rust: a write to a store from inside a `Store::transaction` of the same store, such as
  `engine.insert`, is an error (`StoreError::InTransaction`) instead of a wait that never ends
  (#2236).
