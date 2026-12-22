- **Enterprise: the audit log's start lines name the licence** (enterprise#228): each `start`
  line has `licence` (`id`, `kid`, `customer`, `expires`, `standing`, never the licence itself,
  or `null`), and `GET /$/license` has `auditLog` (`running`, `licensed`) while a log runs. See
  [TripleTrail Enterprise](docs/enterprise.md#audit-log).
