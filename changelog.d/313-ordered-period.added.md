- `tts:orderedPeriod true` on a property shape (#313) reports the temporal entities its path
  leads to that `tt:hasPeriod` cannot read: an interval that does not begin before it ends, and
  an instant written twice (say as a date and as a date-time) with values that do not agree.
  See [validation](docs/validation-and-reasoning.md#shacl-validation).
