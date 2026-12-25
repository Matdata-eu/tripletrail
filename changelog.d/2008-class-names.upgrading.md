- A class that has a shape of the dataset's own without `tts:key` is named by its local name as
  written in the REST API, the batch and CSV imports and Search: `/api/v1/WorkOrder`, not
  `/api/v1/work-order`. The old name still answers in 1.x, unless another class has it, but lists and
  the OpenAPI definition give the new one. Change the addresses your clients keep, or set
  `tts:key "work-order"` on the shape (#2008).
