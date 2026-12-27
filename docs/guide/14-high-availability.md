# 14. High availability

A server whose machine dies takes its dataset with it until someone acts.
[Chapter 13](13-production.md#read-replicas) showed read replicas and how to promote one by hand.
This chapter lets the servers do it themselves. Three members keep the dataset, one of them
leads, and when the leader goes away another takes over within seconds. No write that was
answered `200` is lost.

The members agree on who leads through [etcd](https://etcd.io), a small key-value store made for
this, or, on Kubernetes, through a Kubernetes `Lease` ([below](#on-kubernetes)). The leader
holds a lease there and renews it every two seconds. While it holds the lease, it takes writes.
When it stops renewing, the lease runs out, and the member that is furthest along takes it.

## A cluster of three

Each member runs the same command, with its own `--node-url` and the others' URLs in
`--follow`. The first member, `a`, also has the dataset (`--dataset rail`); the others copy it
from `a` once `a` holds the lease. A Docker Compose file with one etcd and three members:

<!-- test: file compose.yaml -->
```yaml
x-member: &member
  image: ghcr.io/matdata-eu/tripletrail
  depends_on: [etcd]
x-env: &env
  TRIPLETRAIL_ADMIN_TOKEN: ${TRIPLETRAIL_ADMIN_TOKEN}
  TRIPLETRAIL_UPDATE_TOKEN: ${TRIPLETRAIL_UPDATE_TOKEN}
  TRIPLETRAIL_FOLLOW_TOKEN: ${TRIPLETRAIL_ADMIN_TOKEN}
  TRIPLETRAIL_SYNC_REPLICAS: "1"
  TRIPLETRAIL_FAILOVER: http://etcd:2379
services:
  etcd:
    image: gcr.io/etcd-development/etcd:v3.5.17
    command: etcd --listen-client-urls http://0.0.0.0:2379 --advertise-client-urls http://etcd:2379
  a:
    <<: *member
    ports: ["7878:7878"]
    volumes: ["a:/data"]
    environment:
      <<: *env
      TRIPLETRAIL_DATASETS: rail
      TRIPLETRAIL_NODE_URL: http://a:7878
      TRIPLETRAIL_FOLLOW: rail=http://b:7878/rail,http://c:7878/rail
  b:
    <<: *member
    ports: ["7879:7878"]
    volumes: ["b:/data"]
    environment:
      <<: *env
      TRIPLETRAIL_NODE_URL: http://b:7878
      TRIPLETRAIL_FOLLOW: rail=http://a:7878/rail,http://c:7878/rail
  c:
    <<: *member
    ports: ["7880:7878"]
    volumes: ["c:/data"]
    environment:
      <<: *env
      TRIPLETRAIL_NODE_URL: http://c:7878
      TRIPLETRAIL_FOLLOW: rail=http://a:7878/rail,http://b:7878/rail
volumes:
  a:
  b:
  c:
```

```sh
export TRIPLETRAIL_ADMIN_TOKEN=$(openssl rand -hex 16) TRIPLETRAIL_UPDATE_TOKEN=$(openssl rand -hex 16)
docker compose up -d
```

`--sync-replicas 1` (`TRIPLETRAIL_SYNC_REPLICAS`) is required: a write answers only once a
replica holds it too, so the leader's disk is never the only place an answered write lives.
Reads are public in this example. To limit who may read, give every member the same
`--auth-config` (`TRIPLETRAIL_AUTH_CONFIG`), with its policy files, and the same `--limits`: the
members copy each other's data, never these files, and each answers queries by its own.
Keep etcd on a network that only the members reach: TripleTrail talks to it without
credentials for now.

Which member leads? A load balancer asks each one `/$/role/rail`. The leader answers
`200 leader`; the others answer `503 follower`:

```sh
for port in 7878 7879 7880; do curl -s "http://localhost:$port/\$/role/rail"; done
```

`/$/replication/rail` (with the admin token) gives a member's view under `failover`: its
`state` (`leader`, `following`, `waiting for a quorum`, `fenced`...), the lease's `holder` and
its `epoch`.

## When the leader goes away

Stop the leader, `docker compose stop a`, and within about ten seconds `b` or `c` answers
`200 leader`. The lease ran out (six seconds), and the member that holds the newest data took
it. The other replica moves to the new leader on its own.

A replica takes over only when it reaches enough of the others: with three members and
`--sync-replicas 1`, one other member. A replica alone does not, because the other one may
hold the last answered write. The cluster then answers reads but takes no writes until a
second member is back. Losing write availability for a while is the price of never losing an
answered write.

## When the old leader comes back

Start `a` again (`docker compose start a`) with the same command. It sees that another member
holds the lease at a higher epoch, takes no writes, and follows the new leader. If the new
leader was promoted exactly where `a`'s log ends, `a` reads on from there. If `a` holds writes
past that point (it took them but no replica got them, so none was answered `200`), it copies
the new leader's data instead, and those writes are dropped. From then on, `a` stays a replica,
also when it restarts with `TRIPLETRAIL_DATASETS: rail` still in its environment. If it is
elected again later, it leads from its own copy, and still starts with the same command.

## Upgrading a cluster

Upgrade one member at a time, and the leader last: a member stops following a leader whose store
format is newer than the one it knows. `/$/role/rail` tells which member leads. For each of the
others, stop it, start it again with the new version, and wait until `/$/replication/rail` gives
its state as `following` again before you go on to the next. With three members, the other two keep
taking writes meanwhile. Then do the same with the leader: another member takes over, as above, and
the old leader follows it once it is back.

With several datasets, each may have another leader. End with the member that leads most of them.
On Kubernetes, `helm upgrade` restarts the pods one by one, from the last to the first, whichever of
them leads. When a release changes the store format, the pods still on the older version may then
stop following for a moment, until their turn comes.

To go back to the older version, see [rolling back](13-production.md#4-roll-back).

## What a write answers when the cluster can't keep it safe

A member that cannot keep a write safe answers `503` rather than take it. You can see it on
one machine, with a member whose etcd and other members are not running:

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail --node-url http://localhost:7878 \
  --follow rail=http://localhost:7879/rail,http://localhost:7880/rail \
  --sync-replicas 1 --failover http://localhost:2379
```

It serves the dataset, but it does not hold the lease, so it takes no writes:

<!-- test: run -->
```sh
curl -s -w ' %{http_code}\n' 'http://localhost:7878/$/role/rail'
curl -s -w ' %{http_code}\n' --data-urlencode 'update=INSERT DATA { <x:a> <x:b> <x:c> }' \
  http://localhost:7878/rail/update
```

<!-- test: output -->
```text
lease-expired
 503
This server's lease on rail has run out: it takes no writes until it holds the lease again (another server may be the leader now) 503
```

A client that gets this `503` sends the write again, to whichever member answers `200` on
`/$/role/rail`. The same answer comes back from a leader cut off from etcd: past the lease's
deadline, it refuses writes before another member can take over. And a write that its replicas
do not hold within `--sync-timeout` (10 s) also answers `503`: `The write is on this server's
disk, but only 0 of 1 replica(s) of rail held it in time: it is not acknowledged`. It may still
show up later, if that member stays the leader. Treat it as not done, and write so that sending
it again does no harm (`DELETE`/`INSERT` of the same values, rather than adding to a count).

## On Kubernetes

On Kubernetes, the members keep the lease in a Kubernetes `Lease` instead of etcd (`--failover
kubernetes`), and the [Helm chart](../../deploy/helm/tripletrail/README.md#automatic-failover)
sets the cluster up: three pods of a StatefulSet, a volume each, and the permissions they need.
Install it from a checkout of the release you want to run:

```sh
git clone --depth 1 --branch v0.7.0 https://github.com/Matdata-eu/tripletrail
cd tripletrail
helm install mg deploy/helm/tripletrail --set image.tag=0.7.0 \
  --set failover.enabled=true --set 'datasets={rail}' \
  --set adminToken.value="$(openssl rand -hex 32)" --set updateToken.value="$(openssl rand -hex 32)"
```

The pods share one environment, so each gets the same `--follow` list, its own URL included,
and each starts with the dataset. That is fine: a member skips its own URL, and the members that
are not elected drop their new, empty copies and follow the one that is.

The leader of `rail` labels its pod `tripletrail.eu/leader-rail=true`, and the Service
`mg-tripletrail-leader-rail` reaches only that pod. Send writes there:

```sh
kubectl get pods -L tripletrail.eu/leader-rail
kubectl get lease mg-tripletrail-rail     # HOLDER is the leader's URL of rail
kubectl port-forward svc/mg-tripletrail-leader-rail 7878:7878
```

Delete the leader's pod (`kubectl delete pod mg-tripletrail-0`) and within about ten seconds
another pod has the label, and the Service follows it. The lease's `leaseTransitions` is the
epoch: it goes up by one, or more, at each election.

`--failover kubernetes` reads the API server's address and the pod's credentials from the pod,
so outside one it refuses to start (here on a port of its own, beside the server above):

<!-- test: run fails -->
```sh
tripletrail serve --bind 127.0.0.1:0 --location data3 --dataset rail --node-url http://localhost:7878 \
  --follow rail=http://localhost:7878/rail,http://localhost:7879/rail,http://localhost:7880/rail \
  --sync-replicas 1 --failover kubernetes --admin-token t --update-token u
```

<!-- test: output contains -->
```text
--failover kubernetes: KUBERNETES_SERVICE_HOST is not set
```

## Stale reads, and reading your own writes

Every member answers queries, and so does a leader that has lost its lease. A replica lags its
leader by a few milliseconds, and a member cut off from the others may serve data that is
seconds old, or older. For a read that must see a given write, send the `TripleTrail-Version`
header of the write's answer back as `TripleTrail-Min-Version`: a replica waits (up to 10 s)
until it holds that write. On a plain server:

<!-- test: serve -->
```sh
tripletrail serve --location data2 --dataset rail
```

<!-- test: run -->
```sh
version=$(curl -s -D - -o /dev/null --data-urlencode 'update=INSERT DATA { <x:a> <x:b> <x:c> }' \
  http://localhost:7878/rail/update | grep -i '^tripletrail-version:' | cut -d' ' -f2 | tr -d '\r')
curl -s -H "TripleTrail-Min-Version: $version" -H 'Accept: text/csv' \
  --data-urlencode 'query=ASK { <x:a> <x:b> <x:c> }' http://localhost:7878/rail/query
```

<!-- test: output -->
```text
_askResult
true
```

The clients do the same without the headers. In JavaScript, a write gives its `version`, and a read
takes it as `minVersion`:

```js
const { version } = await leader.update("INSERT DATA { <x:a> <x:b> <x:c> }");
await replica.ask("ASK { <x:a> <x:b> <x:c> }", { minVersion: version });
```

In Python, `last_version` has it after a write:

```python
leader.update("INSERT DATA { <x:a> <x:b> <x:c> }")
replica.query("ASK { <x:a> <x:b> <x:c> }", min_version=leader.last_version)
```

After a failover, the new leader has a timeline of its own: a replica that follows it answers a
version of the old leader's timeline with `503` (`rail follows timeline … of its leader, not
…`). Read from the leader then, or drop the header once the write is a few seconds old.

See [automatic failover](../server.md#automatic-failover) for every option and answer.

## What you learnt

- `--failover` with etcd, `--node-url` and the other members in `--follow` make a cluster that
  elects its leader; `--sync-replicas 1` keeps every answered write on two machines.
- On Kubernetes, the Helm chart's `failover.enabled` keeps the lease in a Kubernetes `Lease`,
  and a Service per dataset reaches its leader.
- When the leader goes away, the member with the newest data takes over within seconds, if it
  reaches enough of the others; otherwise the cluster takes no writes until they are back.
- An old leader that comes back follows the new one, and drops the writes it never had
  acknowledged.
- A write the cluster can't keep safe answers `503`; send it again to the leader.
- Reads may be stale; `TripleTrail-Min-Version` waits for a given write.

That is the end of the guide. For everything else, the [reference
documentation](../../README.md#documentation) has every option, and the
[benchmarks](https://github.com/Matdata-eu/tripletrail-bench) show how TripleTrail compares with PostGIS, QLever, Jena and
others.
