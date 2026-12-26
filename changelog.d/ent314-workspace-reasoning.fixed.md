- Reasoning on a workspace, on request or as a pipeline's `reason` step, keeps to
  `--query-memory` and ends sooner after `--timeout`. When more would be inferred than there is
  memory for, the request answers `503` and the step fails, with the reason.
