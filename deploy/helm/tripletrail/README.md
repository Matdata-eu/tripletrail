# TripleTrail Helm chart

Runs `tripletrail serve` with its datasets on a persistent volume.

The chart is not published in a registry. Install it from a checkout of a release, with the image
of the same release:

```sh
git clone --depth 1 --branch v0.7.0 https://github.com/Matdata-eu/tripletrail
cd tripletrail
helm install mg deploy/helm/tripletrail --set image.tag=0.7.0 \
  --set adminToken.value="$(openssl rand -hex 32)" --set updateToken.value="$(openssl rand -hex 32)"
helm test mg
kubectl port-forward svc/mg-tripletrail 7878:7878   # web UI at http://localhost:7878/
```

For another release, change both versions. From 1.0.0 on, the chart of a release runs that
release's image, so it needs no `image.tag`. Without it, an older chart, or the one on the `main`
branch, runs the image `main`: the next release as it stands, which is not for production. The image is public, so it needs no
pull secret; `imagePullSecrets` is there for a private mirror.
[Its signature](../../../docs/server.md#quick-start) can be checked before you install it.

## What it creates

(With [automatic failover](#automatic-failover), a StatefulSet of three members instead.)

- A Deployment with one replica and the `Recreate` strategy. A dataset directory has one
  writer, so the old pod stops before the new one opens the volume.
- A PersistentVolumeClaim mounted at `/data` (`persistence.*`, or `persistence.existingClaim`).
  The datasets and the backups (`/data/backups`) live there.
- A Service on port 7878. Optionally, an Ingress (`ingress.*`) and a Prometheus Operator
  ServiceMonitor for `/$/metrics` (`metrics.serviceMonitor.*`), which scrapes each pod once;
  a Grafana dashboard for it is in `deploy/grafana/tripletrail.json`.
- Probes:
  - startup on `/$/ping`, so a large dataset may take minutes to open;
  - readiness on `/$/ready`;
  - liveness on `/$/ping`.
- A `helm test` pod that runs `tripletrail health` against the Service.
- Pod security: a non-root user, a read-only root filesystem, no capabilities and an
  emptyDir at `/tmp`.
- Volume size: a bulk load past `TRIPLETRAIL_MEMORY_LIMIT` writes its sort runs under the
  dataset's directory (`<dataset>/runs`), so the volume needs room for them during the load,
  besides the datasets and backups.

## Datasets

```yaml
datasets: [kg]                              # created empty under /data on first start
attach: ["network_20261107=/data/network_20261107:ro"]  # directories already on the volume
aliases: ["network=network_20261107"]               # a stable name the admin API can swap
```

Load data over the Graph Store Protocol (`PUT /kg/data`) or by placing a directory written
by `tripletrail load` on the volume and attaching it.

## Access

The server listens on every interface of the pod, so it is secure by default: the chart
installs only with one of these, and otherwise fails with the three choices.

- `adminToken` and `updateToken`, both: a value (the chart makes a Secret) or `existingSecret`
  with its `key`. Reads stay public.
- `authConfig`: a sparql-guard configuration (API key hashes from `tripletrail hash-key`,
  trusted proxy headers, anonymous access), inline under `config` or from an existing Secret.

```yaml
authConfig:
  enabled: true
  config:
    auth:
      anonymous: true
      apiKeys:
        - { sha256: "<hash>", agent: "urn:ops", groups: ["tripletrail:admin"] }
```

Behind an ingress, every request comes from the ingress controller's address. List that in
`trustedProxies`, so that failed sign-ins and the limits of anonymous callers are counted per
client and not for all of them together:

```yaml
ingress:
  enabled: true
authConfig:
  enabled: true
  config:
    auth:
      anonymous: true
      trustedProxies: ["10.244.0.0/16"]     # the range the ingress controller's pods run in
      apiKeys:
        - { sha256: "<hash>", agent: "urn:ops", groups: ["tripletrail:admin"] }
```

`kubectl get pods -A -o wide` shows the controller's address. See [behind a reverse
proxy](../../../docs/server.md#behind-a-reverse-proxy).

`open: true` (`TRIPLETRAIL_OPEN`) installs without either: anyone who reaches the server may
then change data and manage datasets wherever a token is missing, so it is only for a test.
Tokens given through `env` or `extraEnv` instead of the two values do not count for the check.

## Limits

`limits.config` is the `--limits` file: concurrency, timeouts, rows, uploads, disk and
memory quotas per dataset, and rates per caller (see docs/server.md). It is mounted from a
ConfigMap. That copy is read-only, so `PUT /$/limits` fails: change the values and run
`helm upgrade` instead. The server reads the file again when Kubernetes updates the mounted
copy.

```yaml
limits:
  enabled: true
  config:
    default: { maxConcurrent: 4, maxQueued: 8 }
    datasets:
      kg: { timeout: 30, maxTimeout: 300, maxDisk: "50GB" }
```

## Automatic failover

With `failover.enabled`, the chart runs a cluster with [automatic
failover](../../../docs/server.md#the-lease-in-kubernetes) instead of one server: three
members, each with a copy of every dataset in `datasets`. One member leads each dataset and
takes its writes; the others follow it. When the leader goes away, the member with the newest
data takes over within about ten seconds, and no write that was answered `200` is lost.

```sh
helm install mg deploy/helm/tripletrail --set image.tag=0.7.0 \
  --set failover.enabled=true --set 'datasets={rail}' \
  --set adminToken.value="$(openssl rand -hex 32)" --set updateToken.value="$(openssl rand -hex 32)"
kubectl port-forward svc/mg-tripletrail-leader-rail 7878:7878   # rail's leader
```

```yaml
failover:
  enabled: true
  members: 3        # pods of the StatefulSet
  syncReplicas: 1   # a write answers 200 once this many other members hold it
  name: ""          # --failover-name: the Leases are named NAME-DATASET (the release's full name)
  leaderServiceType: ClusterIP   # of each dataset's leader Service
```

It creates, instead of the Deployment and its PersistentVolumeClaim:

- A StatefulSet of `failover.members` pods, started together, with a volume each
  (`persistence.*`; `persistence.existingClaim` is not used) and, unless `affinity` is set, a
  preference for different nodes. Every member starts with the datasets; one is elected, and the
  others drop their new, empty copies and follow it.
- A Service per dataset, `<release>-tripletrail-leader-<dataset>`, that reaches only that
  dataset's leader: the leader labels its pod `tripletrail.eu/leader-<dataset>: "true"` while it
  holds the dataset's Lease. Send writes there; with the Ingress, `/<dataset>` goes there. The
  chart's main Service reaches every member, for reads that may lag the leader by a few
  milliseconds.
- A headless Service, `<release>-tripletrail-members`, that gives each member its own address.
- A Role and a RoleBinding for the service account: `create` on `leases`, `get` and `update` on
  the datasets' Leases, `patch` on the members' pods. The pods mount the service account's token
  (the chart's other modes do not).

It needs `adminToken` (the members read each other with it) and dataset names of lower-case
letters, digits and `-` (at most 56). `attach`, `aliases` and `readOnly` are not for a failover
cluster. Losing write availability is the price of never losing an answered write: with three
members and `syncReplicas: 1`, the cluster takes writes while two members reach each other.

## Other settings

Any `tripletrail serve` option can be set through `env` (for example `TRIPLETRAIL_TIMEOUT: "60"`,
`TRIPLETRAIL_THREADS: "16"`), or through `extraEnv` in Kubernetes form. Give the pod memory for
the datasets it holds: the dictionary and the indexes are kept in memory, and checkpoint
files are memory-mapped.

## Ingress

Uploads and long queries need a proxy that allows them. For ingress-nginx:

```yaml
ingress:
  enabled: true
  className: nginx
  annotations:
    nginx.ingress.kubernetes.io/proxy-body-size: "0"
    nginx.ingress.kubernetes.io/proxy-read-timeout: "600"
  hosts: [{ host: tripletrail.example.org, paths: [{ path: /, pathType: Prefix }] }]
  tls: [{ secretName: tripletrail-tls, hosts: [tripletrail.example.org] }]
```

With `--base-iri` (Linked Data), the proxy must forward `Host` or `X-Forwarded-Host`.

The chart expects TLS to end at the Ingress. Its probes and `helm test` speak plain HTTP to
the pod, so they fail if the server itself is given `--tls-cert`/`--tls-key`
(`TRIPLETRAIL_TLS_CERT`/`TRIPLETRAIL_TLS_KEY` in `extraEnv`). A chart option for TLS in the pod,
with HTTPS probes, is still to come.
