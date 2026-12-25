- **Enterprise:** `--audit-required` refuses changes (503) while the audit log cannot be written,
  such as on a full disk, and reads go on; `tripletrail_audit_log_failures_total` and
  `tripletrail_audit_log_writable` on `/$/metrics` and `auditLog` in `GET /$/server` say how
  the log is doing (enterprise #255).
