- Automatic failover on Kubernetes (#780): `--failover kubernetes` keeps each dataset's lease in
  a `coordination.k8s.io/v1` `Lease` (`NAME-DATASET` in the pod's namespace, the epoch in its
  `leaseTransitions`, every change a compare-and-swap on its `resourceVersion`), and the leader
  labels its pod `tripletrail.eu/leader-DATASET`. The Helm chart's `failover.enabled` runs three
  members in a StatefulSet, with a Service per dataset that reaches its leader and the RBAC for
  the `Lease`. Under `--failover`, `--follow` may list the member's own URL, which it skips, so
  every member can be given the same list. See [the lease in
  Kubernetes](docs/server.md#the-lease-in-kubernetes).
