- `GET /repositories/{id}/size` counts the asserted statements, not the inferred ones of a kept
  entailment, and inside a transaction it reads `context` (#2263).
