- The query optimizer no longer swaps the operands of `+` (#1340, as sparopt 0.3.10): `+` is
  not commutative for every pair of types. The other fixes of spareval 0.2.10 (whitespace in
  casts, `<` on booleans, an `ORDER BY` that agrees with `<`) were already in.
