- The Helm chart's ServiceMonitor scrapes each pod once with `failover.enabled` (#1809). It matched
  all three Services, so figures summed over the pods counted double or triple. Each Service has an
  `app.kubernetes.io/component` label now.
